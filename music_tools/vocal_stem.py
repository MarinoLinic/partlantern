"""Run the UVR MDX-Net Voc FT stereo vocal separator with ONNX Runtime."""
from __future__ import annotations

from math import gcd

import numpy as np
from scipy import fft, signal

MODEL_RATE = 44100
FFT_SIZE = 6144
HOP = 1024


def resample(samples, source_rate, target_rate):
    if source_rate == target_rate:
        return samples
    divisor = gcd(source_rate, target_rate)
    return signal.resample_poly(samples, target_rate // divisor, source_rate // divisor, axis=0)


def isolate_vocals(samples, rate, model, progress=lambda completed, total: None):
    """Estimate the vocal stem; preserve the input sample rate and channel count."""
    import onnxruntime as ort

    options = ort.SessionOptions()
    options.intra_op_num_threads = 5
    options.inter_op_num_threads = 1
    session = ort.InferenceSession(str(model), sess_options=options, providers=["CPUExecutionProvider"])
    model_input = session.get_inputs()[0]
    if model_input.shape[1:] != [4, 3072, 256]:
        raise ValueError("Expected the UVR-MDX-NET-Voc_FT ONNX model.")
    stereo = resample(samples.astype(np.float32), rate, MODEL_RATE)
    if stereo.ndim == 1:
        stereo = np.column_stack((stereo, stereo))
    if stereo.shape[1] != 2:
        raise ValueError("Vocal separation requires mono or stereo audio.")
    window = signal.windows.hann(FFT_SIZE, sym=False).astype(np.float32)
    total = (256 - 1) * HOP
    trim = FFT_SIZE // 2
    usable = total - 2 * trim
    overlap = 16 * HOP
    stride = usable - overlap
    padded = np.pad(stereo, ((2 * trim, total), (0, 0)))
    result = np.zeros((len(stereo) + usable, 2), dtype=np.float32)
    weights = np.zeros(len(result), dtype=np.float32)
    blend = np.ones(usable, dtype=np.float32)
    blend[:overlap] = np.linspace(0, 1, overlap, endpoint=False)
    blend[-overlap:] = 1 - blend[:overlap]
    starts = range(0, len(stereo), stride)
    for index, start in enumerate(starts):
        chunk = padded[start:start + total + FFT_SIZE]
        frames = np.lib.stride_tricks.sliding_window_view(chunk.T, FFT_SIZE, axis=1)[:, ::HOP]
        spec = fft.rfft(frames * window, axis=-1).transpose(0, 2, 1)
        model_spec = np.stack((spec.real, spec.imag), axis=1).reshape(4, -1, 256)[:, :3072].copy()
        model_spec[:, :3] = 0
        predicted = session.run(None, {model_input.name: model_spec[None]})[0][0]
        output = np.zeros(spec.shape, dtype=np.complex64)
        output[:, :3072] = predicted[::2] + 1j * predicted[1::2]
        temporal = fft.irfft(output.transpose(0, 2, 1), n=FFT_SIZE, axis=-1) * window
        waveform = np.zeros((len(chunk), 2), dtype=np.float32)
        norm = np.zeros(len(chunk), dtype=np.float32)
        for frame, block in enumerate(temporal.transpose(1, 2, 0)):
            offset = frame * HOP
            waveform[offset:offset + FFT_SIZE] += block
            norm[offset:offset + FFT_SIZE] += window ** 2
        selected = slice(2 * trim, total)
        current = blend if index else blend.copy()
        if index == 0:
            current[:overlap] = 1
        result[start:start + usable] += current[:, None] * waveform[selected] / norm[selected, None]
        weights[start:start + usable] += current
        progress(index + 1, len(starts))
    result = result[:len(stereo)] / np.maximum(weights[:len(stereo), None], 1e-8)
    back = resample(result, MODEL_RATE, rate)[:len(samples)]
    return back if samples.ndim == 2 else back.mean(axis=1)
