"""Run NeuralNote 1.1.0 transcription without loading the VST."""
from __future__ import annotations

from pathlib import Path
from zipfile import BadZipFile, ZipFile

import numpy as np

from .runtime import app_data_dir

HOP = 256
RATE = 22050
STEP = HOP / RATE
MIDI_OFFSET = 21
MODELS = "neuralnote-v1.1.0.zip"


def model_path() -> Path:
    current = app_data_dir() / "models" / MODELS
    previous = Path.home() / "MusicTools" / "models" / MODELS
    return previous if not current.is_file() and previous.is_file() else current


def posteriorgrams(samples, bundle=None):
    import onnxruntime as ort

    bundle = Path(bundle) if bundle is not None else model_path()
    try:
        with ZipFile(bundle) as models:
            features_model = models.read("features.onnx")
            cnn_model = models.read("cnn.onnx")
    except FileNotFoundError:
        raise ValueError(f"NeuralNote model missing at {bundle}. See README for model setup.") from None
    except (BadZipFile, KeyError) as error:
        raise ValueError(f"Invalid NeuralNote model bundle at {bundle}.") from error

    options = ort.SessionOptions()
    options.intra_op_num_threads = 2
    options.inter_op_num_threads = 1
    cnn = ort.InferenceSession(cnn_model, sess_options=options, providers=["CPUExecutionProvider"])
    frontend = ort.InferenceSession(features_model, sess_options=options, providers=["CPUExecutionProvider"])

    # Compute CQT and its normalization across the whole clip as upstream does.
    # Batch the much wider harmonic/CNN tensors with the model's 10-frame context.
    frames = (samples.size + HOP - 1) // HOP
    audio = np.pad(samples, (0, max(0, 4096 - samples.size)))
    raw, = frontend.run(None, {frontend.get_inputs()[0].name: audio.reshape(1, -1, 1)})
    lowest = raw.min(keepdims=True)
    span = raw.max(keepdims=True) - lowest
    raw_id, low_id, span_id = (item.name for item in cnn.get_inputs())
    window, context = 768, 10
    outputs = [[], [], []]
    for first in range(0, frames, window):
        left = max(0, first - context)
        last = min(frames, first + window)
        right = last + context
        computed = cnn.run(["note", "onset", "contour"], {
            raw_id: raw[:, left:right], low_id: lowest, span_id: span,
        })
        for stream, part in zip(outputs, computed):
            stream.append(part[first - left:last - left])
    return tuple(np.concatenate(parts, axis=0) for parts in outputs)


def decode(notes, onsets, *, onset, frame, minimum_ms):
    # Adapted from NeuralNote's Notes.cpp and Notes.h (Damien Ronssin,
    # Tibor Vass and contributors). Apache-2.0, see third_party/neuralnote/LICENSE.
    if len(notes) < 3:
        return []
    rise = np.minimum(notes[2:] - notes[1:-1], notes[2:] - notes[:-2])
    np.maximum(rise, 0, out=rise)
    if (peak := rise.max()) > 0:
        onsets = onsets.copy()
        np.maximum(onsets[2:], rise * (onsets.max() / peak), out=onsets[2:])
    peaks = (onsets[:-1] >= onset) & (onsets[:-1] >= onsets[1:])
    peaks[1:] &= onsets[1:-1] >= onsets[:-2]

    remaining = notes.copy()
    limit = int(minimum_ms / 1000 / STEP + .5)
    tail = len(notes) - 1
    bins = notes.shape[1]
    gap = 11
    events = []

    for first, pitch in np.argwhere(peaks)[::-1]:
        stop, quiet = first + 1, 0
        while stop < tail and quiet < gap:
            quiet = quiet + 1 if remaining[stop, pitch] < frame else 0
            stop += 1
        stop -= quiet
        if stop - first > limit:
            amplitude = remaining[first:stop, pitch].mean(dtype=np.float64)
            events.append((first, stop, pitch, amplitude))
            remaining[first:stop, max(0, pitch - 1):pitch + 2] = 0

    # Recover sustained notes that lack a detected onset, strongest frames first.
    candidates = np.flatnonzero(remaining.ravel() > frame)
    by_energy = np.argsort(-remaining.ravel()[candidates], kind="stable")
    for index in candidates[by_energy]:
        center, pitch = divmod(int(index), bins)
        if remaining[center, pitch] == 0:
            continue
        remaining[center, pitch] = 0
        neighbors = slice(max(0, pitch - 1), pitch + 2)
        bounds = []
        for direction in (-1, 1):
            cursor, quiet = center + direction, 0
            while 0 < cursor < tail and quiet < gap:
                quiet = quiet + 1 if remaining[cursor, pitch] < frame else 0
                remaining[cursor, neighbors] = 0
                cursor += direction
            bounds.append(cursor - direction * (quiet + 1))
        first, stop = bounds
        if stop - first > limit:
            amplitude = notes[first:stop, pitch].mean(dtype=np.float64)
            events.append((first, stop, pitch, amplitude))
    return sorted(events)


def transcribe_audio(path, *, onset, frame, minimum_ms):
    from scipy.io import wavfile

    rate, pcm = wavfile.read(path)
    if rate != RATE or pcm.ndim != 1 or pcm.dtype != np.int16:
        raise ValueError("NeuralNote audio must be 22,050 Hz mono PCM16.")
    if not pcm.size or not np.any(pcm):
        return []
    notes, onsets, _ = posteriorgrams(pcm.astype(np.float32) / 32768)
    return [
        (start * STEP, end * STEP, pitch + MIDI_OFFSET, amplitude, None)
        for start, end, pitch, amplitude in decode(
            notes, onsets, onset=onset, frame=frame, minimum_ms=minimum_ms,
        )
    ]
