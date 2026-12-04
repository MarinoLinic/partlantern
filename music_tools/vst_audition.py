"""Play a VST3 instrument through the existing JUCE host in an editor worker."""

from collections import deque
import json
from pathlib import Path
import sys

import numpy as np
import sounddevice

from .effects import VST, load_vst


def instrument(request):
    plugin = load_vst(VST(request["path"], preset=request["preset"] or ""), instrument=True)
    for name, value in request["parameters"].items():
        set_parameter(plugin, name, value)
    return plugin


def set_parameter(plugin, name, value):
    try:
        plugin._get_parameter(name).raw_value = value
    except (AttributeError, KeyError, RuntimeError, ValueError):
        # Each host can expose slightly different controller names.
        key = "".join(char for char in name.lower() if char.isalnum())
        for slug, param in plugin.parameters.items():
            names = (slug, param.name)
            if any("".join(char for char in item.lower() if char.isalnum()) == key for item in names):
                param.raw_value = value
                return


class Piano:
    def __init__(self, request):
        self.plugin = instrument(request)
        self.rate = request["rate"]
        self.commands = deque()
        self.held = set()

    def render(self, frames):
        midi = []
        while self.commands:
            command = self.commands.popleft()
            if "preset" in command:
                self.plugin.load_preset(command["preset"])
                midi.extend((bytes((0x90, note, 92)), 0.) for note in sorted(self.held))
            for name, value in command.get("parameters", {}).items():
                set_parameter(self.plugin, name, value)
            if "notes" in command:
                notes = set(command["notes"])
                midi.extend((bytes((0x80, note, 0)), 0.) for note in sorted(self.held - notes))
                midi.extend((bytes((0x90, note, 92)), 0.) for note in sorted(notes - self.held))
                self.held = notes
        return self.plugin(midi, frames / self.rate, self.rate, num_channels=2,
                           buffer_size=frames, reset=False).T


def run(request_path, ready):
    request = json.loads(Path(request_path).read_text(encoding="utf-8"))
    device = next((setting["default_output_device"] for setting in sounddevice.query_hostapis()
                   if "WASAPI" in setting["name"] and setting["default_output_device"] >= 0), None)
    settings = sounddevice.query_devices(device, "output")
    request["rate"] = round(settings["default_samplerate"])
    channels = min(2, settings["max_output_channels"])
    piano = Piano(request)
    ready = Path(ready)
    piano.render(512)
    quiet_left = 0

    def output(destination, frames, _time, _status):
        nonlocal quiet_left
        try:
            if not piano.commands and not piano.held and quiet_left <= 0:
                destination.fill(0.)
                return
            samples = piano.render(frames)
            if piano.held or np.max(np.abs(samples), initial=0.) > .0001:
                quiet_left = piano.rate // 4
            else:
                quiet_left -= frames
            if destination.shape[1] == 1:
                samples = samples.mean(axis=1, keepdims=True)
            destination[:len(samples)] = np.clip(samples, -1., 1.)
            destination[len(samples):] = 0.
        except Exception as error:
            ready.with_suffix(".failed").write_text(str(error), encoding="utf-8")
            raise sounddevice.CallbackAbort from error

    with sounddevice.OutputStream(device=device, samplerate=piano.rate, channels=channels,
                                  dtype="float32", latency="low", blocksize=512, callback=output):
        ready.touch()
        for line in sys.stdin:
            piano.commands.append(json.loads(line))


if __name__ == "__main__":
    try:
        run(*sys.argv[1:])
    except (OSError, ValueError, RuntimeError, sounddevice.PortAudioError) as error:
        raise SystemExit(str(error)) from error
