"""Connect the reference-assisted analysis to Music Tools projects."""
from __future__ import annotations

import json
import subprocess
import tempfile
from pathlib import Path

import numpy as np
from scipy.io import wavfile

from .audio import ffmpeg
from .core import MAX_SECONDS, Project, Track, save_project
from .duet import cancel_playback, playback_clock, warp_reference
from .mix import TrackMix
from .vocal_pitch import crepe_trace, rmvpe_trace, segment_notes
from .vocal_stem import isolate_vocals

ANALYSIS_RATE = 24000


def read_audio(path, *, rate=ANALYSIS_RATE, maximum=MAX_SECONDS):
    if not path.is_file():
        raise ValueError(f"Audio file is missing: {path}")
    result = subprocess.run([
        ffmpeg(), "-v", "error", "-nostdin", "-i", str(path), "-map", "0:a:0",
        "-t", str(maximum + 1), "-ac", "2", "-ar", str(rate), "-f", "f32le", "pipe:1",
    ], capture_output=True, check=False, timeout=180, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    if result.returncode:
        raise ValueError(result.stderr.decode("utf-8", errors="replace").strip())
    waveform = np.frombuffer(result.stdout, dtype="<f4").reshape(-1, 2)
    if not 0 < len(waveform) <= maximum * rate:
        raise ValueError(f"Use a nonempty audio file no longer than {maximum} seconds.")
    return waveform


def isolate_duet(recording, reference, target, vocal_model, progress):
    if target.exists():
        raise ValueError("Choose a new output directory for the stems.")
    if vocal_model is not None and not vocal_model.is_file():
        raise ValueError("The vocal model file could not be found.")
    rate = ANALYSIS_RATE
    recorded = read_audio(recording)
    playback = read_audio(reference, maximum=900)
    clock, matches = playback_clock(recorded, playback, rate)
    aligned = warp_reference(playback, len(recorded), rate, clock)
    progress(f"Playback reference starts at {clock[0, 1]:.4f} seconds.")
    harmony = cancel_playback(recorded, aligned, rate)
    progress("Estimated the added voice.")
    if vocal_model is not None:
        lead = isolate_vocals(aligned, rate, vocal_model,
                              lambda n, total: progress(f"Lead vocals {n}/{total}") if n % 10 == 1 else None)
    else:
        lead = aligned
    summary = {
        "recording": str(recording.resolve()), "reference": str(reference.resolve()),
        "duration": len(recorded) / rate, "clock": clock.tolist(), "matching_windows": matches.tolist(),
        "lead_is_vocal_stem": vocal_model is not None, "lead": str((target / "lead.wav").resolve()),
        "harmony": str((target / "harmony.wav").resolve()),
    }
    target.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".duet-", dir=target.parent) as work:
        stage = Path(work) / "stems"
        stage.mkdir()
        wavfile.write(stage / "harmony.wav", rate, harmony)
        wavfile.write(stage / "lead.wav", rate, lead)
        (stage / "alignment.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
        stage.rename(target)
    return summary


def duet_tracks(lead="Lead", harmony="Harmony"):
    return [
        Track(lead, program=48, voice="strings", mix=TrackMix(gain_db=-5, pan=-.30)),
        Track(harmony, program=11, voice="strings_mallet", mix=TrackMix(gain_db=-3, pan=.30)),
    ]


def transcribe_duet(lead, harmony, model, title, target, *, engine="crepe", source_url=""):
    if target.exists() or not model.is_file():
        raise ValueError("Choose a new project filename and an existing pitch ONNX model.")
    tracker, threshold = {"crepe": (crepe_trace, .45), "rmvpe": (rmvpe_trace, .29)}[engine]
    inputs = [read_audio(path) for path in (lead, harmony)]
    if len(inputs[0]) != len(inputs[1]):
        raise ValueError("The two stems must share the same recording timeline and length.")
    duration = len(inputs[0]) / ANALYSIS_RATE
    notes = []
    for index, waveform in enumerate(inputs):
        trace = tracker(waveform, ANALYSIS_RATE, model, minimum=38, maximum=90)
        confidence = np.where(trace[:, 2] >= max(np.quantile(trace[:, 2], .95) * .025, 1e-5), trace[:, 1], 0)
        notes.extend(note for note in segment_notes(trace[:, 0], confidence, track=index, threshold=threshold)
                     if note.end <= duration)
    if not notes:
        raise ValueError("No sustained vocal notes were detected.")
    project = Project(
        title, notes, duet_tracks(), source_url=source_url, source_seconds=duration,
        method=f"Reference-assisted vocal isolation and {engine.upper()} pitch tracking",
        review="Draft. Check vocal identity, soft entrances, and note boundaries against both stems.",
    )
    save_project(Path(target), project, create=True)
    return project
