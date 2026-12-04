"""Shared project format, persistence, and MIDI export."""
from __future__ import annotations

import json
import math
import os
import re
import tempfile
from dataclasses import asdict, dataclass, field, replace
from pathlib import Path

from .expression import BEND_RANGE, events, lanes
from .midi_curves import bends_for_note, instrument_bends
from .mix import AudioTrack, MasterMix, TrackMix
from .effects import VST, mix_patch

ROOT = Path(__file__).resolve().parents[1]
PROJECTS = ROOT / ".local" / "projects"
MAX_SECONDS = 300
MAX_AUDIO_TRACKS = 24
PITCH_CLASSES = ("C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B")


def pitch_name(pitch: int) -> str:
    return f"{PITCH_CLASSES[pitch % 12]}{pitch // 12 - 1}"


def slug(name: str) -> str:
    value = re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")[:80]
    if not value or value in {"con", "prn", "nul", "aux", *(f"{p}{n}" for p in ("com", "lpt") for n in range(1, 10))}:
        raise ValueError("Use a project name with letters or numbers and a valid Windows folder name.")
    return value


@dataclass(frozen=True)
class Note:
    start: float
    end: float
    pitch: int
    velocity: int = 90
    track: int = 0
    bends: tuple[tuple[float, float], ...] = ()

    def __post_init__(self):
        if not (0 <= self.start < self.end <= MAX_SECONDS and self.end - self.start >= 0.002):
            raise ValueError(f"Note must last at least 2 ms and fall within {MAX_SECONDS} seconds.")
        if type(self.pitch) is not int or not 0 <= self.pitch <= 127:
            raise ValueError("MIDI pitch must be an integer from 0 to 127.")
        if type(self.velocity) is not int or not 1 <= self.velocity <= 127:
            raise ValueError("MIDI velocity must be an integer from 1 to 127.")
        if type(self.track) is not int or not 0 <= self.track <= 15:
            raise ValueError("Track must be an integer from 0 to 15.")
        points = tuple((float(t), float(p)) for t, p in self.bends)
        if points:
            if (points[0][0] != 0 or len(points) > 400 or
                any(not (0 <= t <= self.end-self.start + 1e-8 and abs(p) <= BEND_RANGE)
                    for t, p in points) or any(a[0] >= b[0] for a, b in zip(points, points[1:]))):
                raise ValueError("Pitch curves must start at zero and stay within the note and ±48 semitones.")
        object.__setattr__(self, "bends", points)


@dataclass(frozen=True)
class Track:
    name: str = "Keys"
    program: int = 0
    voice: str = "keys"
    percussion: bool = False
    mix: TrackMix = field(default_factory=TrackMix)
    instrument: VST | None = None
    soundfont: str | None = None

    def __post_init__(self):
        if not self.name or type(self.program) is not int or not 0 <= self.program <= 127:
            raise ValueError("Track requires a name and a General MIDI program from 0 to 127.")
        if self.voice not in {"keys", "strings", "mallet", "bass", "strings_keys", "strings_mallet", "sub", "glide"}:
            raise ValueError("Unknown built-in instrument voice.")


@dataclass(frozen=True)
class Chord:
    time: float
    label: str

    def __post_init__(self):
        if not 0 <= self.time <= MAX_SECONDS or not self.label:
            raise ValueError("Chord marker requires a time and a label.")


@dataclass(frozen=True)
class Sustain:
    time: float
    value: int
    track: int = 0

    def __post_init__(self):
        if not 0 <= self.time <= MAX_SECONDS:
            raise ValueError("Sustain time must fall within the project.")
        if type(self.value) is not int or not 0 <= self.value <= 127:
            raise ValueError("Sustain value must be an integer from 0 to 127.")
        if type(self.track) is not int or not 0 <= self.track <= 15:
            raise ValueError("Sustain track must be an integer from 0 to 15.")


@dataclass
class MidiClip:
    track: int
    start: float
    end: float
    name: str = ""

    def __post_init__(self):
        if not 0 <= self.start < self.end <= MAX_SECONDS or self.end - self.start < .002 - 1e-9:
            raise ValueError("Choose a clip of at least 2 ms within the project.")
        if type(self.track) is not int or not 0 <= self.track <= 15:
            raise ValueError("Choose a MIDI track.")


@dataclass
class Project:
    title: str
    notes: list[Note] = field(default_factory=list)
    tracks: list[Track] = field(default_factory=lambda: [Track()])
    chords: list[Chord] = field(default_factory=list)
    source_file: str = ""
    source_url: str = ""
    source_seconds: float = 0.0
    tempo: float = 120.0
    method: str = "Manual"
    review: str = ""
    version: int = 1
    sustain: list[Sustain] = field(default_factory=list)
    meter: tuple[int, int] | None = None
    audio_tracks: list[AudioTrack] = field(default_factory=list)
    master: MasterMix = field(default_factory=MasterMix)
    midi_clips: list[MidiClip] = field(default_factory=list)
    approved_mix: dict | None = None
    score_barlines: list[float] = field(default_factory=list)
    score_fifths: int | None = None
    score_credit: str = ""
    score_meters: list = field(default_factory=list)
    score_beat_map: list = field(default_factory=list)
    score_staff_overrides: list = field(default_factory=list)
    score_grid_offset: float = 0.0
    score_duration_overrides: list = field(default_factory=list)
    score_octave_shifts: list = field(default_factory=list)
    folder: str = ""

    def validate(self):
        if (not isinstance(self.folder, str) or len(self.folder) > 64
                or any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in self.folder)):
            raise ValueError("Use a folder name with up to 64 characters and no control characters.")
        slug(self.title)
        if self.version != 1:
            raise ValueError(f"Unsupported project version {self.version}.")
        if not 1 <= len(self.tracks) <= 16 or sum(t.percussion for t in self.tracks) > 1:
            raise ValueError("A project requires 1 to 16 tracks and at most one drum track.")
        if len(self.tracks) == 16 and not any(t.percussion for t in self.tracks):
            raise ValueError("MIDI has 15 pitched channels and one percussion channel.")
        if not 20 <= self.tempo <= 300 or not 0 <= self.source_seconds <= MAX_SECONDS:
            raise ValueError(f"Tempo must be 20–300 BPM and source duration at most {MAX_SECONDS} seconds.")
        if self.meter is not None:
            if len(self.meter) != 2 or any(type(value) is not int for value in self.meter):
                raise ValueError("Meter requires an integer numerator and denominator.")
            numerator, denominator = self.meter
            if not 1 <= numerator <= 255 or not 1 <= denominator <= 2 ** 255 or denominator & (denominator - 1):
                raise ValueError("Invalid MIDI time signature.")
        if self.score_barlines and (
            len(self.score_barlines) < 2 or self.score_barlines[0] != 0
            or self.score_barlines[-1] > MAX_SECONDS
            or any(not (b > a + 0.05) for a, b in zip(self.score_barlines, self.score_barlines[1:]))
        ):
            raise ValueError("Score barlines must be increasing timeline seconds starting at zero.")
        if self.score_fifths is not None and (
            type(self.score_fifths) is not int or not -7 <= self.score_fifths <= 7
        ):
            raise ValueError("The score key signature needs a number from −7 (flats) to 7 (sharps).")
        if len(self.notes) > 40000:
            raise ValueError("Project exceeds 40,000 notes.")
        if len(self.audio_tracks) > MAX_AUDIO_TRACKS:
            raise ValueError(f"A project can have up to {MAX_AUDIO_TRACKS} audio layers.")
        if any(layer.end > MAX_SECONDS or layer.source_duration > MAX_SECONDS for layer in self.audio_tracks):
            raise ValueError(f"Audio layers must fit within {MAX_SECONDS} seconds.")
        for layer in self.audio_tracks:
            if len(layer.active_clips) > 1024 or len(layer.takes) > 128:
                raise ValueError("This audio track exceeds its clip or take limit.")
            if any(clip.end > MAX_SECONDS + 1e-9 or clip.source_duration > MAX_SECONDS + 1e-9
                   for clip in (*layer.active_clips, *layer.takes)):
                raise ValueError("Audio clips and takes must fit within five minutes.")
        edges = {}
        for clip in sorted(self.midi_clips, key=lambda c: (c.track, c.start)):
            if clip.track >= len(self.tracks) or clip.start < edges.get(clip.track, 0):
                raise ValueError("MIDI clips on a track cannot overlap.")
            edges[clip.track] = clip.end
        if len(self.sustain) > 40000:
            raise ValueError("Project exceeds 40,000 sustain events.")
        if any(event.track >= len(self.tracks) for event in self.sustain):
            raise ValueError("Sustain refers to a track that does not exist.")
        occupied = {}
        for note in sorted(self.notes, key=lambda n: (n.track, n.pitch, n.start)):
            if note.track >= len(self.tracks):
                raise ValueError("Note refers to a track that does not exist.")
            if note.bends and self.tracks[note.track].percussion:
                raise ValueError("Pitch curves require a pitched instrument.")
            key = (note.track, note.pitch)
            if note.start < occupied.get(key, 0) - 1e-8:
                raise ValueError(f"Overlapping {pitch_name(note.pitch)} notes on track {note.track + 1}.")
            occupied[key] = note.end

    @property
    def duration(self) -> float:
        return max(self.source_seconds, self.performance_end,
                   max((clip.end for clip in self.midi_clips), default=0))

    @property
    def performance_end(self) -> float:
        return max(max((n.end for n in self.notes), default=0),
                   max((event.time for event in self.sustain), default=0),
                   max((layer.end for layer in self.audio_tracks), default=0))

    def channels(self):
        pitched = iter([*range(9), *range(10, 16)])
        return [9 if track.percussion else next(pitched) for track in self.tracks]


def load_project(path: Path) -> Project:
    payload, _ = read_project_document(path)
    return project_from_dict(payload)


def read_project_document(path: Path, *, history: bool = False) -> tuple[dict, dict]:
    payload = json.loads(path.read_text(encoding="utf-8-sig"))
    revisions = payload.pop("_history", {})
    library = path.parent.parent
    if library.name == "projects" and library.parent.name == ".local":
        local = library.parent.resolve()
        _relocate_project_assets(payload, local)
        if history:
            for direction in ("undo", "redo"):
                for revision in revisions.get(direction, [])[-12:]:
                    _relocate_project_assets(revision, local)
    return payload, revisions


def _relocate_project_assets(payload: dict, local: Path):
    def relocate(item, key):
        value = item.get(key)
        if not isinstance(value, str):
            return
        normalized = value.replace("\\", "/")
        parts = normalized.split("/")
        if ".local" not in parts:
            return
        index = len(parts) - parts[::-1].index(".local") - 1
        tail = parts[index + 1:]
        absolute = normalized.startswith("/") or re.match(r"^[A-Za-z]:/", normalized)
        if not absolute or not tail:
            return
        if any(part in {"", ".", ".."} or ":" in part for part in tail):
            return
        candidate = local.joinpath(*tail)
        if candidate.exists() and not Path(value).exists():
            item[key] = str(candidate)

    def plugin(spec):
        if spec:
            relocate(spec, "path")
            relocate(spec, "preset")

    def effects(rack):
        for slot in rack.get("effects", ()):
            plugin(slot.get("vst"))

    relocate(payload, "source_file")
    for track in payload.get("tracks", ()):
        plugin(track.get("instrument"))
        relocate(track, "soundfont")
        effects(track.get("mix", {}))
    for track in payload.get("audio_tracks", ()):
        relocate(track, "file")
        for clip in (*(track.get("clips") or ()), *track.get("takes", ())):
            relocate(clip, "file")
        effects(track.get("mix", {}))
    effects(payload.get("master", {}))
    if payload.get("approved_mix"):
        relocate(payload["approved_mix"], "file")


def project_from_dict(payload) -> Project:
    payload = dict(payload)
    payload["notes"] = [Note(**item) for item in payload.get("notes", [])]
    payload["chords"] = [Chord(**item) for item in payload.get("chords", [])]
    payload["sustain"] = [Sustain(**item) for item in payload.get("sustain", [])]
    payload["midi_clips"] = [MidiClip(**item) for item in payload.get("midi_clips", [])]
    if payload.get("meter") is not None:
        payload["meter"] = tuple(payload["meter"])
    if "tracks" in payload:
        payload["tracks"] = [
            Track(**(item | {
                "mix": TrackMix(**mix_patch(item.get("mix", {}))),
                "instrument": VST(**item["instrument"]) if item.get("instrument") else None,
            })) for item in payload["tracks"]
        ]
    payload["audio_tracks"] = [
        AudioTrack(**(item | {"mix": TrackMix(**mix_patch(item.get("mix", {})))})) for item in payload.get("audio_tracks", [])
    ]
    payload["master"] = MasterMix(**mix_patch(payload.get("master", {})))
    project = Project(**payload)
    project.validate()
    return project


def save_project(path: Path, project: Project, *, create: bool = False, history=None):
    project.validate()
    path.parent.mkdir(parents=True, exist_ok=True)
    payload = asdict(project)
    if history and (history.undo or history.redo):
        payload["_history"] = asdict(history)
    save_document(path, payload, create=create)


def save_document(path: Path, payload: dict, *, create: bool = False):
    content = json.dumps(payload, ensure_ascii=False, indent=2, allow_nan=False) + "\n"
    if create:
        with path.open("x", encoding="utf-8") as out:
            out.write(content)
        return
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, suffix=".tmp", delete=False) as out:
        out.write(content)
    os.replace(out.name, path)


def project_path(title: str, root: Path = PROJECTS) -> Path:
    return root / slug(title) / "project.json"


def write_midi(project: Project, target: Path):
    import mido

    project.validate()
    midi = mido.MidiFile(type=1, ticks_per_beat=960, charset="utf-8")
    tempo = mido.bpm2tempo(project.tempo)

    def delta_midi(events):
        prev = 0
        for seconds, message in events:
            tick = round(mido.second2tick(seconds, midi.ticks_per_beat, tempo))
            yield message.copy(time=tick - prev)
            prev = tick

    tempo_track = midi.add_track("Tempo and chords")
    tempo_track.append(mido.MetaMessage("set_tempo", tempo=tempo))
    if project.meter:
        numerator, denominator = project.meter
        tempo_track.append(mido.MetaMessage("time_signature", numerator=numerator, denominator=denominator))
    tempo_track.extend(delta_midi([
        (chord.time, mido.MetaMessage("marker", text=chord.label))
        for chord in sorted(project.chords, key=lambda c: c.time)
    ]))
    for track_id, channel, expressive, notes in lanes(project):
        sustain = [event for event in project.sustain if event.track == track_id]
        track = project.tracks[track_id]
        name = track.name if not expressive else f"{track.name} · Bend {channel + 1}"
        midi_track = midi.add_track(name)
        midi_track.append(mido.Message("program_change", program=track.program, channel=channel))
        midi_track.extend(delta_midi([
            (seconds, mido.Message.from_bytes(data)) for seconds, data in events(notes, channel, expressive, sustain)
        ]))
    target.parent.mkdir(parents=True, exist_ok=True)
    with target.open("xb") as out:
        midi.save(file=out)


def make_nonoverlapping(notes: list[Note]) -> list[Note]:
    result = []
    last_by_pitch = {}
    for note in sorted(notes, key=lambda n: (n.start, n.track, n.pitch, -n.end)):
        key = (note.track, note.pitch)
        previous = last_by_pitch.get(key)
        if previous is not None and previous.end > note.start:
            if note.end > previous.end:
                merged = Note(previous.start, note.end, note.pitch, previous.velocity, note.track)
                result[last_by_pitch[(key, "index")]] = merged
                last_by_pitch[key] = merged
            continue
        last_by_pitch[key] = note
        last_by_pitch[(key, "index")] = len(result)
        result.append(note)
    return result


def import_midi(path: Path, title: str) -> Project:
    import pretty_midi

    try:
        midi = pretty_midi.PrettyMIDI(str(path), charset="utf-8")
    except UnicodeDecodeError:
        midi = pretty_midi.PrettyMIDI(str(path), charset="latin1")
    tracks = []
    notes = []
    sustain = []
    for i, instrument in enumerate(midi.instruments):
        program = int(instrument.program)
        family = "bass" if 32 <= program <= 39 else "strings" if 40 <= program <= 55 else (
            "mallet" if program in {*range(8, 16), 108} else "keys"
        )
        times, offsets = instrument_bends(instrument) if not instrument.is_drum else ([], [])
        if offsets and any(offsets):
            family = "glide"
        tracks.append(Track(
            instrument.name or pretty_midi.program_to_instrument_name(program),
            program, family, instrument.is_drum,
        ))
        sustain.extend(
            Sustain(float(event.time), int(event.value), i)
            for event in instrument.control_changes if event.number == 64
        )
        for note in instrument.notes:
            if note.end - note.start >= 0.002:
                curve = bends_for_note(times,offsets,note.start,note.end)
                notes.append(Note(float(note.start), float(note.end), int(note.pitch), int(note.velocity), i, curve))
    if not notes:
        raise ValueError("This MIDI contains no playable note events.")
    tempo = midi.get_tempo_changes()[1][0]
    if not math.isfinite(tempo) or not 20 <= tempo <= 300:
        tempo = 120
    meter = next(((int(change.numerator), int(change.denominator))
                  for change in midi.time_signature_changes if change.time == 0), None)
    project = Project(
        title, make_nonoverlapping(notes), tracks, source_file=str(path.resolve()),
        tempo=float(tempo), method="MIDI import", review="Note timing preserves source tempo changes in seconds.",
        sustain=sustain, meter=meter,
    )
    project.validate()
    return project


def add_melody(project: Project, path: Path, offset: float = 0, transpose: int = 0) -> Project:
    melody = import_midi(path, path.stem)
    base = len(project.tracks)
    tracks = [*project.tracks, *melody.tracks]
    notes = [
        replace(n, start=round(n.start + offset, 6), end=round(n.end + offset, 6),
                pitch=n.pitch + transpose, track=n.track+base)
        for n in melody.notes
    ]
    sustain = [replace(event, time=round(event.time+offset, 6), track=event.track+base)
               for event in melody.sustain]
    merged = replace(project, tracks=tracks, notes=[*project.notes, *notes],
                     sustain=[*project.sustain, *sustain])
    merged.validate()
    return merged


def demo() -> Project:
    chords = [(45, 57, 60, 64), (41, 53, 57, 60, 64), (48, 55, 59, 62, 64), (43, 55, 57, 62, 65)]
    notes = []
    for i, chord in enumerate(chords * 2):
        start = 2.4 * i
        notes.extend(Note(start, start + 2.23, pitch, 88 - j * 3, int(j == 0)) for j, pitch in enumerate(chord))
        notes.extend(Note(start + .36 + step * .43, start + .71 + step * .43, pitch + 12, 74, 2)
                     for step, pitch in enumerate(chord[-3:]))
    return Project(
        "Harbor Sketch", notes,
        [Track("Electric keys", 4), Track("Bass", 35, "bass"), Track("Mallets", 11, "mallet")],
        [Chord(i * 2.4, name) for i, name in enumerate(["Am", "Fmaj7", "Cmaj9", "G9sus2"] * 2)],
        tempo=100, method="Original demo",
    )
