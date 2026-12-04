"""Align a playback reference to a room recording and estimate the added voice."""
from __future__ import annotations

import numpy as np
from scipy import fft, ndimage, signal, stats


def mono(samples):
    return samples if samples.ndim == 1 else samples.mean(axis=1)


def _correlation(target, query):
    cross = signal.fftconvolve(target, query[::-1], mode="valid")
    power = np.r_[0, np.cumsum(target.astype(np.float64) ** 2)]
    norm = np.sqrt(np.maximum(power[len(query):] - power[:-len(query)], 1e-12))
    return cross / np.maximum(norm * np.linalg.norm(query), 1e-12)


def find_alignment(recording, reference, rate):
    """Return (recording time, reference time, correlation) at reliable anchors."""
    analysis_rate = 4000
    step = max(1, rate // analysis_rate)
    analysis_rate = rate / step
    band = signal.butter(3, (240, 1700), btype="bandpass", fs=rate, output="sos")
    rec, ref = [
        signal.sosfiltfilt(band, mono(audio)).astype(np.float32)[::step]
        for audio in (recording, reference)
    ]
    radius = round(1.25 * analysis_rate)
    possible = []
    for center in range(radius, len(rec) - radius, round(4 * analysis_rate)):
        query = rec[center - radius:center + radius]
        if len(ref) < len(query) or np.std(query) < 0.0001:
            continue
        scores = abs(_correlation(ref, query))
        index = int(scores.argmax())
        possible.append((center / analysis_rate, (index + radius) / analysis_rate, scores[index]))
    return np.asarray(possible, dtype=float).reshape(-1, 3)


def fine_alignment(recording, reference, rate, anchors):
    """Locate a shared playback clock close to coarse recording/reference anchors."""
    band = signal.butter(3, (250, 3800), btype="bandpass", fs=rate, output="sos")
    rec, ref = [
        signal.sosfiltfilt(band, mono(audio)).astype(np.float32)
        for audio in (recording, reference)
    ]
    radius, margin = round(.5 * rate), round(.07 * rate)
    accepted = []
    for t in np.arange(.5, len(rec) / rate - .5, 1.):
        if not anchors[0, 0] - 6 <= t <= anchors[-1, 0] + 6:
            continue
        offset = np.interp(t, anchors[:, 0], anchors[:, 1] - anchors[:, 0])
        center, expected = round(t * rate), round((t + offset) * rate)
        left, right = expected - radius - margin, expected + radius + margin
        if left < 0 or right > len(ref):
            continue
        query = rec[center - radius:center + radius]
        values = abs(_correlation(ref[left:right], query))
        peak = int(values.argmax())
        if peak in (0, len(values) - 1):
            continue
        a, b, c = values[peak-1:peak+2]
        sub = .5 * (a-c) / min(-1e-9, a-2*b+c)
        accepted.append((t, (left + peak + radius + sub) / rate, b))
    return np.asarray(accepted, dtype=float).reshape(-1, 3)


def playback_clock(recording, reference, rate):
    coarse = find_alignment(recording, reference, rate)
    if len(coarse) < 3:
        raise ValueError("Use at least eleven seconds of a recording with the same playback reference.")
    offset = coarse[:, 1] - coarse[:, 0]
    support = abs(offset[:, None] - offset[None, :]) <= .09
    strongest = int(np.argmax(support @ coarse[:, 2] ** 2))
    group = coarse[support[strongest] & (coarse[:, 2] >= .13)]
    if len(group) < 3:
        raise ValueError("Could not find a consistent match to the reference performance.")
    fine = fine_alignment(recording, reference, rate, group)
    if len(fine) < 3:
        raise ValueError("Could not refine the reference timing.")
    times, references, correlation = fine.T
    offsets = references - times
    expected = np.interp(times, group[:, 0], group[:, 1] - group[:, 0])
    good = (correlation > .16) & (abs(offsets - expected) < .012)
    if np.count_nonzero(good) < 3:
        raise ValueError("Could not verify the reference timing.")
    selected = fine[good]
    drift, intercept, _, _ = stats.theilslopes(offsets[good], times[good], method="joint")
    endpoints = np.asarray([0, len(recording) / rate])
    clock = np.column_stack((endpoints, intercept + (1 + drift) * endpoints))
    return clock, selected


def warp_reference(reference, length, rate, alignment):
    """Resample the reference into the recording clock using linear anchor segments."""
    if len(alignment) < 2 or np.any(np.diff(alignment[:, :2], axis=0) <= 0):
        raise ValueError("At least two increasing recording/reference anchors are required.")
    timeline = np.arange(length, dtype=float)
    offsets = np.interp(timeline, alignment[:, 0] * rate, (alignment[:, 1] - alignment[:, 0]) * rate)
    indexes = timeline + offsets
    channels = reference[:, None] if reference.ndim == 1 else reference
    warped = np.column_stack([
        ndimage.map_coordinates(ch, [indexes], order=3, mode="constant", cval=0)
        for ch in channels.T
    ])
    return warped[:, 0] if reference.ndim == 1 else warped


def _spectra(samples, size, hop, window):
    channels = samples[:, None] if samples.ndim == 1 else samples
    padded = np.pad(channels.T, ((0, 0), (size // 2, size // 2 + hop)))
    frames = np.lib.stride_tricks.sliding_window_view(padded, size, axis=1)[:, ::hop]
    return fft.rfft(frames * window, axis=-1).transpose(2, 1, 0)


def _fit_playback(x, y, regularization):
    """Fit a local stereo transfer function, downweighting large residuals."""
    x = x.copy()
    scale = np.sqrt(np.mean(abs(x) ** 2, axis=1, keepdims=True))
    x /= np.maximum(scale, scale.max(axis=2, keepdims=True) * .08 + 1e-7)
    weights = np.ones(y.shape[:2], dtype=np.float32)
    identity = np.eye(x.shape[-1], dtype=np.complex64)
    conjugate = x.conj().transpose(0, 2, 1)
    for _ in range(3):
        design = conjugate * weights[:, None]
        self_covariance = design @ x + (regularization * x.shape[1]) * identity
        estimate = x @ np.linalg.solve(self_covariance, design @ y)
        errors = np.mean(abs(y - estimate) ** 2, axis=-1)
        floor = np.median(errors, axis=1, keepdims=True) + 1e-8
        weights = np.minimum(1, np.sqrt(2.5 * floor / np.maximum(errors, 1e-10)))
    return estimate


def cancel_playback(recording, aligned_reference, rate, *, block_seconds=5.0):
    """Estimate the acoustically filtered playback and subtract it from the recording."""
    if len(recording) != len(aligned_reference):
        raise ValueError("The recording and aligned reference must have equal lengths.")
    size, hop = 1024, 256
    window = np.sqrt(signal.windows.hann(size, sym=False)).astype(np.float32)
    x = _spectra(aligned_reference.astype(np.float32), size, hop, window)
    if x.shape[2] == 2:
        x = np.stack(((x[:, :, 0] + x[:, :, 1]) * .5, (x[:, :, 0] - x[:, :, 1]) * .5), axis=2)
    y = _spectra(recording.astype(np.float32), size, hop, window)
    frame_count = y.shape[1]
    lags = np.arange(-2, 9)
    block = max(70, round(block_seconds * rate / hop))
    stride = block // 2
    source_indexes = np.arange(frame_count)[:, None] - lags
    padded = np.pad(x, ((0, 0), (lags[-1], -lags[0]), (0, 0)))
    predicted = np.zeros_like(y)
    norm = np.zeros(frame_count, np.float32)
    for start in range(-stride, frame_count, stride):
        left, right = max(0, start), min(frame_count, start + block)
        if right - left < 25:
            continue
        aligned = source_indexes[left:right] + lags[-1]
        design = padded[:, aligned, :].reshape(x.shape[0], right - left, -1)
        estimate = _fit_playback(design, y[:, left:right], .012)
        position = (np.arange(left, right) - start + .5) / block
        weight = np.sin(np.pi * position).astype(np.float32) ** 2
        predicted[:, left:right] += estimate * weight[None, :, None]
        norm[left:right] += weight
    predicted /= np.maximum(norm, 1e-8)[None, :, None]
    y -= predicted
    waveform = np.zeros((len(recording) + 2 * size, y.shape[-1]), np.float32)
    denominator = np.zeros(len(waveform), np.float32)
    for start in range(0, frame_count, 256):
        blocks = fft.irfft(y[:, start:start + 256, :].transpose(1, 2, 0), n=size, axis=-1)
        for frame, samples in enumerate(blocks.transpose(0, 2, 1), start):
            offset = frame * hop
            waveform[offset:offset + size] += samples * window[:, None]
            denominator[offset:offset + size] += window ** 2
    selected = slice(size // 2, size // 2 + len(recording))
    result = waveform[selected] / np.maximum(denominator[selected, None], 1e-8)
    return result if recording.ndim == 2 else result[:, 0]
