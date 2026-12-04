"""Small modal forms for the desktop app's export and melody workflows."""
import os
import tempfile
from pathlib import Path
from tkinter import filedialog, messagebox, simpledialog

from .core import ROOT, add_melody, save_project


def open_voice_tool(app):
    launcher = ROOT.parent / "tools-voice-midi" / "Open Voice MIDI.cmd"
    if launcher.is_file():
        os.startfile(str(launcher))
    else:
        app.status.set("Voice MIDI is available as a separate tool in My Programs.")


def add_melody_dialog(app):
    if app.busy:
        return
    path = filedialog.askopenfilename(parent=app.root, title="Add a melody MIDI as a new track",
                                      filetypes=[("Standard MIDI", "*.mid *.midi")])
    if not path:
        return
    offset = simpledialog.askfloat("Align melody", "Start delay in seconds",
                                   initialvalue=round(app.cursor, 3), minvalue=0, maxvalue=300, parent=app.root)
    if offset is None:
        return
    try:
        replacement = add_melody(app.project, Path(path), offset)
    except (ValueError, OSError, EOFError) as error:
        messagebox.showerror("Could not add the melody", str(error), parent=app.root)
        return
    app.project = app.roll.project = replacement
    app.changed(None)


def score_dialog(app):
    if app.busy or not app.project.notes:
        return
    dest = filedialog.asksaveasfilename(parent=app.root, title="Export sheet music", defaultextension=".pdf",
                                        filetypes=[("Printable score", "*.pdf"), ("Editable MusicXML", "*.musicxml")],
                                        initialfile=f"{app.project.title}.pdf")
    if dest:
        staged_export(app, "score", dest, "Engraving sheet music…", timeout=90)


def video_dialog(app):
    if app.busy or not (app.project.notes or app.project.audio_tracks):
        return
    dest = filedialog.asksaveasfilename(parent=app.root, title="Export portrait video", defaultextension=".mp4",
                                        initialfile=f"{app.project.title}.mp4", filetypes=[("MP4 video", "*.mp4")])
    if dest:
        staged_export(app, "video", dest, "Rendering MP4…", "--width", "720", timeout=700)


def staged_export(app, command, target, status, *args, timeout):
    project = app.project

    def run():
        with tempfile.TemporaryDirectory(prefix="music-tools-export-") as stage:
            path = Path(stage) / "project.json"
            save_project(path, project, create=True)
            return app.run_cli(command, path, *args, "-o", target, timeout=timeout)

    app.submit(status, run, lambda _: app.status.set(f"Saved · {target}"))
