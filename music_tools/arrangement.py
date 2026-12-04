"""Project edits used by the desktop editor and the command line."""
from dataclasses import asdict, dataclass, field, replace
from .core import MAX_SECONDS, MidiClip, Note, Sustain, project_from_dict, read_project_document
from .expression import offset_at


@dataclass
class EditHistory:
    undo: list[dict] = field(default_factory=list)
    redo: list[dict] = field(default_factory=list)

    def record(self, before, after):
        if before != after:
            self.undo = [*self.undo[-11:], before]
            self.redo.clear()

    def step(self, project, *, forward=False):
        source, target = (self.redo, self.undo) if forward else (self.undo, self.redo)
        if not source:
            raise ValueError("Nothing to redo." if forward else "Nothing to undo.")
        result = project_from_dict(source[-1])
        target.append(asdict(project))
        source.pop()
        return result


def open_document(path):
    payload, history = read_project_document(path, history=True)
    return project_from_dict(payload), EditHistory(history.get("undo", [])[-12:], history.get("redo", [])[-12:])


def grid_size(project, divisions=4):
    return 60 / project.tempo / divisions


def bar_size(project):
    top, bottom = project.meter or (4, 4)
    return grid_size(project, 1) * top * 4 / bottom


def clip_notes(project, clip):
    return [(i, n) for i, n in enumerate(project.notes)
            if n.track == clip.track and clip.start <= n.start < clip.end]


def midi_regions(project):
    """Give older tracks a clip without rewriting their notes or controller data."""
    result = []
    for track in range(len(project.tracks)):
        saved = sorted((c for c in project.midi_clips if c.track == track), key=lambda c: c.start)
        notes = sorted((n for n in project.notes if n.track == track), key=lambda n: n.start)
        if not saved and notes:
            pedal = [e.time for e in project.sustain if e.track == track]
            start = min(notes[0].start, min(pedal, default=MAX_SECONDS))
            end = max(max(n.end for n in notes), max(pedal, default=0))
            result.append(MidiClip(track, start, end, project.tracks[track].name))
            continue
        left, index = 0, 0
        for clip in [*saved, None]:
            right = clip.start if clip else MAX_SECONDS
            uncovered = []
            while index < len(notes) and notes[index].start < right:
                if notes[index].start >= left:
                    uncovered.append(notes[index])
                index += 1
            if uncovered:
                start, end = uncovered[0].start, min(right, max(n.end for n in uncovered))
                if end - start >= .002 - 1e-9:
                    result.append(MidiClip(track, start, end, project.tracks[track].name))
            if clip:
                result.append(clip)
                left = clip.end
    return result


def item_at(items, index, label):
    if type(index) is not int or not 1 <= index <= len(items):
        raise ValueError(f"Choose an existing {label} number.")
    return items[index - 1]


def note_slice(note, start, end):
    start, end = max(start, note.start), min(end, note.end)
    if end - start < .002:
        return None
    bends = note.bends
    if bends and (start, end) != (note.start, note.end):
        first, last = start - note.start, end - note.start
        bends = ((0, offset_at(bends, first)),
                 *((t - first, value) for t, value in bends if first < t < last),
                 (last - first, offset_at(bends, last)))
        if len(bends) > 400:
            bends = (*bends[:399], bends[-1])
    return replace(note, start=start, end=end, bends=bends)


def audio_slice(clip, start, end):
    return replace(clip, start=start, duration=end - start,
                   trim_start=clip.trim_start + (start - clip.start))


def _ranges(clip, action, time, end):
    if action == "split" and clip.start + .002 <= time <= clip.end - .002:
        return [(clip.start, time), (time, clip.end)]
    if action == "trim" and clip.start <= time <= end - .002 and end <= clip.end:
        return [(time, end)]
    raise ValueError("Choose a range within the selected clip.")


def _edit_midi(project, region, action, time, end, name):
    current = midi_regions(project)
    clip = item_at(current, region, "MIDI clip") if action != "create" else None
    if clip is None:
        return replace(project, midi_clips=[*current, MidiClip(region - 1, time, end, name)])
    new_clips = [c for c in current if c != clip]
    notes, sustain = list(project.notes), list(project.sustain)
    if action == "rename":
        new_clips.append(replace(clip, name=name))
    else:
        selected = dict(clip_notes(project, clip))
        has_next = any(other.track == clip.track and other.start == clip.end for other in current)
        events = [e for e in sustain if e.track == clip.track and (
            clip.start <= e.time < clip.end or not has_next and e.time == clip.end)]
        if action != "duplicate":
            notes = [n for i, n in enumerate(notes) if i not in selected]
            removed = set(events)
            sustain = [e for e in sustain if e not in removed]
        else:
            new_clips.append(clip)
        if action in {"move", "duplicate"}:
            shift = time - clip.start
            new_clips.append(replace(clip, start=time, end=time + (clip.end - clip.start)))
            notes.extend(replace(n, start=n.start + shift, end=n.end + shift) for n in selected.values())
            sustain.extend(replace(e, time=e.time + shift) for e in events)
        elif action in {"trim", "split"}:
            ranges = _ranges(clip, action, time, end)
            for start, stop in ranges:
                new_clips.append(replace(clip, start=start, end=stop))
                notes.extend(part for n in selected.values() if (part := note_slice(n, start, stop)))
                sustain.extend(e for e in events if start <= e.time < stop or stop == clip.end == e.time)
        elif action != "delete":
            raise ValueError(f"Unknown clip edit: {action}")

        # Keep authored controller events at the performance boundary. A trimmed
        # fragment also needs the state that was active at its new start.
        if action in {"move", "duplicate", "trim", "delete"}:
            track_events = sorted((e for e in project.sustain if e.track == clip.track), key=lambda e: e.time)
            if action != "delete" and track_events:
                part_start = time if action == "trim" else clip.start
                part_end = end if action == "trim" else clip.end
                dest = time
                prior = next((e.value for e in reversed(track_events) if e.time < part_start), 0)
                last = next((e.value for e in reversed(track_events) if e.time < part_end), 0)
                if prior >= 64 and not any(e.track == clip.track and e.time == dest for e in sustain):
                    sustain.append(Sustain(dest, prior, clip.track))
                stop = dest + (part_end - part_start)
                if last >= 64 and not any(e.track == clip.track and abs(e.time - stop) < 1e-8 for e in sustain):
                    sustain.append(Sustain(stop, 0, clip.track))
            if action in {"move", "trim", "delete"} and events:
                last = max(events, key=lambda e: e.time).value
                if last >= 64 and not any(e.track == clip.track and abs(e.time - clip.end) < 1e-8 for e in sustain):
                    sustain.append(Sustain(clip.end, 0, clip.track))
    return replace(project, midi_clips=new_clips, notes=notes, sustain=sustain)


def _replace_audio(project, track, layer):
    layers = list(project.audio_tracks)
    layers[track - 1] = layer
    return replace(project, audio_tracks=layers)


def _edit_audio(project, track, index, action, time, end):
    layer = item_at(project.audio_tracks, track, "audio track")
    clips = list(layer.active_clips)
    clip = item_at(clips, index, "audio clip")
    if action != "duplicate":
        del clips[index - 1]
    if action in {"move", "duplicate"}:
        clips.append(replace(clip, start=time))
    elif action in {"split", "trim"}:
        clips.extend(audio_slice(clip, start, stop) for start, stop in _ranges(clip, action, time, end))
    elif action != "delete":
        raise ValueError(f"Unknown audio clip edit: {action}")
    return _replace_audio(project, track, replace(layer, clips=tuple(sorted(clips, key=lambda c: c.start))))


def _comp(project, track, take, start, end):
    layer = item_at(project.audio_tracks, track, "audio track")
    source = item_at(layer.takes, take, "take")
    if not source.start <= start <= end - .002 or end > source.end:
        raise ValueError("Choose a phrase within the take.")
    clips = [audio_slice(source, start, end)]
    for clip in layer.active_clips:
        if clip.end <= start or clip.start >= end:
            clips.append(clip)
            continue
        if start - clip.start >= .002:
            clips.append(audio_slice(clip, clip.start, start))
        if clip.end - end >= .002:
            clips.append(audio_slice(clip, end, clip.end))
    return _replace_audio(project, track, replace(layer, clips=tuple(sorted(clips, key=lambda c: c.start))))


def _edit_notes(project, changes):
    updated = {}
    added = []
    for change in changes:
        values = dict(change)
        index = values.pop("note", None)
        delete = values.pop("delete", False)
        if index is None:
            added.append(Note(**values))
            continue
        note = item_at(project.notes, index, "note")
        if not delete and "end" in values and "bends" not in values:
            duration = values["end"] - values.get("start", note.start)
            if .002 <= duration < note.end - note.start and note.bends:
                part = note_slice(note, note.start, note.start + duration)
                values["bends"] = part.bends if part else ()
        updated[index] = None if delete else replace(note, **values)
    notes = [n for i, old in enumerate(project.notes, 1) if (n := updated.get(i, old)) is not None]
    return replace(project, notes=[*notes, *added])


def _automation(project, kind, track, parameter, points):
    if kind not in {"audio", "midi"}:
        raise ValueError("Choose audio or midi automation.")
    field = "audio_tracks" if kind == "audio" else "tracks"
    layers = list(getattr(project, field))
    layer = item_at(layers, track, f"{kind} track")
    curves = {**layer.mix.automation, parameter: points}
    layers[track - 1] = replace(layer, mix=replace(layer.mix, automation=curves))
    return replace(project, **{field: layers})


def edit(project, op, **values):
    """Apply one atomic edit. Clip, track, take, and note numbers are one-based."""
    operations = {"midi_clip": _edit_midi, "audio_clip": _edit_audio, "notes": _edit_notes,
                  "comp": _comp, "automation": _automation}
    if op not in operations:
        raise ValueError(f"Unknown edit: {op}")
    if op in {"midi_clip", "audio_clip"}:
        values = {"time": 0, "end": 0, **values}
        if op == "midi_clip":
            values = {"name": "", **values}
    result = operations[op](project, **values)
    result.validate()
    return result
