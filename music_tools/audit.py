"""Check for a sub-octave bass component below the written chord voicing."""
from __future__ import annotations

import tempfile
import wave
from pathlib import Path

from .audio import decode
from .core import Project, pitch_name


def sub_octaves(project: Project):
    import numpy as np
    from scipy.signal import find_peaks

    if not project.chords or not project.source_file:
        raise ValueError("A source recording and chord markers are required for the octave check.")
    with tempfile.TemporaryDirectory(prefix="music-tools-audit-") as directory:
        decoded = Path(directory) / "source.wav"
        decoded_length = decode(Path(project.source_file), decoded, sample_rate=22050, channels=1)
        with wave.open(str(decoded), "rb") as source:
            rate = source.getframerate()
            audio = np.frombuffer(source.readframes(source.getnframes()), dtype="<i2").astype(float)

    fft_size = 65536
    bins = np.fft.rfftfreq(fft_size, 1 / rate)
    markers = sorted(project.chords, key=lambda c: c.time)
    windows = []

    for index, chord in enumerate(markers):
        finish = markers[index + 1].time if index < len(markers) - 1 else decoded_length
        sounding = [n.pitch for n in project.notes if n.start <= chord.time + .20 <= n.end
                    and project.tracks[n.track].voice != "sub"]
        if not sounding or finish - chord.time < 1.05:
            continue
        root = min(sounding)
        pitch = root - 12
        freq = 440 * 2 ** ((pitch - 69) / 12)
        if freq < 20:
            continue
        size = min(1.4, finish - chord.time - .55)
        starts = np.arange(chord.time + .45, min(finish - size - .12, chord.time + 4.75) + .001, .2)
        passed = []
        levels = []

        for start in starts:
            samples = audio[int(start * rate):int((start + size) * rate)]
            if not len(samples):
                continue
            spectrum = np.abs(np.fft.rfft(samples * np.hanning(len(samples)), n=fft_size))
            peaks = find_peaks(spectrum)[0]
            frequencies = bins[peaks]
            powers = spectrum[peaks]
            def peak(lo, hi):
                found = powers[(frequencies >= freq * lo) & (frequencies <= freq * hi)]
                return float(found.max()) if found.size else 1e-5
            signal = max(1e-5, peak(.987, 1.013))
            floor = max(1., peak(.965, .987), peak(1.013, 1.035))
            vs_root = 20 * np.log10(signal / max(1., peak(1.97, 2.03)))
            vs_mix = 20 * np.log10(signal / max(1., spectrum.max()))
            vs_local = 20 * np.log10(signal / floor)
            passed.append(vs_root >= -26 and vs_mix >= -33 and vs_local >= 4)
            levels.append(vs_mix)

        if passed:
            coverage = float(sum(passed) / len(passed))
            windows.append({
                "time": chord.time, "chord": chord.label, "root": pitch_name(root),
                "candidate_pitch": pitch, "candidate_name": pitch_name(pitch),
                "windows": len(passed), "coverage": round(coverage, 3),
                "median_db_vs_mix_peak": round(float(np.median(levels)), 1),
                "persistent": coverage >= .65 and len(passed) >= 2,
            })

    return {
        "method": "Sub-octave spectral peak measured below the lowest written pitch at each chord",
        "interpretation": "A persistent component can be a separate bass note or a sub oscillator in the source instrument.",
        "chords": windows,
    }
