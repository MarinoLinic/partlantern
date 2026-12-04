"""FFmpeg source decoding, local note estimation, and offline instruments."""
from __future__ import annotations

import contextlib
import logging
import sys
import os
import shutil
import subprocess
import tempfile
import wave
from bisect import bisect_right
from dataclasses import replace
from pathlib import Path

from .core import MAX_SECONDS, ROOT, Note, Project, Track, make_nonoverlapping, save_project
from .expression import events as lane_events, lanes
from .effects import Effect, VST, load_vst, process_effects
from .mix import MasterMix, TrackMix, audible_layers
from .runtime import vst3_dirs

SAMPLE_RATE = 44100


def ffmpeg() -> str:
    command = os.environ.get("MT_FFMPEG", "ffmpeg")
    if not shutil.which(command):
        raise ValueError("FFmpeg was not found. Install it on PATH or set MT_FFMPEG.")
    return command


def decode(source: Path, target: Path, *, sample_rate: int = SAMPLE_RATE, channels: int = 2):
    if not source.is_file():
        raise ValueError(f"Source file is missing: {source}")
    if source.resolve() == target.resolve():
        raise ValueError("Use a different destination for source audio.")
    cmd = [
        ffmpeg(), "-hide_banner", "-loglevel", "error", "-nostdin", "-n",
        "-i", str(source), "-map", "0:a:0", "-vn", "-t", str(MAX_SECONDS + 1),
        "-ac", str(channels), "-ar", str(sample_rate), "-c:a", "pcm_s16le", str(target),
    ]
    result = subprocess.run(cmd, capture_output=True, text=True, errors="replace",
                            timeout=90, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    if result.returncode:
        raise ValueError(result.stderr.strip() or "FFmpeg could not decode the source audio.")
    length = wav_duration(target)
    if length > MAX_SECONDS:
        raise ValueError(f"Sources are limited to {MAX_SECONDS} seconds. Trim the clip first.")
    return length


def wav_duration(path: Path) -> float:
    with wave.open(str(path), "rb") as audio:
        return audio.getnframes() / audio.getframerate()


def basic_pitch_events(audio, *, onset, frame, minimum_ms):
    # Basic Pitch logs a warning for each optional inference backend on import.
    disable_level = logging.root.manager.disable
    logging.disable(logging.WARNING)
    try:
        from basic_pitch import FilenameSuffix, build_icassp_2022_model_path
        from basic_pitch.inference import Model, predict
    finally:
        logging.disable(disable_level)
    model = Model(build_icassp_2022_model_path(FilenameSuffix.onnx))
    with contextlib.redirect_stdout(sys.stderr):
        _, _, events = predict(audio, model, onset_threshold=onset,
                               frame_threshold=frame, minimum_note_length=minimum_ms)
    return events


def transcribe(source: Path, title: str, *, source_url="", engine="basic-pitch",
               onset=None, frame=None, minimum_ms=None) -> Project:
    if engine == "neuralnote":
        from .neuralnote import transcribe_audio

        estimate = transcribe_audio
        method, defaults = "NeuralNote 1.1.0 · ONNX", (.50, .30, 125)
    elif engine == "basic-pitch":
        estimate = basic_pitch_events
        method, defaults = "Basic Pitch · ONNX", (.45, .25, 95)
    else:
        raise ValueError(f"Unknown transcription engine: {engine}")
    onset = defaults[0] if onset is None else onset
    frame = defaults[1] if frame is None else frame
    minimum_ms = defaults[2] if minimum_ms is None else minimum_ms
    if not (0 < onset < 1 and 0 < frame < 1 and 20 <= minimum_ms <= 2000):
        raise ValueError("Use onset and frame thresholds between 0 and 1 and a minimum length of 20–2000 ms.")
    with tempfile.TemporaryDirectory(prefix="music-tools-") as scratch:
        audio = Path(scratch) / "source.wav"
        duration = decode(source, audio, sample_rate=22050, channels=1)
        events = estimate(audio, onset=onset, frame=frame, minimum_ms=minimum_ms)
    notes = []
    for start, end, pitch, strength, _ in events:
        start, end = round(max(0, start), 5), round(min(duration, end), 5)
        if end - start >= .002:
            notes.append(Note(start, end, int(pitch), min(127, max(1, round(float(strength) * 127)))))
    if not notes:
        raise ValueError("No notes detected. Try a lower onset threshold or a clearer isolated recording.")
    return Project(
        title, notes=make_nonoverlapping(notes), tracks=[Track("Detected notes")],
        source_file=str(source.resolve()), source_url=source_url, source_seconds=duration,
        method=method,
        review=f"Automatic draft · onset {onset:g}, frame {frame:g}, minimum {minimum_ms:g} ms",
    )


def scan_plugins() -> list[Path]:
    plugins = set()
    for folder in vst3_dirs():
        for current, dirs, files in os.walk(folder):
            for name in dirs.copy():
                if name.lower().endswith(".vst3"):
                    plugins.add(Path(current) / name)
                    dirs.remove(name)
            plugins.update(Path(current) / name for name in files if name.lower().endswith(".vst3"))
    return sorted(plugins, key=lambda p: str(p).casefold())


def _synth_note(track: Track, note: Note, length: int, rate: int):
    import numpy as np

    seconds = np.arange(length, dtype=np.float32) / rate
    frequency = 440 * 2 ** ((note.pitch - 69) / 12)
    if note.bends:
        times, offsets = zip(*note.bends)
        pitch = np.interp(seconds, times, offsets)
        increment = 2 * np.pi * frequency * np.exp2(pitch/12) / rate
        phase = np.cumsum(increment) + .38 * (note.pitch % 11)
    else:
        phase = 2 * np.pi * frequency * seconds
    if track.voice == "glide":
        phase += .52 * (note.pitch % 7)
        signal = (.57*np.sin(phase) + .24*np.sin(2*phase) + .13*np.sin(3*phase)
                  + .07*np.sin(4*phase) + .045*np.sin(6*phase))
        return signal * (1-np.exp(-seconds*1.3)) * (.89+.11*np.sin(seconds*1.8+.4*note.pitch))
    if track.percussion:
        random = np.random.default_rng(int(note.start * rate) + note.pitch)
        return random.uniform(-1, 1, length) * np.exp(-seconds * 22) * .28
    if track.voice.startswith("strings"):
        signal = (.63 * np.sin(phase) + .22 * np.sin(phase * 2.001)
                  + .12 * np.sin(phase * 3) + .06 * np.sin(phase * 4.003))
        strings = signal * (1 - np.exp(-seconds * 10)) * (.91 + .09 * np.sin(seconds * 30))
        strike = 1 - np.exp(-seconds * 220)
        if track.voice == "strings_keys":
            piano = (np.sin(phase) + .28 * np.sin(phase * 2) * np.exp(-seconds * 6))
            return strings * .73 + piano * strike * np.exp(-seconds * 2.3) * .34
        if track.voice == "strings_mallet":
            mallet = np.sin(phase) + .26 * np.sin(phase * 3.02) * np.exp(-seconds * 10)
            return strings * .79 + mallet * strike * np.exp(-seconds * 3.3) * .38
        return strings
    if track.voice == "mallet":
        return (np.sin(phase) * np.exp(-seconds * 3.5)
                + .22 * np.sin(phase * 3.02) * np.exp(-seconds * 12)) * (1 - np.exp(-seconds * 220))
    if track.voice == "sub":
        return .55 * (np.sin(phase) + .13 * np.sin(phase * 2)) * (1 - np.exp(-seconds * 14))
    if track.voice == "bass":
        return (.9 * np.sin(phase) + .18 * np.sin(phase * 2)) * (1 - np.exp(-seconds * 45))
    return (.74 * np.sin(phase + .65 * np.sin(phase * 2) * np.exp(-seconds * 2.7))
            + .18 * np.sin(phase * 2) * np.exp(-seconds * 1.6)) * (
               .58 * np.exp(-seconds * 1.5) + .42) * (1 - np.exp(-seconds * 180))


def _sustained_releases(project: Project):
    """Keep released notes ringing under the pedal for built-in instruments."""
    windows = {}
    down = {}
    for event in sorted(project.sustain, key=lambda e: e.time):
        if project.tracks[event.track].percussion:
            continue
        if event.value >= 64:
            down.setdefault(event.track, event.time)
        elif event.track in down:
            windows.setdefault(event.track, []).append((down.pop(event.track), event.time))
    for track, start in down.items():
        windows.setdefault(track, []).append((start, project.performance_end))

    starts = {track: [start for start, _ in ranges] for track, ranges in windows.items()}
    releases = [note.end for note in project.notes]
    next_on = {}
    for index in sorted(range(len(project.notes)), key=lambda i: project.notes[i].start, reverse=True):
        note = project.notes[index]
        key = (note.track, note.pitch)
        if note.track in windows:
            window = bisect_right(starts[note.track], note.end)-1
            if window >= 0:
                stop = windows[note.track][window][1]
                if note.end < stop:
                    releases[index] = max(note.end, min(stop, next_on.get(key, stop)))
        next_on[key] = note.start
    return releases


def _stereo_gains(settings):
    gain = 10 ** (settings.gain_db / 20)
    return gain * (1 - max(0, settings.pan)), gain * (1 + min(0, settings.pan))


def _audio_layer(layer, rate, name, workspace):
    import numpy as np

    source = (workspace or Path.cwd()) / layer.file
    if not source.is_file():
        raise ValueError(f"Audio layer is missing: {name} ({source})")
    command = [
        ffmpeg(), "-v", "error", "-nostdin", "-ss", str(layer.trim_start), "-i", str(source),
        "-map", "0:a:0", "-vn", "-t", str(layer.duration), "-ac", "2", "-ar", str(rate), "-f", "f32le", "pipe:1",
    ]
    result = subprocess.run(command, capture_output=True, timeout=90, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    if result.returncode or not result.stdout:
        raise ValueError(f"Could not read audio layer {name}: {result.stderr.decode(errors='replace').strip()}")
    stereo = np.frombuffer(result.stdout, dtype="<f4").reshape(-1, 2).T.copy()
    # Very short fades prevent clicks at clip boundaries after trimming.
    ramp = min(round(.004 * rate), stereo.shape[1] // 2)
    if ramp:
        fade = np.linspace(0, 1, ramp, dtype=np.float32)
        stereo[:, :ramp] *= fade
        stereo[:, -ramp:] *= fade[::-1]
    return stereo


def _master_slots(settings):
    slots = []
    if settings.delay:
        slots.append(Effect("delay", {"delay_seconds": settings.delay_ms / 1000,
                                      "feedback": settings.feedback, "mix": settings.delay}))
    if settings.reverb:
        slots.append(Effect("reverb", {"room_size": settings.room_size, "damping": settings.damping,
                                       "wet_level": settings.reverb, "width": settings.width}))
    return [*slots, *settings.effects]


def has_vst(project):
    mixes = [project.master, *(t.mix for t in [*project.tracks, *project.audio_tracks])]
    return any(t.instrument for t in project.tracks) or any(
        slot.vst and not slot.bypass for settings in mixes for slot in settings.effects
    )


def _requires_native_vst(project):
    mixes = [project.master, *(track.mix for track in [*project.tracks, *project.audio_tracks])]
    plugins = [track.instrument for track in project.tracks]
    plugins.extend(slot.vst for mix in mixes for slot in mix.effects if not slot.bypass)
    return any(
        spec and (spec.state or spec.automation or Path(spec.path).stem.startswith(("SWAM ", "Electra")))
        for spec in plugins
    )


def _builtin_track(track, notes, rate, length):
    import numpy as np

    audio = np.zeros((2, length), dtype=np.float32)
    for note, end_time in notes:
        start, release = round(note.start * rate), round(end_time * rate)
        release_seconds = .28 if track.voice.startswith("strings") else .12
        end = min(length, release + round(release_seconds * rate))
        signal = _synth_note(track, note, end - start, rate)
        key_off = round(note.end * rate)
        if key_off < release:
            decay = np.arange(end-key_off, dtype=np.float32) / rate
            signal[key_off-start:] *= np.exp(-decay*1.35)
        if end > release:
            signal[release-start:] *= np.linspace(1, 0, end-release, dtype=np.float32) ** 2
        signal *= .19 * (note.velocity / 127.0) ** 1.35
        pan = 0.0 if track.voice == "sub" else max(-.34, min(.34, (note.pitch-61) / 110))
        audio[0, start:end] += signal * (1-pan)
        audio[1, start:end] += signal * (1+pan)
    return audio


def render(project: Project, target: Path, *, plugin: Path | None = None, preset: Path | None = None,
           sample_rate: int = SAMPLE_RATE, workspace: Path | None = None):
    import numpy as np

    project.validate()
    if not (project.notes or project.audio_tracks):
        raise ValueError("Add notes or audio layers before rendering.")
    if target.exists():
        raise FileExistsError(f"Output already exists: {target}")
    if preset and not plugin:
        raise ValueError("Choose a VST3 instrument with the preset.")
    rate = sample_rate
    if not 8000 <= rate <= 192000:
        raise ValueError("Choose a sample rate from 8,000 to 192,000 Hz.")
    if _requires_native_vst(project):
        if plugin:
            raise ValueError("Set instrument overrides in Studio for projects with native plug-in settings.")
        from .runtime import native_executable

        executable = native_executable(ROOT)
        if executable is None:
            raise ValueError("Build Partlantern from source to enable the native VST3 renderer.")
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "project.json"
            save_project(source, project, create=True)
            run = subprocess.run(
                [str(executable), "--render", str(workspace or ROOT), str(source), str(target.resolve()), str(rate)],
                capture_output=True, text=True, errors="replace",
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            )
            if run.returncode:
                raise ValueError(f"Native VST3 render failed: {run.stderr.strip() or run.returncode}")
        from scipy.io import wavfile

        actual_rate, pcm = wavfile.read(target)
        peak = np.max(np.abs(pcm.astype(np.float32)), initial=0) / 32768
        return {"duration": len(pcm) / actual_rate, "peak": round(float(peak), 5),
                "sample_rate": actual_rate}
    duration = project.performance_end + .65
    mix = np.zeros((2, int(duration * rate)), dtype=np.float32)
    reverb_bus = None
    audible = audible_layers(project)
    override = VST(str(plugin), preset=str(preset or "")) if plugin else None
    lane_groups = [[] for _ in project.tracks]
    if override or any(track.instrument and audible[i] for i, track in enumerate(project.tracks)):
        for track_id, _, expressive, notes in lanes(project):
            lane_groups[track_id].append((expressive, notes))
    releases = _sustained_releases(project) if project.sustain else (n.end for n in project.notes)
    groups = [[] for _ in project.tracks]
    for note, end in zip(project.notes, releases):
        groups[note.track].append((note, end))

    def sum_layer(audio, settings, offset=0):
        nonlocal mix, reverb_bus
        if settings.effects:
            audio = process_effects(audio, settings.effects, rate)
        stop = offset + audio.shape[1]
        if stop > mix.shape[1]:
            mix = np.pad(mix, ((0, 0), (0, stop-mix.shape[1])))
        def envelope(parameter):
            points = settings.automation.get(parameter)
            base = getattr(settings, parameter)
            if not points:
                return base
            times, values = zip(*points)
            if times[0]:
                times, values = (0, *times), (base, *values)
            return np.interp(np.arange(offset, stop) / rate, times, values).astype(np.float32)

        if settings.automation:
            gain = np.power(10., envelope("gain_db") / 20)
            pan = envelope("pan")
            audio[0] *= gain * (1 - np.maximum(0, pan))
            audio[1] *= gain * (1 + np.minimum(0, pan))
        else:
            audio *= np.asarray(_stereo_gains(settings), dtype=np.float32)[:, None]
        mix[:, offset:stop] += audio
        send = envelope("reverb_send")
        if settings.reverb_send or "reverb_send" in settings.automation:
            if reverb_bus is None:
                reverb_bus = np.zeros((2, stop), dtype=np.float32)
            elif stop > reverb_bus.shape[1]:
                reverb_bus = np.pad(reverb_bus, ((0, 0), (0, stop - reverb_bus.shape[1])))
            reverb_bus[:, offset:stop] += audio * send

    override_instrument = load_vst(override, instrument=True) if override else None
    for index, track in enumerate(project.tracks):
        if not audible[index] or not groups[index]:
            continue
        seconds = min(duration, max(end for _, end in groups[index]) + .65)
        spec = override or track.instrument
        if spec:
            instrument = override_instrument if override else load_vst(spec, instrument=True)
            seconds = duration if override else seconds + 1.5
            audio = np.zeros((2, int(seconds * rate)), dtype=np.float32)
            sustain = [event for event in project.sustain if event.track == index]
            for expressive, notes in lane_groups[index]:
                if notes:
                    events = [(data, when) for when, data in lane_events(notes, 0, expressive, sustain)]
                    if spec.preset:
                        instrument.load_preset(str(Path(spec.preset).resolve()))
                        for name, value in spec.parameters.items():
                            instrument.parameters[name].raw_value = value
                    rendered = instrument(events, seconds, rate, reset=True)
                    size = min(rendered.shape[1], audio.shape[1])
                    audio[:, :size] += rendered[:, :size]
        else:
            audio = _builtin_track(track, groups[index], rate, int(seconds * rate))
        sum_layer(audio, track.mix)
    for index, layer in enumerate(project.audio_tracks, start=len(project.tracks)):
        if not audible[index] or not layer.active_clips:
            continue
        clips = sorted(layer.active_clips, key=lambda clip: clip.start)
        start = round(clips[0].start * rate)
        audio = np.zeros((2, round(layer.end * rate) - start), dtype=np.float32)
        previous = None
        for clip in clips:
            if previous and abs(previous.end - clip.start) < 1e-8:
                overlap = min(.004, clip.trim_start, previous.duration / 2, clip.duration / 2)
                source = replace(clip, start=clip.start - overlap, trim_start=clip.trim_start - overlap,
                                 duration=clip.duration + overlap)
            else:
                source = clip
            position = round(source.start * rate) - start
            frames = min(round(source.duration * rate), audio.shape[1] - position)
            stereo = _audio_layer(source, rate, layer.name, workspace)[:, :frames]
            audio[:, position:position + stereo.shape[1]] += stereo
            previous = clip
        sum_layer(audio, layer.mix, start)
    if reverb_bus is not None and np.any(reverb_bus):
        master = project.master
        wet = process_effects(reverb_bus, [Effect("reverb", {
            "room_size": master.room_size, "damping": master.damping, "width": master.width, "wet_level": 1,
        })], rate)
        if wet.shape[1] > mix.shape[1]:
            mix = np.pad(mix, ((0, 0), (0, wet.shape[1] - mix.shape[1])))
        mix[:, :wet.shape[1]] += wet * 10 ** (master.reverb_return_db / 20)
    slots = _master_slots(project.master)
    if slots:
        mix = process_effects(mix, slots, rate)
    mix *= 10 ** (project.master.gain_db / 20)
    peak = float(np.max(np.abs(mix)))
    if not np.isfinite(peak):
        raise ValueError("The selected instrument returned silence or invalid samples.")
    # Keep the output of older, unmixed MIDI projects while allowing faders
    # and master gain to control the level of an arranged mix.
    legacy = (
        not project.audio_tracks
        and replace(project.master, effects=()) == MasterMix()
        and all(slot.bypass for slot in project.master.effects)
        and all(not track.instrument and replace(track.mix, effects=()) == TrackMix()
                and all(slot.bypass for slot in track.mix.effects) for track in project.tracks)
    )
    if peak < 1e-7 and legacy:
        raise ValueError("The selected instrument returned silence.")
    gain = min(3 if legacy else 1, .92 / peak) if peak else 1
    pcm = (mix.T * gain * 32767).astype("<i2")
    target.parent.mkdir(parents=True, exist_ok=True)
    with target.open("xb") as output, wave.open(output, "wb") as wav:
        wav.setnchannels(2)
        wav.setsampwidth(2)
        wav.setframerate(rate)
        wav.writeframes(pcm.tobytes())
    return {"duration": mix.shape[1] / rate, "peak": round(peak * gain, 5), "sample_rate": rate}


def render_mp3(project: Project, target: Path, *, plugin: Path | None = None, preset: Path | None = None,
               sample_rate: int = SAMPLE_RATE, workspace: Path | None = None):
    if target.exists():
        raise FileExistsError(f"Output already exists: {target}")
    encoder = ffmpeg()
    target.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".music-tools-audio-", dir=target.parent) as folder:
        wav = Path(folder) / "mix.wav"
        encoded = Path(folder) / "mix.mp3"
        mix = render(project, wav, plugin=plugin, preset=preset, sample_rate=sample_rate, workspace=workspace)
        rates = (8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000)
        rate = min(rates, key=lambda value: abs(value - mix["sample_rate"]))
        result = subprocess.run(
            [encoder, "-hide_banner", "-loglevel", "error", "-nostdin", "-n", "-i", str(wav),
             "-c:a", "libmp3lame", "-q:a", "2", "-ar", str(rate), str(encoded)],
            capture_output=True, text=True, errors="replace",
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
        if result.returncode:
            raise ValueError(f"MP3 encoding failed: {result.stderr.strip() or result.returncode}")
        if os.name == "nt":
            encoded.rename(target)
        else:
            os.link(encoded, target)
    return {**mix, "sample_rate": rate}
