"""Local audio takes. Opening a device is an explicit editor action."""
from dataclasses import dataclass, replace
import math
from pathlib import Path
import subprocess
import tempfile
from uuid import uuid4
import wave

from .audio import decode
from .core import MAX_AUDIO_TRACKS, MAX_SECONDS, ROOT, add_melody
from .mix import AudioClip, AudioTrack, TrackMix
from .runtime import app_data_dir, voice_midi


@dataclass(frozen=True)
class Device:
    index: int
    name: str
    host: str
    rate: int
    inputs: int
    outputs: int

    @property
    def label(self):
        return f"{self.name}  ({self.host}, {self.index})"


def devices():
    import sounddevice as sd

    hosts = sd.query_hostapis()
    return [
        Device(i, entry["name"], hosts[entry["hostapi"]]["name"], round(entry["default_samplerate"]),
               entry["max_input_channels"], entry["max_output_channels"])
        for i, entry in enumerate(sd.query_devices())
    ]


def new_take_path(folder):
    destination = app_data_dir() / "takes" / folder.name
    destination.mkdir(parents=True, exist_ok=True)
    return destination / f"take-{uuid4().hex[:16]}.wav"


def append_take(project, file, name, start, duration):
    track = AudioTrack(name, str(file.resolve()), start, duration, duration, mix=TrackMix(gain_db=-6))
    updated = replace(project, audio_tracks=[*project.audio_tracks, track])
    updated.validate()
    return updated


def import_take(project, source, folder, start, name):
    if len(project.audio_tracks) >= MAX_AUDIO_TRACKS or not 0 <= start <= MAX_SECONDS - .002:
        raise ValueError("The project has no room for an audio layer at that position.")
    target = new_take_path(folder)
    duration = decode(source, target)
    return append_take(project, target, name, start, duration)


def append_passes(project, file, offset, duration, period, track=None):
    spans = []
    for number in range(max(1, math.ceil(duration / period - 1e-9))):
        first = number * period
        length = min(period, duration - first, MAX_SECONDS - offset)
        if length >= .002:
            spans.append(AudioClip(str(file.resolve()), offset, length, duration, first))
    if not spans:
        raise ValueError("The input did not capture a usable take.")
    if track is None:
        primary = spans[0]
        layer = AudioTrack(f"Vocal {len(project.audio_tracks) + 1}", primary.file, primary.start, primary.duration,
                           primary.source_duration, mix=TrackMix(gain_db=-6), takes=tuple(spans))
        updated = replace(project, audio_tracks=[*project.audio_tracks, layer])
    else:
        layers = list(project.audio_tracks)
        layer = layers[track]
        layers[track] = replace(layer, takes=(*(layer.takes or layer.active_clips), *spans),
                                clips=layer.active_clips or (spans[0],))
        updated = replace(project, audio_tracks=layers)
    updated.validate()
    return updated


def vocal_melody(project, index, clip=None, *, workspace=None):
    layer = project.audio_tracks[index]
    if clip is None:
        if len(layer.active_clips) != 1:
            raise ValueError("Select a clip or take and its phrase to convert.")
        clip = layer.active_clips[0]
    python, entry = voice_midi(ROOT)
    if not python.is_file() or not entry.is_file():
        raise ValueError("Set up the companion Voice MIDI tool to convert a take.")
    stop = clip.trim_start + clip.duration
    source = (workspace or Path.cwd()) / clip.file
    with tempfile.TemporaryDirectory(prefix="music-tools-vocal-") as work:
        midi = Path(work) / "Sung melody.mid"
        result = subprocess.run(
            [str(python), "-X", "utf8", str(entry), "transcribe", str(source), "--range",
             f"{clip.trim_start:.9f}:{stop:.9f}", "-o", str(midi), "--print-json"],
            capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=180,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
        if result.returncode or not midi.is_file():
            raise ValueError(f"Voice MIDI could not convert this take. {(result.stderr or result.stdout).strip()[-400:]}")
        merged = add_melody(project, midi, clip.start)
    for i in range(len(project.tracks), len(merged.tracks)):
        merged.tracks[i] = replace(merged.tracks[i], name=f"{layer.name} · MIDI", mix=TrackMix(mute=True))
    return merged


class TakeRecorder:
    """Record a selected mono input, optionally alongside a stereo backing."""

    def __init__(self, rate, limit_seconds, *, period=0, count_in=0, beat=.5, beats_per_bar=4, click=False):
        self.rate = rate
        self.limit = round(limit_seconds * rate) if period else math.floor(limit_seconds * rate)
        self.stream = None
        self.frames = 0
        self.level = 0.
        self.overruns = False
        self.chunks = []
        self.backing = None
        self.lead = None
        self.period = round(period * rate)
        self.count_in = round(count_in * rate)
        self.click = click
        self.beat_frames = max(1, round(beat * rate))
        self.beats_per_bar = beats_per_bar
        self.output_frames = 0
        self.offset_frames = 0

    def _capture(self, sample, channel, lead=0):
        import numpy as np

        if self.lead is None:
            self.lead = lead
        skip = min(self.lead, len(sample))
        self.lead -= skip
        take = sample[skip:skip + self.limit - self.frames, channel]
        if take.size:
            self.chunks.append(take.astype("<i2", copy=False).tobytes())
            self.frames += len(take)
            self.level = min(1., float(np.max(np.abs(take.astype(np.int32)))) / 32768)
        return self.frames < self.limit

    def start(self, mic, channel, *, output=None, backing_path=None, offset=0):
        import numpy as np
        import sounddevice as sd

        requested = channel + 1
        if not 1 <= requested <= mic.inputs or self.limit < round(.002 * self.rate):
            raise ValueError("Choose a valid input channel and a starting point within the project.")
        self.offset_frames = round(offset * self.rate)

        def input_only(data, _frames, _times, status):
            self.overruns |= bool(status.input_overflow)
            if not self._capture(data, channel):
                raise sd.CallbackStop

        def overdub(data, out, frames, times, status):
            self.overruns |= bool(status.input_overflow or status.output_underflow)
            self.write_backing(out, frames)
            lead = min(round(.25 * self.rate), max(0, round(
                (times.outputBufferDacTime - times.inputBufferAdcTime) * self.rate
            )))
            if not self._capture(data, channel, lead + self.count_in):
                raise sd.CallbackStop

        try:
            sd.check_input_settings(device=mic.index, channels=requested, dtype="int16", samplerate=self.rate)
            if output is not None and (backing_path or self.count_in or self.click):
                sd.check_output_settings(device=output.index, channels=2, dtype="int16", samplerate=self.rate)
                if backing_path:
                    with wave.open(str(backing_path), "rb") as wav:
                        if wav.getframerate() != self.rate or wav.getnchannels() != 2 or wav.getsampwidth() != 2:
                            raise ValueError("The backing render does not match the recording device.")
                        self.backing = np.frombuffer(wav.readframes(wav.getnframes()), dtype="<i2").reshape(-1, 2)
                stream = sd.Stream(samplerate=self.rate, device=(mic.index, output.index), channels=(requested, 2),
                                   dtype="int16", callback=overdub)
            else:
                stream = sd.InputStream(samplerate=self.rate, device=mic.index, channels=requested,
                                        dtype="int16", callback=input_only)
            try:
                stream.start()
            except Exception:
                stream.close()
                raise
            self.stream = stream
        except sd.PortAudioError as error:
            raise OSError(str(error)) from error

    def write_backing(self, out, frames):
        import numpy as np

        index = np.arange(self.output_frames, self.output_frames + frames) - self.count_in
        self.output_frames += frames
        relative = index % self.period if self.period else index
        position = relative + self.offset_frames
        out.fill(0)
        if self.backing is not None:
            valid = (index >= 0) & (position < len(self.backing))
            if self.period:
                valid &= index < self.limit
            out[valid] = self.backing[position[valid]]
        if self.count_in or self.click:
            clock = np.where(index < 0, index + self.count_in, relative)
            phase = clock % self.beat_frames / self.rate
            accent = (clock // self.beat_frames) % self.beats_per_bar == 0
            frequency = np.where(accent, 1760, 1320)
            tone = np.sin(2 * np.pi * frequency * phase) * (np.maximum(0, 1 - phase / .035) ** 3) * 5200
            if not self.click:
                tone[index >= 0] = 0
            out[:] = np.clip(out.astype(np.int32) + tone.astype(np.int32)[:, None], -32768, 32767)

    @property
    def running(self):
        import sounddevice as sd

        try:
            return self.stream is not None and self.stream.active
        except sd.PortAudioError:
            self.overruns = True
            return False

    def finish(self, file):
        import sounddevice as sd

        if self.stream:
            stream, self.stream = self.stream, None
            try:
                stream.stop()
            except sd.PortAudioError:
                self.overruns = True
            try:
                stream.close()
            except sd.PortAudioError:
                self.overruns = True
        duration = self.frames / self.rate
        if duration < .002:
            raise ValueError("The input did not capture any usable audio.")
        with file.open("xb") as output, wave.open(output, "wb") as wav:
            wav.setparams((1, 2, self.rate, self.frames, "NONE", "not compressed"))
            for piece in self.chunks:
                wav.writeframesraw(piece)
        return duration
