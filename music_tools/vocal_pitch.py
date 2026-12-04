"""Measure vocal pitch with CREPE and turn a reviewed trace into MIDI notes."""
from __future__ import annotations

import numpy as np
from scipy import ndimage

from .core import Note
from .duet import mono
from .vocal_stem import resample

RATE = 16000
FRAME = 1024
HOP = 160
STEP = HOP / RATE
PITCH_BINS = 69 + (1997.3794084376191 + np.arange(360) * 20) / 100 - 12 * np.log2(44)


def _session(model):
    import onnxruntime as ort

    options = ort.SessionOptions()
    options.intra_op_num_threads = 4
    options.inter_op_num_threads = 1
    return ort.InferenceSession(str(model), sess_options=options, providers=["CPUExecutionProvider"])


def _decode_pitch(scores, energies, pitches, minimum, maximum):
    allowed = (pitches >= minimum) & (pitches <= maximum)
    if not np.any(allowed):
        raise ValueError("Choose a pitch range covered by the voice estimator.")
    selection = np.argmax(np.where(allowed, scores, -np.inf), axis=1)
    confidence = scores[np.arange(len(scores)), selection]
    bins = np.clip(selection[:, None] + np.arange(-4, 5), 0, scores.shape[1] - 1)
    weights = np.take_along_axis(scores, bins, axis=1)
    values = np.sum(pitches[bins] * weights, axis=1) / np.maximum(weights.sum(axis=1), 1e-8)
    return np.column_stack((values, confidence, energies))


def crepe_trace(samples, rate, model, *, minimum=43, maximum=84):
    """Return equally spaced frame pitch, confidence, and input RMS."""
    session = _session(model)
    audio = resample(mono(samples).astype(np.float32), rate, RATE)
    padded = np.pad(audio, FRAME // 2)
    frames = np.lib.stride_tricks.sliding_window_view(padded, FRAME)[::HOP]
    model_input = session.get_inputs()[0]
    if not session.get_outputs()[0].shape[-1] == 360:
        raise ValueError("Choose a CREPE model that returns 360 pitch bins.")
    scores = []
    energies = []
    for start in range(0, len(frames), 256):
        batch = frames[start:start + 256].copy()
        energies.append(np.sqrt(np.mean(batch ** 2, axis=1)))
        batch -= batch.mean(axis=1, keepdims=True)
        batch /= np.maximum(batch.std(axis=1, keepdims=True), 1e-8)
        if len(model_input.shape) == 3:
            batch = batch[:, None, :] if model_input.shape[1] == 1 else batch[:, :, None]
        result = session.run(None, {model_input.name: batch})[0]
        scores.append(np.asarray(result).reshape(len(batch), 360))
    scores = np.concatenate(scores)
    energies = np.concatenate(energies)
    return _decode_pitch(scores, energies, PITCH_BINS, minimum, maximum)


def rmvpe_trace(samples, rate, model, *, minimum=43, maximum=84):
    """Run an RMVPE export with the 16 kHz waveform front end inside the model."""
    session = _session(model)
    audio = resample(mono(samples).astype(np.float32), rate, RATE)
    if len(audio) < FRAME:
        raise ValueError("RMVPE needs at least 64 ms of audio.")
    padded = np.pad(audio, FRAME // 2)
    frames = np.lib.stride_tricks.sliding_window_view(padded, FRAME)[::HOP]
    energies = np.sqrt(np.mean(frames ** 2, axis=1))
    model_input = session.get_inputs()[0]
    if model_input.name != "audio" or len(model_input.shape) != 2:
        raise ValueError("Choose an RMVPE ONNX model with its waveform front end included.")
    scores = []
    stride, context = 1800, 150
    for start in range(0, len(frames), stride):
        left, right = max(0, start - context), min(len(frames), start + stride + context)
        batch = audio[left * HOP:right * HOP]
        selected = session.run(None, {model_input.name: batch[None]})[0][0]
        length = min(stride, len(frames) - start)
        scores.append(selected[start-left:start-left+length])
    return _decode_pitch(np.concatenate(scores), energies, PITCH_BINS, minimum, maximum)


def _runs(values):
    edges = np.r_[0, np.flatnonzero(values[1:] != values[:-1]) + 1, len(values)]
    return zip(edges[:-1], edges[1:])


def segment_notes(pitches, confidence, *, track=0, threshold=.45, minimum_frames=8, step=STEP):
    """Group stable pitch plateaus and retain their measured intonation as bends."""
    if not len(pitches):
        return []
    clean = np.where(np.isfinite(pitches), pitches, 0)
    rounded = np.rint(ndimage.median_filter(clean, size=5)).astype(int)
    rounded[(confidence < threshold) | ~np.isfinite(pitches)] = -1
    for first, last in list(_runs(rounded)):
        if first and last < len(rounded) and last - first <= 5 and rounded[first-1] == rounded[last] >= 0:
            rounded[first:last] = rounded[first-1]
    for first, last in list(_runs(rounded)):
        if rounded[first] >= 0 and last - first < minimum_frames:
            rounded[first:last] = -1

    notes = []
    for first, last in _runs(rounded):
        pitch = int(rounded[first])
        if pitch < 0:
            continue
        center = clean[first:last]
        credible = (confidence[first:last] >= threshold) & (abs(center - pitch) < 1.15)
        if not np.any(credible):
            continue
        centers = np.arange(first, last)
        curve = np.interp(centers, centers[credible], center[credible] - pitch)
        curve = ndimage.median_filter(curve, size=3)
        start = round(max(0, (first - .5) * step), 5)
        end = round((last - .5) * step, 5)
        indexes = np.unique(np.r_[0:len(curve):max(2, (len(curve) + 390) // 390), len(curve) - 1])
        bends = [(0, round(float(curve[0]), 3))]
        for index in indexes[1:]:
            when = round((first + index) * step - start, 5)
            bends.append((when, round(float(curve[index]), 3)))
        notes.append(Note(start, end, pitch, 77, track, tuple(bends)))
    return notes
