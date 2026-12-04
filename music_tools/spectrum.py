"""Frequency analysis of the PCM samples used for playback."""
import math
import wave

import numpy as np

FFT_SIZE = 8192
WINDOW = np.hanning(FFT_SIZE)


def analyze(samples, rate):
    samples = np.asarray(samples, dtype=np.float32) / 32768
    samples = samples[-FFT_SIZE:]
    if samples.ndim == 1:
        samples = samples[:, None]
    lengths = ((0, FFT_SIZE-len(samples)), (0, 0))
    amplitudes = np.abs(np.fft.rfft(np.pad(samples, lengths) * WINDOW[:, None], axis=0))
    amplitudes = np.sqrt(np.mean(amplitudes ** 2, axis=1)) * (2 / WINDOW.sum())
    frequency = np.fft.rfftfreq(FFT_SIZE, 1/rate)
    top = min(20000, rate*.48)
    points = np.geomspace(20, top, 280)
    db = 20 * np.log10(np.maximum(1e-6, amplitudes))
    db = np.interp(points, frequency, db)
    bins = np.flatnonzero((frequency >= 20) & (frequency <= top))
    peak = bins[np.argmax(amplitudes[bins])]
    level = float(20 * np.log10(max(1e-6, amplitudes[peak])))
    if level < -95:
        hz = None
    else:
        before, center, after = np.log(np.maximum(1e-12, amplitudes[peak-1:peak+2]))
        denominator = before - 2*center + after
        offset = np.clip(.5 * (before - after) / denominator, -.5, .5) if denominator else 0
        hz = round(float((peak + offset) * rate/FFT_SIZE), 1)
    return points, db, hz, round(level, 1)


def inspect_wav(path, seconds):
    if not math.isfinite(seconds) or seconds < 0:
        raise ValueError("Choose a nonnegative analysis position.")
    with wave.open(str(path), "rb") as wav:
        rate, channels = wav.getframerate(), wav.getnchannels()
        if wav.getsampwidth() != 2 or wav.getnframes() == 0 or not 8000 <= rate <= 192000:
            raise ValueError("Spectrum analysis expects a nonempty 16-bit PCM WAV.")
        start = min(max(0, wav.getnframes() - FFT_SIZE), round(min(seconds, wav.getnframes()/rate) * rate))
        wav.setpos(start)
        samples = np.frombuffer(wav.readframes(FFT_SIZE), dtype="<i2").reshape(-1, channels)
    hz, db, peak, level = analyze(samples, rate)
    return {"at_seconds": round(start/rate, 5), "peak_hz": peak, "peak_dbfs": level,
            "bands": [[round(float(h), 2), round(float(d), 1)] for h, d in zip(hz, db)]}
