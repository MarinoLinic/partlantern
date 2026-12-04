"""Saved mixer settings shared by the editor and audio renderer."""
from dataclasses import dataclass, field
from .effects import Effect

AUTOMATION = {"gain_db": (-60, 12), "pan": (-1, 1), "reverb_send": (0, 1)}


@dataclass(frozen=True)
class TrackMix:
    gain_db: float = 0
    pan: float = 0
    mute: bool = False
    solo: bool = False
    effects: tuple[Effect, ...] = ()
    reverb_send: float = 0
    automation: dict[str, tuple[tuple[float, float], ...]] = field(default_factory=dict)

    def __post_init__(self):
        if not -60 <= self.gain_db <= 12 or not -1 <= self.pan <= 1:
            raise ValueError("Track gain must be −60 to +12 dB and pan must be −100 to +100.")
        if type(self.mute) is not bool or type(self.solo) is not bool:
            raise ValueError("Mute and solo must be on or off.")
        if len(self.effects) > 16:
            raise ValueError("Use up to 16 effect slots per rack.")
        if not 0 <= self.reverb_send <= 1:
            raise ValueError("Reverb send must be between 0 and 100%.")
        curves = {}
        for param, points in self.automation.items():
            if param not in AUTOMATION:
                raise ValueError(f"Unknown automation parameter: {param}")
            low, high = AUTOMATION[param]
            curve = tuple((float(t), float(v)) for t, v in points)
            if len(curve) > 2000 or any(not (0 <= t <= 300 and low <= v <= high) for t, v in curve):
                raise ValueError(f"{param} automation is out of range.")
            if any(a[0] >= b[0] for a, b in zip(curve, curve[1:])):
                raise ValueError("Automation times must be in increasing order.")
            if curve:
                curves[param] = curve
        object.__setattr__(self, "automation", curves)


@dataclass(frozen=True)
class MasterMix:
    gain_db: float = 0
    reverb: float = 0
    room_size: float = .72
    damping: float = .55
    width: float = 1
    delay: float = 0
    delay_ms: float = 320
    feedback: float = .32
    effects: tuple[Effect, ...] = ()
    reverb_return_db: float = 0
    decay_seconds: float | None = None

    def __post_init__(self):
        ratios = (self.reverb, self.room_size, self.damping, self.width, self.delay)
        if not all(0 <= value <= 1 for value in ratios):
            raise ValueError("Reverb, room size, damping, width, and delay must be 0 to 100%.")
        if not -60 <= self.gain_db <= 12 or not 20 <= self.delay_ms <= 1200 or not 0 <= self.feedback <= .8:
            raise ValueError("Master gain must be −60 to +12 dB, delay 20–1200 ms, and feedback 0–80%.")
        if len(self.effects) > 16:
            raise ValueError("Use up to 16 effect slots per rack.")
        if not -60 <= self.reverb_return_db <= 12:
            raise ValueError("Reverb return must be -60 to +12 dB.")


@dataclass(frozen=True)
class AudioClip:
    file: str
    start: float
    duration: float
    source_duration: float
    trim_start: float = 0

    def __post_init__(self):
        if not self.file:
            raise ValueError("An audio clip needs a recording.")
        if not 0 <= self.trim_start < self.source_duration or not .002 <= self.duration <= self.source_duration - self.trim_start + 1e-8:
            raise ValueError("Choose a trim and length within the recording.")
        if not self.start >= 0:
            raise ValueError("An audio layer must start at or after zero.")

    @property
    def end(self):
        return self.start + self.duration


@dataclass(frozen=True)
class AudioTrack:
    name: str
    file: str
    start: float
    duration: float
    source_duration: float
    trim_start: float = 0
    mix: TrackMix = field(default_factory=TrackMix)
    clips: tuple[AudioClip, ...] | None = None
    takes: tuple[AudioClip, ...] = ()

    def __post_init__(self):
        if not self.name.strip():
            raise ValueError("An audio layer needs a name.")
        AudioClip(self.file, self.start, self.duration, self.source_duration, self.trim_start)
        for group in ("clips", "takes"):
            items = getattr(self, group)
            if items is not None:
                object.__setattr__(self, group, tuple(AudioClip(**item) if isinstance(item, dict) else item
                                                     for item in items))

    @property
    def active_clips(self):
        if self.clips is not None:
            return self.clips
        return (AudioClip(self.file, self.start, self.duration, self.source_duration, self.trim_start),)

    @property
    def end(self):
        return max((clip.end for clip in self.active_clips), default=0)


def audible_layers(project):
    layers = [*project.tracks, *project.audio_tracks]
    has_solo = any(layer.mix.solo and not layer.mix.mute for layer in layers)
    return [not layer.mix.mute and (layer.mix.solo or not has_solo) for layer in layers]
