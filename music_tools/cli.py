"""Machine-readable command-line access to the desktop application's engine."""
from __future__ import annotations

import argparse
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
from dataclasses import asdict, replace
from pathlib import Path

from .arrangement import audio_slice, edit, item_at, midi_regions, open_document
from .audit import sub_octaves
from .audio import SAMPLE_RATE, decode, ffmpeg, render, render_mp3, scan_plugins, transcribe
from .effects import VST, mix_patch, plugin_info
from .score import export_score
from .video import COLORS, STYLES, THEMES, VIEWS, export_video
from .core import (
    ROOT, add_melody, demo, import_midi, load_project, pitch_name, project_path,
    save_document, save_project, write_midi,
)
from .takes import devices, import_take, vocal_melody
from .runtime import native_executable, project_workspace, workspace_override


def overview(path, project):
    return {
        "project": str(path.resolve()), "title": project.title, "notes": len(project.notes),
        "folder": project.folder,
        "tracks": [track.name for track in project.tracks], "duration": round(project.duration, 5),
        "method": project.method, "source": project.source_file, "url": project.source_url,
        "sustain_events": len(project.sustain), "meter": project.meter,
        "audio_layers": [asdict(layer) for layer in project.audio_tracks],
        "track_mix": [asdict(track.mix) for track in project.tracks],
        "instruments": [asdict(track.instrument) if track.instrument else None for track in project.tracks],
        "master_mix": asdict(project.master),
        "chords": [{"time": chord.time, "label": chord.label} for chord in project.chords],
    }


def require_project(argument, root):
    return argument if argument.is_file() or argument.suffix == ".json" else project_path(str(argument), root)


def native_plugin_request(command, payload):
    executable = native_executable(ROOT)
    if executable is None:
        raise ValueError("Build Partlantern from source to enable the native VST3 host.")
    with tempfile.TemporaryDirectory(prefix="partlantern-plugin-") as directory:
        source, target = Path(directory) / "request.json", Path(directory) / "result.json"
        source.write_text(json.dumps(payload), encoding="utf-8")
        run = subprocess.run(
            [str(executable), command, str(source), str(target)],
            capture_output=True, text=True, errors="replace",
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0), timeout=90,
        )
        if run.returncode:
            raise ValueError(run.stderr.strip() or "Partlantern could not complete the VST3 request.")
        return json.loads(target.read_text(encoding="utf-8"))


def main(argv=None):
    parser = argparse.ArgumentParser(prog="mt", description="Local music projects, audio-to-MIDI, and instrument rendering.")
    parser.add_argument("--projects-dir", type=Path, default=(workspace_override() or ROOT) / ".local/projects")
    commands = parser.add_subparsers(dest="command", required=True)
    for name, description in {
        "doctor": "Check the local runtime and discover installed VST3s",
        "list": "List saved projects",
        "organize": "Move a project to a library folder without moving its files",
        "plugins": "List installed VST3 paths without opening them",
        "plugin-info": "Read a VST3 plugin’s type and normalized parameters",
        "plugin-sound": "Set a VST3 program or preset on a track and save a project copy",
        "spectrum": "Analyze a 16-bit project WAV at a selected position",
        "demo": "Save an original multitrack sketch",
        "transcribe": "Estimate notes from a local audio or video file",
        "import-midi": "Open an existing MIDI as an editable note project",
        "inspect": "Read project metadata or notes",
        "audit": "Compare bass octaves with the source recording",
        "export-midi": "Write Standard MIDI type 1",
        "render": "Render a project to stereo WAV or MP3",
        "source-audio": "Decode a project's source to stereo WAV",
        "video": "Render the piano stage with falling or sideways notes",
        "score": "Export a project or MIDI file as MusicXML or PDF",
        "add-melody": "Add a vocal take from a MIDI file as separate tracks",
        "audio-devices": "List audio hardware without opening the microphone",
        "add-audio": "Add a local audio recording as a separate layer",
        "vocal-midi": "Convert the selected audio layer to a separate MIDI melody",
        "duet-isolate": "Align matching playback and estimate a lead and harmony stem",
        "duet-transcribe": "Draft a two-track project from time-aligned vocal stems",
        "tune-vocal": "Apply manual pitch shifts to selected ranges of a vocal WAV",
        "mix": "Apply a JSON mix patch and save a project copy",
        "edit": "Apply a JSON arrangement edit or batch and save a project copy",
        "undo": "Undo the last saved edit and write a project copy",
        "redo": "Redo the last undone edit and write a project copy",
    }.items():
        sub = commands.add_parser(name, help=description)
        sub.add_argument("--print-json", action="store_true")
        if name in {"transcribe", "import-midi"}:
            sub.add_argument("input", type=Path)
            sub.add_argument("--title")
        if name == "transcribe":
            sub.add_argument("--url", default="", help="Source URL for provenance")
            sub.add_argument("--engine", choices=("basic-pitch", "neuralnote"), default="basic-pitch",
                             help="Headless transcription engine (default: basic-pitch)")
            sub.add_argument("--onset", type=float, help="Override the engine's onset threshold")
            sub.add_argument("--frame", type=float, help="Override the engine's frame threshold")
            sub.add_argument("--minimum-ms", type=float, help="Override the minimum note length")
            sub.add_argument("--midi", type=Path, help="Write MIDI directly without saving a project")
        if name == "organize":
            target = sub.add_mutually_exclusive_group(required=True)
            target.add_argument("--folder", help="Library folder name")
            target.add_argument("--unfiled", action="store_true", help="Remove the project from its folder")
        if name in {"inspect", "audit", "export-midi", "render", "source-audio", "video", "score", "add-melody",
                    "add-audio", "vocal-midi", "mix", "edit", "undo", "redo", "organize", "plugin-sound"}:
            sub.add_argument("project", type=Path)
        if name in {"export-midi", "render", "source-audio", "video", "score", "add-melody",
                    "add-audio", "vocal-midi", "mix", "edit", "undo", "redo", "plugin-sound"}:
            sub.add_argument("-o", "--output", required=True, type=Path)
        if name == "plugin-sound":
            sub.add_argument("track", type=int, help="MIDI track number, starting at 1")
            sub.add_argument("--unit", type=int, default=0, help="VST3 program unit ID")
            sound = sub.add_mutually_exclusive_group(required=True)
            sound.add_argument("--program", type=int, help="Program index from plugin-info --native, starting at 0")
            sound.add_argument("--preset", type=Path, help="An existing .vstpreset file")
        if name == "inspect":
            sub.add_argument("--notes", action="store_true")
        if name == "score":
            sub.add_argument("--beats", type=int, help="Override the project meter with this many quarter notes per bar.")
            sub.add_argument("--layout", type=Path, help=argparse.SUPPRESS)
        if name == "add-melody":
            sub.add_argument("melody", type=Path)
            sub.add_argument("--offset", type=float, default=0)
            sub.add_argument("--transpose", type=int, default=0)
        if name == "add-audio":
            sub.add_argument("recording", type=Path)
            sub.add_argument("--offset", type=float, default=0)
            sub.add_argument("--name")
        if name == "vocal-midi":
            sub.add_argument("layer", type=int, help="Audio layer number, starting at 1")
            choice = sub.add_mutually_exclusive_group()
            choice.add_argument("--clip", type=int, help="Clip number on the layer")
            choice.add_argument("--take", type=int, help="Alternate take number on the layer")
            sub.add_argument("--range", help="Phrase START:END in timeline seconds")
        if name == "mix":
            sub.add_argument("settings", type=Path, help="JSON with midi, audio, and master mix settings")
        if name == "tune-vocal":
            sub.add_argument("input", type=Path)
            sub.add_argument("--edits", required=True, type=Path)
            sub.add_argument("-o", "--output", required=True, type=Path)
        if name == "duet-isolate":
            sub.add_argument("recording", type=Path)
            sub.add_argument("reference", type=Path)
            sub.add_argument("--vocal-model", type=Path)
            sub.add_argument("-o", "--output", required=True, type=Path)
        if name == "duet-transcribe":
            sub.add_argument("lead", type=Path)
            sub.add_argument("harmony", type=Path)
            sub.add_argument("--pitch-model", required=True, type=Path)
            sub.add_argument("--pitch-engine", choices=("crepe", "rmvpe"), default="crepe")
            sub.add_argument("--title", required=True)
            sub.add_argument("--url", default="")
            sub.add_argument("-o", "--output", required=True, type=Path)
        if name == "edit":
            sub.add_argument("patch", type=Path, help="JSON operation or ordered array of operations")
        if name == "video":
            sub.add_argument("--theme", choices=THEMES, default="pitch-roll", help=argparse.SUPPRESS)
            sub.add_argument("--view", choices=VIEWS, default="falling")
            sub.add_argument("--colors", choices=COLORS, default="gradient", help="Color style for the notes")
            sub.add_argument("--style", choices=STYLES, default="stage", help="Visual style for either orientation")
            sub.add_argument("--width", type=int, choices=[360, 540, 720, 1080], default=1080,
                             help="Short side in pixels")
            sub.add_argument("--fps", type=int, choices=[15, 24, 30], default=30)
            sub.add_argument("--wav", type=Path, help="Use a previously rendered project WAV")
        if name == "render":
            sub.add_argument("--vst3", type=Path)
            sub.add_argument("--preset", type=Path)
            sub.add_argument("--sample-rate", type=int, default=SAMPLE_RATE)
        if name == "plugin-info":
            sub.add_argument("plugin", type=Path)
            sub.add_argument("--plugin-name", default="")
            sub.add_argument("--preset", type=Path)
            sub.add_argument("--native", action="store_true", help="Return Studio's numeric VST3 parameter IDs")
        if name == "spectrum":
            sub.add_argument("input", type=Path)
            sub.add_argument("--at", type=float, default=0)

    args = parser.parse_args(argv)
    try:
        code, result = execute(args)
    except (OSError, RuntimeError, ValueError, TypeError, KeyError, EOFError, ImportError, subprocess.SubprocessError) as error:
        code, result = 1, {"error": str(error)}
    if args.print_json:
        print(json.dumps(result, ensure_ascii=False, allow_nan=False))
    elif code:
        print(result["error"], file=sys.stderr)
    else:
        print(json.dumps(result, indent=2, ensure_ascii=False, allow_nan=False))
    return code


def execute(args):
    command, root = args.command, args.projects_dir
    if command == "tune-vocal":
        from .vocal_tuning import tune_vocal

        return 0, tune_vocal(args.input, args.edits, args.output)
    if command == "duet-isolate":
        from .duet_workflow import isolate_duet

        return 0, isolate_duet(args.recording, args.reference, args.output, args.vocal_model,
                               lambda message: print(message, file=sys.stderr, flush=True))
    if command == "duet-transcribe":
        from .duet_workflow import transcribe_duet

        project = transcribe_duet(args.lead, args.harmony, args.pitch_model, args.title,
                                  args.output, engine=args.pitch_engine, source_url=args.url)
        return 0, overview(args.output, project)
    if command == "doctor":
        libraries = {name: importlib.util.find_spec(name) is not None
                     for name in ("tkinter", "mido", "numpy", "pretty_midi", "onnxruntime", "basic_pitch", "pedalboard")}
        return int(not all(libraries.values())), {
            "error": "" if all(libraries.values()) else "Run Setup.cmd to install the missing modules.",
            "python": sys.version.split()[0], "ffmpeg": ffmpeg(), "libraries": libraries,
            "projects_dir": str(root),
            "vst3": [str(path) for path in scan_plugins()],
        }
    if command == "plugins":
        return 0, {"vst3": [str(path) for path in scan_plugins()]}
    if command == "plugin-info":
        spec = VST(str(args.plugin.resolve()), plugin_name=args.plugin_name,
                   preset=str(args.preset.resolve()) if args.preset else "")
        if not args.native:
            return 0, plugin_info(spec)
        return 0, native_plugin_request("--vst-parameters", asdict(spec))
    if command == "spectrum":
        from .spectrum import inspect_wav

        return 0, inspect_wav(args.input, args.at)
    if command == "audio-devices":
        return 0, {"devices": [asdict(device) for device in devices()]}
    if command == "list":
        projects, warnings = [], []
        for path in sorted(root.glob("*/project.json")):
            try:
                projects.append(overview(path, load_project(path)))
            except (ValueError, TypeError, OSError, KeyError) as error:
                warnings.append(f"{path.parent.name}: {error}")
        return 0, {"projects": projects, "warnings": warnings}
    if command in {"demo", "import-midi", "transcribe"}:
        title = "Harbor Sketch" if command == "demo" else args.title or args.input.stem
        midi = args.midi if command == "transcribe" else None
        path = project_path(title, root)
        if midi is not None:
            if midi.suffix.lower() not in {".mid", ".midi"}:
                raise ValueError("The transcription output must end in .mid or .midi.")
            if midi.exists():
                raise FileExistsError(f"Output already exists: {midi}")
        elif path.exists():
            raise FileExistsError(f"Project already exists: {path}. Use a different title.")
        if command == "demo":
            project = demo()
        elif command == "import-midi":
            project = import_midi(args.input, title)
        else:
            project = transcribe(args.input, title, source_url=args.url, engine=args.engine, onset=args.onset,
                                 frame=args.frame, minimum_ms=args.minimum_ms)
        if midi is not None:
            write_midi(project, midi)
            return 0, {"output": str(midi.resolve()), "notes": len(project.notes), "method": project.method}
        save_project(path, project, create=True)
        return 0, overview(path, project)
    if command == "score" and args.project.suffix.lower() in {".mid", ".midi"}:
        return 0, export_score(import_midi(args.project, args.project.stem), args.output, beats=args.beats)
    path = require_project(args.project, root)
    workspace = project_workspace(path)
    writes_project = command in {"add-melody", "add-audio", "vocal-midi", "mix", "edit", "undo", "redo", "plugin-sound"}
    if writes_project:
        if args.output.exists():
            raise FileExistsError(f"Output already exists: {args.output}")
        project, history = open_document(path)
        before = asdict(project)
    elif command == "inspect":
        project, history = open_document(path)
    else:
        project = load_project(path)
    if command == "plugin-sound":
        track = item_at(project.tracks, args.track, "MIDI track")
        if track.instrument is None:
            raise ValueError(f"Track {args.track} has no VST3 instrument.")
        sound = ({"kind": "program", "unit": args.unit, "index": args.program}
                 if args.program is not None else {"kind": "preset", "path": str(args.preset.resolve())})
        response = native_plugin_request("--vst-sound", {"plugin": asdict(track.instrument), "sound": sound})
        project.tracks[args.track - 1] = replace(track, instrument=VST(**response["plugin"]))
        history.record(before, asdict(project))
        save_project(args.output, project, create=True, history=history)
        return 0, {"project": str(args.output.resolve()), "track": args.track, "sound": response["name"]}
    if command == "organize":
        project.folder = (args.folder or "").strip()
        project.validate()
        payload = json.loads(path.read_text(encoding="utf-8-sig"))
        if project.folder:
            payload["folder"] = project.folder
        else:
            payload.pop("folder", None)
        save_document(path, payload)
        return 0, overview(path, project)
    if command in {"edit", "undo", "redo"}:
        if command == "edit":
            operations = json.loads(args.patch.read_text(encoding="utf-8-sig"))
            if not isinstance(operations, list):
                operations = [operations]
            for operation in operations:
                project = edit(project, **operation)
            history.record(before, asdict(project))
        else:
            folder = project.folder
            project = history.step(project, forward=command == "redo")
            project.folder = folder
        save_project(args.output, project, create=True, history=history)
        return 0, overview(args.output, project)
    if command == 'audit':
        return 0, sub_octaves(project)
    if command == "inspect":
        result = overview(path, project)
        result["midi_clips"] = [{"number": i, **asdict(clip)}
                                for i, clip in enumerate(midi_regions(project), 1)]
        result["edit_history"] = {"undo": len(history.undo), "redo": len(history.redo)}
        for raw, layer in zip(result["audio_layers"], project.audio_tracks):
            raw["clips"] = [asdict(clip) for clip in layer.active_clips]
        if args.notes:
            result["events"] = [
                {"note": i, "start": note.start, "end": note.end, "pitch": note.pitch, "name": pitch_name(note.pitch),
                 "velocity": note.velocity, "track": note.track, "bends": note.bends}
                for i, note in sorted(enumerate(project.notes, 1), key=lambda entry: (
                    entry[1].start, entry[1].track, entry[1].pitch))
            ]
        return 0, result
    if command == "export-midi":
        write_midi(project, args.output)
        return 0, {"output": str(args.output.resolve()), "notes": len(project.notes)}
    if command == "score":
        layout = json.loads(args.layout.read_text(encoding="utf-8")) if args.layout else None
        return 0, export_score(project, args.output, beats=args.beats, layout=layout)
    if command == "add-melody":
        project = add_melody(project, args.melody, args.offset, args.transpose)
        history.record(before, asdict(project))
        save_project(args.output, project, create=True, history=history)
        return 0, overview(args.output, project)
    if command in {"add-audio", "vocal-midi", "mix"}:
        if command == "add-audio":
            project = import_take(project, args.recording, args.output.parent, args.offset,
                                  args.name or args.recording.stem)
        elif command == "vocal-midi":
            layer = item_at(project.audio_tracks, args.layer, "audio layer")
            clip = None
            if args.take is not None:
                clip = item_at(layer.takes, args.take, "take")
            elif args.clip is not None or args.range:
                clip = item_at(layer.active_clips, args.clip if args.clip is not None else 1, "audio clip")
            if args.range:
                start, end = map(float, args.range.split(":"))
                if not clip.start <= start <= end - .002 or end > clip.end:
                    raise ValueError("Choose a phrase within the clip or take.")
                clip = audio_slice(clip, start, end)
            project = vocal_melody(project, args.layer - 1, clip, workspace=workspace)
        else:
            settings = json.loads(args.settings.read_text(encoding="utf-8-sig"))
            if not isinstance(settings, dict) or settings.keys() - {"midi", "audio", "master"}:
                raise ValueError("Mix settings take midi, audio, and master keys.")
            for name, layers in (("midi", project.tracks), ("audio", project.audio_tracks)):
                patches = settings.get(name, {})
                if not isinstance(patches, dict):
                    raise ValueError(f"{name} mix settings must be keyed by layer number.")
                for number, patch in patches.items():
                    i = int(number) - 1
                    if not 0 <= i < len(layers):
                        raise ValueError(f"Unknown {name} layer number: {number}")
                    if not isinstance(patch, dict):
                        raise ValueError(f"{name} layer settings must be an object.")
                    assign = {}
                    if name == "midi" and "instrument" in patch:
                        instrument = patch.pop("instrument")
                        assign["instrument"] = VST(**instrument) if instrument is not None else None
                    layers[i] = replace(layers[i], mix=replace(layers[i].mix, **mix_patch(patch)), **assign)
            project.master = replace(project.master, **mix_patch(settings.get("master", {})))
        history.record(before, asdict(project))
        save_project(args.output, project, create=True, history=history)
        return 0, overview(args.output, project)
    if command == "video":
        return 0, export_video(project, args.output, theme=args.theme, width=args.width,
                               fps=args.fps, waveform=args.wav, view=args.view, colors=args.colors,
                               style=args.style, workspace=workspace)
    if command == "source-audio":
        if not project.source_file or Path(project.source_file).suffix.lower() in {".mid", ".midi"}:
            raise ValueError("Project has no source audio.")
        source = (workspace or Path.cwd()) / project.source_file
        return 0, {"output": str(args.output.resolve()), "duration": decode(source, args.output)}
    render_audio = render_mp3 if args.output.suffix.lower() == ".mp3" else render
    return 0, {"output": str(args.output.resolve()),
               **render_audio(project, args.output, plugin=args.vst3, preset=args.preset,
                              sample_rate=args.sample_rate, workspace=workspace)}
