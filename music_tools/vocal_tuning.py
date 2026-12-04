"""Apply explicit, time-local pitch edits to an isolated vocal WAV."""
from __future__ import annotations

import json
import subprocess

import numpy as np
from scipy.io import wavfile

from .audio import ffmpeg


def _read_edits(path, rate, frames):
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    if not isinstance(data, list) or not data:
        raise ValueError("Provide a JSON array of pitch edits.")
    edits = []
    for edit in data:
        if not isinstance(edit, dict) or set(edit) != {"start", "end", "semitones"}:
            raise ValueError("Each pitch edit needs start, end, and semitones.")
        start, end, semitones = (float(edit[key]) for key in ("start", "end", "semitones"))
        if not (0 <= start < end <= frames / rate and end - start >= .06 and -12 <= semitones <= 12):
            raise ValueError("Use non-overlapping ranges of at least 60 ms within the WAV and shifts within ±12 semitones.")
        edits.append((round(start * rate), round(end * rate), semitones))
    edits.sort()
    if any(right[0] < left[1] for left, right in zip(edits, edits[1:])):
        raise ValueError("Pitch edits cannot overlap.")
    return edits


def _shift(samples, rate, semitones):
    channels = samples.shape[1]
    ratio = 2 ** (semitones / 12)
    result = subprocess.run([
        ffmpeg(), "-v", "error", "-nostdin", "-f", "f32le", "-ar", str(rate), "-ac", str(channels),
        "-i", "pipe:0", "-af", f"rubberband=pitch={ratio:.10f}:formant=preserved:pitchq=quality",
        "-f", "f32le", "-c:a", "pcm_f32le", "pipe:1",
    ], input=samples.astype("<f4", copy=False).tobytes(), capture_output=True, check=False, timeout=180,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    if result.returncode:
        raise RuntimeError(result.stderr.decode("utf-8", errors="replace").strip())
    return np.frombuffer(result.stdout, dtype="<f4").reshape(-1, channels)


def tune_vocal(source, edits_path, target):
    if target.suffix.lower() != ".wav" or target.exists():
        raise ValueError("Choose a new .wav output filename.")
    rate, original = wavfile.read(source)
    if original.ndim == 2 and original.shape[1] > 2:
        raise ValueError("Use a mono or stereo vocal WAV.")
    if original.dtype == np.uint8:
        samples = (original.astype(np.float32) - 128) / 128
    elif np.issubdtype(original.dtype, np.signedinteger):
        samples = original.astype(np.float32) / (np.iinfo(original.dtype).max + 1.0)
    else:
        samples = original.astype(np.float32)
    if not np.all(np.isfinite(samples)):
        raise ValueError("The source WAV contains invalid samples.")
    channels = samples[:, None] if samples.ndim == 1 else samples
    output = channels.copy()
    edits = _read_edits(edits_path, rate, len(samples))
    padding = round(.30 * rate)
    for start, end, amount in edits:
        if not amount:
            continue
        left, right = max(0, start - padding), min(len(samples), end + padding)
        context = np.pad(channels[left:right], ((padding - start + left, padding - right + end), (0, 0)))
        shifted = _shift(context, rate, amount)
        selection = shifted[padding:padding + end - start]
        if len(selection) != end - start:
            raise RuntimeError("The pitch-shifted region is shorter than the requested edit.")
        fade = min(round(.012 * rate), len(selection) // 2)
        weight = np.ones(len(selection), dtype=np.float32)
        if fade:
            phase = np.linspace(0, np.pi / 2, fade, dtype=np.float32)
            weight[:fade] = np.sin(phase) ** 2
            weight[-fade:] = weight[:fade][::-1]
        output[start:end] += (selection - channels[start:end]) * weight[:, None]
    target.parent.mkdir(parents=True, exist_ok=True)
    with target.open("xb") as stream:
        wavfile.write(stream, rate, output[:, 0] if original.ndim == 1 else output)
    return {"output": str(target.resolve()), "edits": len(edits), "duration": len(samples) / rate}
