"""Saved effect slots and the stereo processor chain."""
from dataclasses import dataclass, field
import math
from pathlib import Path
import sys


# Parameter label, default, minimum, maximum. The knob identifiers are the
# Pedalboard constructor names and are also used by the JSON mix interface.
PROCESSORS = {
    "highpass": ("High-pass filter", {"cutoff_frequency_hz": ("Cutoff (Hz)", 80, 20, 12000)}),
    "lowpass": ("Low-pass filter", {"cutoff_frequency_hz": ("Cutoff (Hz)", 8000, 20, 20000)}),
    "low_shelf": ("Low shelf EQ", {"cutoff_frequency_hz": ("Frequency (Hz)", 180, 20, 16000),
                                   "gain_db": ("Gain (dB)", 0, -24, 24)}),
    "bell": ("Parametric EQ", {"cutoff_frequency_hz": ("Frequency (Hz)", 1000, 20, 16000),
                               "gain_db": ("Gain (dB)", 0, -24, 24), "q": ("Q", 1, .1, 20)}),
    "high_shelf": ("High shelf EQ", {"cutoff_frequency_hz": ("Frequency (Hz)", 7000, 20, 16000),
                                     "gain_db": ("Gain (dB)", 0, -24, 24)}),
    "gate": ("Noise gate", {"threshold_db": ("Threshold (dBFS)", -48, -90, 0),
                            "ratio": ("Ratio", 8, 1, 40), "attack_ms": ("Attack (ms)", 3, .1, 250),
                            "release_ms": ("Release (ms)", 120, 5, 2000)}),
    "compressor": ("Compressor", {"threshold_db": ("Threshold (dBFS)", -18, -60, 0),
                                  "ratio": ("Ratio", 3, 1, 40), "attack_ms": ("Attack (ms)", 12, .1, 250),
                                  "release_ms": ("Release (ms)", 120, 5, 2000)}),
    "limiter": ("Limiter", {"threshold_db": ("Threshold (dBFS)", -2, -40, 0),
                            "release_ms": ("Release (ms)", 100, 5, 1000)}),
    "gain": ("Gain", {"gain_db": ("Gain (dB)", 0, -60, 24)}),
    "delay": ("Delay", {"delay_seconds": ("Time (s)", .32, .02, 1.2),
                         "feedback": ("Feedback (0–1)", .3, 0, .8), "mix": ("Mix (0–1)", .2, 0, 1)}),
    "reverb": ("Room reverb", {"room_size": ("Room size (0–1)", .68, 0, 1),
                               "damping": ("Damping (0–1)", .55, 0, 1), "width": ("Width (0–1)", 1, 0, 1),
                               "wet_level": ("Mix (0–1)", .24, 0, 1)}),
}


@dataclass(frozen=True)
class VST:
    path: str
    plugin_name: str = ""
    preset: str = ""
    parameters: dict[str, float] = field(default_factory=dict)
    state: list[int] = field(default_factory=list)
    automation: dict[str, list[tuple[float, float]]] = field(default_factory=dict)

    def __post_init__(self):
        if Path(self.path).suffix.lower() != ".vst3":
            raise ValueError("Select a Windows VST3 plugin (.vst3).")
        if self.preset and Path(self.preset).suffix.lower() != ".vstpreset":
            raise ValueError("The preset must be a .vstpreset file.")
        if not all(isinstance(name, str) and 0 <= value <= 1 for name, value in self.parameters.items()):
            raise ValueError("VST3 parameter overrides must be normalized values from 0 to 1.")


@dataclass(frozen=True)
class Effect:
    kind: str
    settings: dict[str, float] = field(default_factory=dict)
    bypass: bool = False
    vst: VST | None = None
    tail_seconds: float = 2

    def __post_init__(self):
        if type(self.bypass) is not bool or not 0 <= self.tail_seconds <= 20:
            raise ValueError("Effect bypass must be on or off, and the plugin tail must be 0–20 seconds.")
        if self.kind == "vst3":
            if self.vst is None or self.settings:
                raise ValueError("A VST3 effect slot needs a plugin assignment.")
            return
        if self.kind not in PROCESSORS or self.vst is not None:
            raise ValueError(f"Unknown processor: {self.kind}")
        specs = PROCESSORS[self.kind][1]
        for key, value in self.settings.items():
            if key not in specs or not specs[key][2] <= value <= specs[key][3]:
                raise ValueError(f"Invalid setting for {PROCESSORS[self.kind][0]}: {key}")

    @property
    def label(self):
        return (self.vst.plugin_name or Path(self.vst.path).stem) if self.vst else PROCESSORS[self.kind][0]

    def values(self):
        return {key: spec[1] for key, spec in PROCESSORS[self.kind][1].items()} | self.settings

    @classmethod
    def from_json(cls, payload):
        return cls(**(payload | {"vst": VST(**payload["vst"]) if payload.get("vst") else None}))


def mix_patch(patch):
    if "effects" in patch:
        return patch | {"effects": tuple(Effect.from_json(slot) for slot in patch["effects"])}
    return patch


def load_vst(spec, *, instrument=None):
    import pedalboard

    path = Path(spec.path)
    if not path.exists():
        raise ValueError(f"VST3 is missing: {path}")
    load_path = path
    if sys.platform == "win32" and path.is_dir():
        binary = path / "Contents" / "x86_64-win" / path.name
        if binary.is_file():
            load_path = binary
    try:
        plugin = pedalboard.load_plugin(str(load_path.resolve()), plugin_name=spec.plugin_name or None,
                                        initialization_timeout=12)
        if instrument is True and not plugin.is_instrument:
            raise ValueError("This plugin belongs in an audio effect slot.")
        if instrument is False and not plugin.is_effect:
            raise ValueError("This plugin belongs on a MIDI instrument layer.")
        if spec.preset:
            plugin.load_preset(str(Path(spec.preset).resolve()))
        for name, value in spec.parameters.items():
            plugin.parameters[name].raw_value = value
    except (ImportError, RuntimeError, ValueError, KeyError, OSError) as error:
        raise ValueError(f"{path.stem}: {error}") from error
    return plugin


def plugin_info(spec):
    plugin = load_vst(spec)
    parameters = [(key, float(parameter.raw_value)) for key, parameter in plugin.parameters.items()]
    return {
        "name": plugin.name, "instrument": plugin.is_instrument, "effect": plugin.is_effect,
        "parameters": [{"key": key, "value": round(value, 6)} for key, value in parameters if 0 <= value <= 1],
    }


def _delay_tail(seconds, feedback):
    repeats = math.ceil(math.log(.001) / math.log(feedback)) if feedback else 1
    return min(18, max(1, repeats) * seconds)


def effect_tail(slots):
    tail = 0
    for slot in slots:
        if slot.bypass:
            continue
        if slot.kind == "vst3":
            tail += slot.tail_seconds
        elif slot.kind == "delay":
            values = slot.values()
            if values["mix"]:
                tail += _delay_tail(values["delay_seconds"], values["feedback"])
        elif slot.kind == "reverb":
            values = slot.values()
            if values["wet_level"]:
                tail += 1 + 5 * values["room_size"]
    return min(30, tail)


def process_effects(audio, slots, rate):
    import numpy as np
    import pedalboard as pb

    factories = {
        "highpass": pb.HighpassFilter, "lowpass": pb.LowpassFilter, "low_shelf": pb.LowShelfFilter,
        "bell": pb.PeakFilter, "high_shelf": pb.HighShelfFilter, "gate": pb.NoiseGate,
        "compressor": pb.Compressor, "limiter": pb.Limiter, "gain": pb.Gain, "delay": pb.Delay, "reverb": pb.Reverb,
    }
    chain = []
    for slot in slots:
        if slot.bypass:
            continue
        if slot.vst is not None:
            chain.append(load_vst(slot.vst, instrument=False))
            continue
        values = slot.values()
        if "cutoff_frequency_hz" in values:
            values["cutoff_frequency_hz"] = min(values["cutoff_frequency_hz"], rate * .47)
        if slot.kind == "reverb":
            values["dry_level"] = 1 - values["wet_level"]
        chain.append(factories[slot.kind](**values))
    if not chain:
        return audio
    tail = effect_tail(slots)
    if tail:
        audio = np.pad(audio, ((0, 0), (0, round(tail * rate))))
    rendered = pb.Pedalboard(chain)(audio, rate)
    if rendered.ndim != 2 or rendered.shape[0] != 2 or not np.isfinite(rendered).all():
        raise ValueError("The effect rack returned invalid stereo audio.")
    if rendered.shape[1] < audio.shape[1]:
        rendered = np.pad(rendered, ((0, 0), (0, audio.shape[1]-rendered.shape[1])))
    if tail:
        fade = min(round(.25 * rate), rendered.shape[1])
        rendered[:, -fade:] *= np.linspace(1, 0, fade, dtype=np.float32)
    return rendered
