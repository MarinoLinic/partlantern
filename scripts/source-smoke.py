"""Exercise the native CLI and review renderer with fictional data."""

import argparse
from array import array
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import wave
from xml.etree import ElementTree


TITLE = "Portside Etude"
SOURCE = Path(__file__).resolve().parents[1]


def verify(condition, message):
    if not condition:
        raise RuntimeError(message)


def run(*command, cwd, env):
    result = subprocess.run(command, cwd=cwd, env=env, capture_output=True,
                            encoding="utf-8", errors="replace", timeout=120)
    if result.returncode:
        raise RuntimeError(f"{command!r} exited {result.returncode}\n{result.stdout}{result.stderr}")
    return result.stdout


def project_file(workspace):
    file = workspace / ".local" / "projects" / "portside-etude" / "project.json"
    file.parent.mkdir(parents=True)
    recording = file.with_name("reference.wav")
    samples = array("h", (round(1200 * math.sin(2 * math.pi * 440 * i / 48_000)) for i in range(24_000)))
    if sys.byteorder != "little":
        samples.byteswap()
    with wave.open(str(recording), "wb") as wav:
        wav.setparams((1, 2, 48_000, 0, "NONE", "not compressed"))
        wav.writeframes(samples.tobytes())
    relative = recording.relative_to(workspace).as_posix()
    notes = []
    for track, pitches in enumerate(((60, 64, 67, 72), (48, 52, 55, 48))):
        for index, pitch in enumerate(pitches):
            start = index * .5
            notes.append(dict(start=start, end=start + .38, pitch=pitch, velocity=84, track=track))
    file.write_text(json.dumps({
        "title": TITLE,
        "tracks": [{"name": "Piano", "voice": "keys"}, {"name": "Bass", "voice": "bass", "program": 35}],
        "notes": notes,
        "tempo": 120,
        "meter": [4, 4],
        "source_file": relative,
        "audio_tracks": [{"name": "Recording", "file": relative, "start": 1.9,
                          "duration": .5, "source_duration": .5}],
    }), encoding="utf-8")
    return file


def verify_audio(path):
    with wave.open(str(path), "rb") as wav:
        verify((wav.getnchannels(), wav.getsampwidth(), wav.getframerate()) == (2, 2, 48_000),
               "The mix must be stereo 48 kHz, 16-bit PCM")
        samples = array("h", wav.readframes(wav.getnframes()))
    if sys.byteorder != "little":
        samples.byteswap()
    verify(len(samples) > 96_000 and max(abs(sample) for sample in samples) > 100,
           "The instrument and recording mix is short or silent")


def smoke_exports(native, output, env):
    workspace = output / "project library"
    project = project_file(workspace)
    auto = json.loads(run(native, "--library-status", cwd=SOURCE, env=env))
    verify(SOURCE.samefile(auto["root"]), "Source workspace discovery did not find the checkout")
    catalog = json.loads(run(native, "--library-status", workspace, cwd=output, env=env))
    verify(workspace.samefile(catalog["root"]) and catalog["projects"] == 1,
           "The independent workspace did not resolve to the fictional catalog")

    def export(*args):
        return run(native, *args, cwd=workspace, env=env)

    audio = output / "mix.wav"
    export("--render", workspace, project, audio, "48000")
    verify_audio(audio)

    companion_env = {**env, "PARTLANTERN_WORKSPACE": str(workspace)}
    companion = (sys.executable, SOURCE / "music_tools_entry.py")
    library = json.loads(run(*companion, "list", "--print-json", cwd=output, env=companion_env))
    verify([item["title"] for item in library["projects"]] == [TITLE],
           "The companion CLI did not open the configured project library")
    companion_audio = output / "companion-mix.wav"
    run(*companion, "render", "portside-etude", "-o", companion_audio, "--sample-rate", "48000",
        cwd=output, env=companion_env)
    verify_audio(companion_audio)

    score = output / "score.musicxml"
    export("--score", workspace, project, score)
    root = ElementTree.parse(score).getroot()
    verify(root.tag == "score-partwise" and root.findtext("work/work-title") == TITLE
           and len(root.findall("part")) == 2 and len(root.findall(".//pitch")) >= 8,
           "MusicXML must contain the title and both scored voices")

    import pymupdf

    pdf = output / "score.pdf"
    export("--score", workspace, project, pdf)
    with pymupdf.open(pdf) as document:
        verify(len(document) >= 1, "The PDF is missing score pages")
        page = document[0]
        raster = page.get_pixmap(colorspace=pymupdf.csGRAY)
        verify(TITLE in page.get_text() and sum(value < 100 for value in raster.samples) > 1000,
               "The score page must contain a printed title and visible notation")

    for view, style, dimensions in (
        ("sideways", "stage", (640, 360)),
        ("sideways", "monochrome", (640, 360)),
        ("falling", "sheet-music", (360, 640)),
    ):
        video = output / f"{style}.mp4"
        export("--video", workspace, project, video, view, "360", "15", audio, f"--style={style}")
        probe = json.loads(run("ffprobe", "-v", "error", "-show_streams", "-show_format",
                               "-of", "json", video, cwd=output, env=env))
        picture = next((stream for stream in probe["streams"] if stream["codec_type"] == "video"), {})
        soundtrack = next((stream for stream in probe["streams"] if stream["codec_type"] == "audio"), {})
        verify((picture.get("width"), picture.get("height")) == dimensions
               and picture.get("codec_name") == "h264" and soundtrack.get("codec_name") == "aac"
               and float(probe["format"]["duration"]) > 1,
               f"The {style} video has the wrong size, duration, or streams")
        run("ffmpeg", "-hide_banner", "-v", "error", "-xerror", "-i", video,
            "-map", "0:v:0", "-map", "0:a:0", "-f", "null", "-", cwd=output, env=env)
    print("Verified independent catalog, native and companion audio, two-part MusicXML, PDF, and all three video styles.",
          flush=True)


def smoke_gui(native, output, env):
    from PIL import Image

    for surface in ("arrangement", "score", "video-style"):
        folder = output / surface
        run(native, "--review-workspace", folder, surface, cwd=output, env=env)
        with Image.open(folder / "studio.png") as capture:
            verify(capture.width >= 1000 and capture.height >= 600
                   and len(capture.convert("RGB").getcolors(64) or ()) != 1,
                   f"The {surface} viewport did not render")
    print("Verified the native arrangement, score export, and notation video settings viewports.", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--gui-only", action="store_true")
    options = parser.parse_args()
    native, output = options.native.resolve(strict=True), options.output.resolve()
    output.mkdir(parents=True)
    env = os.environ.copy()
    env.pop("PARTLANTERN_WORKSPACE", None)
    env["PARTLANTERN_CACHE_DIR"] = str(output / "cache")
    env["PARTLANTERN_NATIVE"] = str(native)
    if options.gui_only:
        smoke_gui(native, output, env)
    else:
        smoke_exports(native, output, env)


if __name__ == "__main__":
    main()
