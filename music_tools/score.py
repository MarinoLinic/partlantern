"""Engrave the same written parts and bars used in the native score video."""
from __future__ import annotations

from collections import defaultdict
from dataclasses import replace
import json
from html import escape
import math
from pathlib import Path
import subprocess
import tempfile
from xml.etree import ElementTree as ET

from .core import PITCH_CLASSES, ROOT, Project, save_project
from .runtime import native_executable

DIVISIONS = 4
RHYTHMS = ((16, "whole", False), (12, "half", True), (8, "half", False),
           (6, "quarter", True), (4, "quarter", False), (3, "eighth", True),
           (2, "eighth", False), (1, "16th", False))
CLEFS = {"treble": ("G", 2), "alto": ("C", 3), "bass": ("F", 4), "percussion": ("percussion", 0)}
FLATS = ("C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B")


def child(element, tag, text=None, **attributes):
    result = ET.SubElement(element, tag, **attributes)
    if text is not None:
        result.text = str(text)
    return result


def _meter(project, beats):
    if beats is not None:
        if not 2 <= beats <= 7:
            raise ValueError("Choose a quarter-note meter from 2/4 to 7/4.")
        return beats, 4
    numerator, denominator = project.meter or (4, 4)
    if denominator not in (1, 2, 4, 8, 16):
        raise ValueError("Sheet music supports a denominator of 16 or less.")
    return numerator, denominator


def _requires_native_model(project):
    if any((project.score_barlines, project.score_meters, project.score_beat_map,
            project.score_staff_overrides, project.score_grid_offset,
            project.score_duration_overrides, project.score_octave_shifts)):
        return True
    part_names = {track.name.strip().lower() for track in project.tracks if not track.percussion}
    for track in project.tracks:
        base, _, marking = track.name.strip().lower().rpartition(" ")
        if marking in {"pizzicato", "pizz."} and base in part_names:
            return True
    return False


def _model(project, beats):
    meter = _meter(project, beats)
    if beats is not None:
        project = replace(project, meter=meter, score_barlines=[], score_meters=[], score_beat_map=[])
    if native := native_executable(ROOT):
        with tempfile.TemporaryDirectory() as folder:
            source, layout = (Path(folder) / name for name in ("project.json", "notation.json"))
            save_project(source, project, create=True)
            try:
                process = subprocess.run([str(native), "--notation-model", str(source), str(layout)],
                                         capture_output=True, check=False)
                if process.returncode == 0 and layout.is_file():
                    data = json.loads(layout.read_text(encoding="utf-8"))
                    if (
                        isinstance(data, dict) and type(data.get("fifths")) is int
                        and all(isinstance(data.get(key), list) and data[key]
                                for key in ("parts", "bars", "notes"))
                    ):
                        return data
            except (OSError, ValueError):
                pass
    if _requires_native_model(project):
        raise ValueError(
            "This score requires Partlantern's native notation model to preserve its score details. "
            "Build an up-to-date Partlantern with cargo build --release --locked, "
            "then set PARTLANTERN_NATIVE to the built music-tools executable."
        )
    return _standalone_model(project, meter)


def _standalone_model(project, meter):
    """Keep the Python-only CLI usable when the optional native editor is absent."""
    bars = []
    notes = []
    parts = []
    units = meter[0] * DIVISIONS * 4 // meter[1]
    scale = project.tempo / 60 * DIVISIONS
    end_tick = max(1, math.ceil(max(n.end for n in project.notes) * scale / units)) * units
    for tick in range(0, end_tick, units):
        bars.append({"start": tick / scale, "end": (tick + units) / scale,
                     "tick": tick, "units": units, "meter": meter})
    for index, track in enumerate(project.tracks):
        lane = [n for n in project.notes if n.track == index]
        if not lane:
            continue
        name = track.name
        lower = name.lower()
        clef = "percussion" if track.percussion else "alto" if "viola" in lower else (
            "bass" if sorted(n.pitch for n in lane)[len(lane) // 2] < 54 else "treble")
        clefs = ["treble", "bass"] if not track.percussion and "piano" in lower else [clef]
        parts.append(dict(name=name, short_name=name, tracks=[index], clefs=clefs, written_octave=0,
                          strings=False, program=track.program))
        for note in lane:
            start = min(end_tick - 1, round(note.start * scale))
            end = min(end_tick, max(start + 1, round(note.end * scale)))
            notes.append(dict(part=len(parts) - 1, staff=int(len(clefs) == 2 and note.pitch < 60),
                              pitch=note.pitch, tick=start, end_tick=end, plucked=False,
                              start=note.start, end=note.end))
    return dict(parts=parts, bars=bars, notes=notes, fifths=project.score_fifths or 0)


def _rhythms(cursor, count, pitched=False, pulse=4):
    while count:
        def fits(value):
            if value > count:
                return False
            if pitched and value == count:
                return True
            if value in (12, 6):
                return pulse == value and cursor % pulse == 0
            if cursor % 4:
                return value <= 4 - cursor % 4
            if value in (16, 8):
                return cursor % value == 0
            return True

        duration, kind, dotted = next(r for r in RHYTHMS if fits(r[0]))
        yield cursor, duration, kind, dotted
        cursor += duration
        count -= duration


def _direction(measure, words, *, offset=0, placement="above", staff=None):
    direction = child(measure, "direction", placement=placement)
    child(child(direction, "direction-type"), "words", words)
    if offset:
        child(direction, "offset", offset)
    if staff is not None:
        child(direction, "staff", staff)
    return direction


def _note(measure, part, fifths, duration, kind, dotted, pitch=None, voice=1,
          staff=1, chord=False, stop=False, tie=False, full_rest=False, beams=(), staccato=False):
    item = child(measure, "note")
    if chord:
        child(item, "chord")
    if pitch is None:
        child(item, "rest", **({"measure": "yes"} if full_rest else {}))
    elif part["clefs"][0] == "percussion":
        display = child(item, "unpitched")
        child(display, "display-step", PITCH_CLASSES[pitch % 12][0])
        child(display, "display-octave", max(3, min(5, pitch // 12 - 1)))
    else:
        name = (FLATS if fifths < 0 else PITCH_CLASSES)[pitch % 12]
        display = child(item, "pitch")
        child(display, "step", name[0])
        if len(name) == 2:
            child(display, "alter", -1 if name.endswith("b") else 1)
        child(display, "octave", pitch // 12 - 1)
    child(item, "duration", duration)
    ties = (["stop"] if stop else []) + (["start"] if tie else [])
    for style in ties:
        child(item, "tie", type=style)
    child(item, "voice", voice)
    if not full_rest:
        child(item, "type", kind)
        if dotted:
            child(item, "dot")
    if len(part["clefs"]) > 1:
        child(item, "staff", staff)
    if not chord:
        for number, state in enumerate(beams, 1):
            if state:
                child(item, "beam", state, number=str(number))
    if ties or staccato:
        notation = child(item, "notations")
        for style in ties:
            child(notation, "tied", type=style)
        if staccato:
            child(child(notation, "articulations"), "staccato")


def _voices(written):
    groups = defaultdict(list)
    for note in written:
        groups[note["tick"], note["end_tick"], note.get("staccato", False)].append(note["pitch"])
    voices = []
    ends = []
    for (start, end, staccato), pitches in sorted(groups.items(), key=lambda item: (item[0][0], -item[0][1])):
        index = next((i for i, stop in enumerate(ends) if stop <= start), len(ends))
        if index == len(voices):
            voices.append([])
            ends.append(0)
        voices[index].append((start, end, sorted(set(pitches)), staccato))
        ends[index] = end
    return voices or [[]]


def _beams(items, pulse):
    def short(i, count):
        return (0 <= i < len(items) and items[i][4]
                and items[i][2] in (("16th", "eighth") if count == 1 else ("16th",)))

    result = []
    for i, item in enumerate(items):
        states = []
        for level in (1, 2):
            if not short(i, level):
                states.append("")
                continue
            left = short(i - 1, level) and items[i - 1][0] // pulse == item[0] // pulse
            right = short(i + 1, level) and item[0] // pulse == items[i + 1][0] // pulse
            states.append("continue" if left and right else "end" if left else "begin" if right else "")
        result.append(states)
    return result


def _write_voice(measure, part, fifths, bar, notes, staff, voice, secondary=False):
    first, last = bar["tick"], bar["tick"] + bar["units"]
    if not notes:
        _note(measure, part, fifths, bar["units"], None, False, voice=voice, staff=staff,
              full_rest=True)
        return
    cursor = 0
    items = []
    numerator, denominator = bar["meter"]
    compound = numerator > 3 and numerator % 3 == 0
    pulse = 3 * DIVISIONS * 4 // denominator if compound else DIVISIONS
    for start, end, pitches, staccato in notes:
        begin, stop = max(start, first) - first, min(end, last) - first
        if begin > cursor:
            gap = begin - cursor
            if secondary:
                items.append((cursor, gap, None, False, [], False, False, False))
            else:
                items.extend((a, length, kind, dot, [], False, False, False)
                             for a, length, kind, dot in _rhythms(cursor, gap, pulse=pulse))
        for a, length, kind, dot in _rhythms(begin, stop - begin, True, pulse):
            items.append((a, length, kind, dot, pitches, a + first > start, a + length + first < end, staccato and a + first == start))
        cursor = stop
    if cursor < bar["units"]:
        gap = bar["units"] - cursor
        if secondary:
            items.append((cursor, gap, None, False, [], False, False, False))
        else:
            items.extend((a, length, kind, dot, [], False, False, False)
                         for a, length, kind, dot in _rhythms(cursor, gap, pulse=pulse))
    for item, beams in zip(items, _beams(items, pulse)):
        _, length, kind, dotted, pitches, stop, tie, staccato = item
        if kind is None:
            forward = child(measure, "forward")
            child(forward, "duration", length)
            child(forward, "voice", voice)
            if len(part["clefs"]) > 1:
                child(forward, "staff", staff)
        elif not pitches:
            _note(measure, part, fifths, length, kind, dotted, voice=voice, staff=staff)
        else:
            for number, pitch in enumerate(pitches):
                _note(measure, part, fifths, length, kind, dotted, pitch, voice, staff,
                      bool(number), stop, tie, beams=beams, staccato=staccato and number == 0)


def _offset(bar, time):
    return min(bar["units"] - 1, max(0, round((time - bar["start"]) * bar["units"] /
                                             (bar["end"] - bar["start"]))))


def musicxml(project: Project, beats=None, layout=None) -> bytes:
    project.validate()
    if not project.notes:
        raise ValueError("Add notes before exporting sheet music.")
    layout = layout or _model(project, beats)
    parts, bars, fifths = (layout[key] for key in ("parts", "bars", "fifths"))
    score = ET.Element("score-partwise", version="4.0")
    child(child(score, "work"), "work-title", project.title)
    child(score, "movement-title", project.title)
    if project.score_credit:
        child(child(score, "identification"), "creator", project.score_credit, type="composer")
    part_list = child(score, "part-list")
    for i, part in enumerate(parts):
        if part["strings"] and (i == 0 or not parts[i - 1]["strings"]):
            end = next((j for j in range(i + 1, len(parts)) if not parts[j]["strings"]), len(parts))
            if end - i > 1:
                group = child(part_list, "part-group", number="1", type="start")
                child(group, "group-symbol", "bracket")
                child(group, "group-barline", "yes")
        tag = f"P{i+1}"
        meta = child(part_list, "score-part", id=tag)
        child(meta, "part-name", part["name"])
        child(meta, "part-abbreviation", "Pno." if len(part["clefs"]) == 2 else part["short_name"])
        instrument = child(meta, "score-instrument", id=f"{tag}-I1")
        child(instrument, "instrument-name", part["name"])
        midi = child(meta, "midi-instrument", id=f"{tag}-I1")
        child(midi, "midi-channel", project.channels()[part["tracks"][0]] + 1)
        child(midi, "midi-program", part["program"] + 1)
        if part["strings"] and (i == len(parts)-1 or not parts[i+1]["strings"]):
            start = next((j for j in range(i - 1, -1, -1) if not parts[j]["strings"]), -1)
            if i - start > 1:
                child(part_list, "part-group", number="1", type="stop")

    part_notes = defaultdict(list)
    for note in layout["notes"]:
        part_notes[note["part"]].append(note)
    for index, part in enumerate(parts):
        xml_part = child(score, "part", id=f"P{index+1}")
        written = part_notes[index]
        staves = part["clefs"]
        voices = [_voices([n for n in written if n["staff"] == i]) for i in range(len(staves))]
        octave = part.get("octave_shift", 0)
        octave_start = min((n["tick"] for n in written), default=0)
        octave_stop = max((n["end_tick"] for n in written), default=0)
        articulations = []
        last_articulation = False
        for note in sorted(written, key=lambda note: (note["tick"], note["plucked"])):
            if part["strings"] and note["plucked"] != last_articulation:
                last_articulation = note["plucked"]
                entry = (note["tick"], "pizz." if last_articulation else "arco")
                if not articulations or articulations[-1][0] != note["tick"]:
                    articulations.append(entry)
        sustain = [event for event in project.sustain if event.track == part["tracks"][0]]
        for bar_index, bar in enumerate(bars):
            first, last = bar["tick"], bar["tick"] + bar["units"]
            measure = child(xml_part, "measure", number=str(bar_index+1))
            initial = bar_index == 0
            if initial or bar["meter"] != bars[bar_index - 1]["meter"]:
                attrs = child(measure, "attributes")
                if initial:
                    child(attrs, "divisions", DIVISIONS)
                    if staves[0] != "percussion":
                        child(child(attrs, "key"), "fifths", fifths)
                time = child(attrs, "time")
                child(time, "beats", bar["meter"][0])
                child(time, "beat-type", bar["meter"][1])
                if initial:
                    if len(staves) > 1:
                        child(attrs, "staves", len(staves))
                    for number, name in enumerate(staves, 1):
                        clef = child(attrs, "clef", **({"number": str(number)} if len(staves) > 1 else {}))
                        sign, line = CLEFS[name]
                        child(clef, "sign", sign)
                        if line:
                            child(clef, "line", line)
                    if part["written_octave"]:
                        child(child(attrs, "transpose"), "octave-change", -(part["written_octave"] // 12))
            if index == 0 and initial:
                direction = _direction(measure, f"Quarter note = {project.tempo:g}")
                child(direction, "sound", tempo=str(project.tempo))
            if index == 0:
                for chord in project.chords:
                    if bar["start"] <= chord.time < bar["end"]:
                        _direction(measure, chord.label, offset=_offset(bar, chord.time))
            for tick, label in articulations:
                if first <= tick < last:
                    _direction(measure, label, offset=tick-first)
            if octave and first <= octave_start < last:
                direction = child(measure, "direction", placement="above" if octave > 0 else "below")
                child(child(direction, "direction-type"), "octave-shift", type="down" if octave > 0 else "up", size="8")
                if octave_start > first:
                    child(direction, "offset", octave_start - first)
            if octave and first < octave_stop <= last:
                direction = child(measure, "direction", placement="above" if octave > 0 else "below")
                child(child(direction, "direction-type"), "octave-shift", type="stop", size="8")
                child(direction, "offset", octave_stop - first)
            if len(staves) == 2:
                for event in sustain:
                    if bar["start"] <= event.time < bar["end"]:
                        direction = child(measure, "direction", placement="below")
                        child(child(direction, "direction-type"), "pedal",
                              type="start" if event.value >= 64 else "stop", line="yes")
                        child(direction, "offset", _offset(bar, event.time))
                        child(direction, "staff", 2)
            used = False
            voice_number = 0
            for i, staff_voices in enumerate(voices, 1):
                for j, notes in enumerate(staff_voices):
                    voice_number += 1
                    active = [n for n in notes if n[0] < last and n[1] > first]
                    if j and not active:
                        continue
                    if used:
                        child(child(measure, "backup"), "duration", bar["units"])
                    used = True
                    _write_voice(measure, part, fifths, bar, active, i, voice_number, bool(j))
            if bar_index + 1 == len(bars):
                child(child(measure, "barline", location="right"), "bar-style", "light-heavy")
    ET.indent(score, space="  ")
    return ET.tostring(score, encoding="utf-8", xml_declaration=True)


def export_score(project: Project, target: Path, *, beats=None, layout=None):
    if not project.notes:
        raise ValueError("Add notes before exporting sheet music.")
    if target.exists():
        raise FileExistsError(f"Output already exists: {target}")
    target.parent.mkdir(parents=True, exist_ok=True)
    suffix = target.suffix.lower()
    if suffix not in {".xml", ".musicxml", ".pdf"}:
        raise ValueError("Choose a .musicxml or .pdf filename.")
    layout = layout or _model(project, beats)
    data = musicxml(project, beats, layout)
    if suffix == ".pdf":
        import cairosvg
        import pymupdf
        import verovio

        engraver = verovio.toolkit()
        staves = sum(len(part["clefs"]) for part in layout["parts"])
        ensemble = staves >= 6
        staff_spacing = 25 if 6 <= staves <= 8 else 17 if ensemble else 12
        engraver.setOptions({
            "pageWidth": 2100, "pageHeight": 2970, "scale": 44 if ensemble else 39, "pageMarginTop": 232,
            "pageMarginLeft": 116, "pageMarginRight": 116, "pageMarginBottom": 130,
            "header": "none", "footer": "none", "inputFrom": "xml", "svgViewBox": True,
            "condense": "none", "systemDivider": "none", "spacingStaff": staff_spacing,
            "spacingSystem": 12,
        })
        if not engraver.loadData(data.decode("utf-8")) or not engraver.getPageCount():
            raise ValueError("Verovio could not engrave the generated MusicXML.")
        with pymupdf.open() as document:
            for number in range(1, engraver.getPageCount() + 1):
                svg = engraver.renderToSVG(number).encode("utf-8")
                rendered = cairosvg.svg2pdf(bytestring=svg, output_width=793.7, output_height=1122.5)
                with pymupdf.open("pdf", rendered) as page:
                    document.insert_pdf(page)
            document.set_metadata({"title": project.title, "author": project.score_credit,
                                   "creator": "Partlantern"})
            for number, page in enumerate(document, 1):
                if number == 1:
                    title = escape(project.title)
                    credit = escape(project.score_credit)
                    page.insert_htmlbox(
                        pymupdf.Rect(36, 16, page.rect.width - 36, 64),
                        f'<div class="title">{title}</div><div class="credit">{credit}</div>',
                        css=("body {font-family: serif; text-align: center; margin: 0; color: #161617}"
                             ".title {font-size: 21pt; font-weight: bold; line-height: 1.1}"
                             ".credit {font-size: 10pt; font-style: italic; margin-top: 5pt}"),
                    )
                page.insert_text((page.rect.width - 37, page.rect.height - 25), str(number),
                                 fontsize=8, fontname="hebo", color=(0.38, 0.38, 0.40))
            data = document.tobytes(garbage=4, deflate=True)
    with target.open("xb") as out:
        out.write(data)
    numerator, denominator = _meter(project, beats)
    return {"file": str(target.resolve()), "meter": f"{numerator}/{denominator}", "grid": "sixteenth notes"}
