"""Render an instrument that needs the JUCE-based compatibility host."""

import json
from pathlib import Path
import sys

import numpy as np
from scipy.io import wavfile

from .effects import VST, load_vst


def _key(name):
    return "".join(char for char in name.lower() if char.isalnum())


def render(request, output):
    rate = request["rate"]
    frames = request["frames"]
    spec = VST(request["path"], preset=request["preset"] or "")
    plugin = load_vst(spec, instrument=True)
    aliases = None
    lookup = getattr(plugin, "_get_parameter", None)

    def parameter(name):
        nonlocal aliases
        # The compatibility host exposes exact VST parameter names directly.
        # Fall back to its public alias map for names typed into project files.
        item = lookup(name) if lookup else None
        if item is not None:
            return item
        if aliases is None:
            aliases = {}
            for key, entry in plugin.parameters.items():
                aliases[_key(key)] = entry
                aliases.setdefault(_key(entry.name), entry)
        return aliases[_key(name)]

    if request.get("swam") and not spec.preset:
        parameter("Expression").raw_value = .58
    for name, value in request["parameters"].items():
        parameter(name).raw_value = value
    curves = []
    for name, points in request["automation"].items():
        if points:
            times, values = zip(*points)
            if times[0] < 0 or any(a >= b for a, b in zip(times, times[1:])) or any(
                not 0 <= value <= 1 for value in values
            ):
                raise ValueError(f"Invalid automation points for {name}")
            param = parameter(name)
            if times[0] > 0:
                times, values = (0, *times), (param.raw_value, *values)
            curves.append((param, times, values))

    # Keep one playing instance through the whole track, so bowing and releases
    # can continue across blocks without retriggering held notes.
    step = max(1, round(rate * .025)) if curves else frames
    samples = np.zeros((frames, 2), dtype=np.float32)
    messages = iter(request["events"])
    message = next(messages, None)
    for start in range(0, frames, step):
        end = min(start + step, frames)
        for param, times, values in curves:
            value = float(np.interp(start / rate, times, values))
            if value != param.raw_value:
                param.raw_value = value
        events = []
        while message and message[0] < end:
            frame, data = message
            events.append((bytes(data), (frame - start) / rate))
            message = next(messages, None)
        rendered = plugin(events, (end - start) / rate, rate, num_channels=2, reset=False)
        size = min(end - start, rendered.shape[1])
        samples[start:start + size] = rendered[:, :size].T
    wavfile.write(output, rate, samples)


if __name__ == "__main__":
    try:
        render(json.loads(Path(sys.argv[1]).read_text(encoding="utf-8")), sys.argv[2])
    except (OSError, RuntimeError, ValueError, KeyError) as error:
        raise SystemExit(str(error)) from error
