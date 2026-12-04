"""Native Windows workspace for reviewing, editing and playing MIDI projects."""
from __future__ import annotations

import argparse
from dataclasses import asdict
import ctypes
import json
import os
import queue
import subprocess
import sys
import tempfile
import threading
import tkinter as tk
from pathlib import Path
from tkinter import filedialog, messagebox, simpledialog, ttk

from .audio import SAMPLE_RATE, decode, has_vst, render, scan_plugins, wav_duration
from .arrangement import EditHistory, bar_size, clip_notes, edit, grid_size, midi_regions, open_document
from .arranger_ui import Arrangement, Waveform
from .editor_actions import EditorActions
from .core import PROJECTS, ROOT, Project, demo, load_project, pitch_name, project_path, save_project, write_midi
from .ui_exports import add_melody_dialog, open_voice_tool, score_dialog, video_dialog
from .roll import AMBER, INK, LINE, MUTED, PANEL, TEXT, TRACK_COLORS, PianoRoll
from .studio_ui import mixer_dialog, record_dialog

SURFACE = "#162638"
SIDEBAR = "#0e1a28"
BLUE = "#263b52"
FONT = ("Segoe UI", 10)
TITLE_FONT = ("Bahnschrift SemiBold", 27)


class WavePlayer:
    """Play PCM through PortAudio and report the device's sample position."""

    def __init__(self):
        self.stream = None
        self.playing = False
        self.position = 0
        self.rate = 44100
        self.clock_start = None
        self.samples = None
        self.loop = None
        self.display_offset = 0
        self.start_frame = 0
        self.emitted = 0

    def start(self, path, seconds, *, loop=None, display_offset=0):
        import wave
        import numpy as np
        import sounddevice as sd

        self.stop()
        with wave.open(str(path), "rb") as wav:
            if wav.getsampwidth() != 2:
                raise OSError("Playback expects 16-bit PCM.")
            self.rate = wav.getframerate()
            channels = wav.getnchannels()
            frames = wav.getnframes()
            samples = np.frombuffer(wav.readframes(frames), dtype="<i2").reshape(-1, channels)
        self.loop = tuple(round(t * self.rate) for t in loop) if loop else None
        self.display_offset = display_offset
        if self.loop:
            first, last = self.loop
            if last > frames:
                samples = np.pad(samples, ((0, last - frames), (0, 0)))
                frames = last
            if not first <= round(seconds * self.rate) < last:
                seconds = first / self.rate
        self.samples = samples
        self.position = self.start_frame = max(0, min(round(seconds * self.rate), frames - 1))
        self.emitted = 0
        self.clock_start = None

        def callback(out, count, timing, _status):
            if self.clock_start is None:
                self.clock_start = timing.outputBufferDacTime
            if self.loop:
                first, last = self.loop
                positions = first + (self.start_frame - first + self.emitted + np.arange(count)) % (last - first)
                out[:] = samples[positions]
                self.emitted += count
                self.position = first + (self.start_frame - first + self.emitted) % (last - first)
                return
            end = min(frames, self.position + count)
            valid = end - self.position
            out[:valid] = samples[self.position:end]
            out[valid:] = 0
            self.position = end
            self.emitted += valid
            if end == frames:
                raise sd.CallbackStop

        def finished():
            self.playing = False

        try:
            self.stream = sd.OutputStream(samplerate=self.rate, channels=channels, dtype="int16",
                                          latency="low", callback=callback, finished_callback=finished)
            self.playing = True
            self.stream.start()
        except sd.PortAudioError as error:
            self.stop()
            raise OSError(f"Could not open the audio output device: {error}") from error

    def state(self):
        seconds = self.position / self.rate
        if self.playing and self.clock_start is not None:
            played = self.start_frame + max(0, min(self.emitted, (self.stream.time - self.clock_start) * self.rate))
            if self.loop:
                first, last = self.loop
                played = first + (played - first) % (last - first)
            seconds = played / self.rate
        return ("playing" if self.playing else "stopped", seconds + self.display_offset)

    def stop(self):
        if self.stream:
            self.stream.abort()
            self.stream.close()
            self.stream = None
        self.playing = False
        self.samples = None


class MusicTools(EditorActions):
    def __init__(self, root, *, demo_only=False, catalog=PROJECTS):
        self.root = root
        self.catalog = catalog
        self.demo_only = demo_only
        self.project = None
        self.path = None
        self.project_files = []
        self.external_projects = []
        self.selected = None
        self.selected_notes = set()
        self.dirty = False
        self.busy = False
        self.active_audio = None
        self.cursor = 0.0
        self.player = WavePlayer()
        self.cache = tempfile.TemporaryDirectory(prefix="music-tools-playback-")
        self.previews = {}
        self.jobs = queue.SimpleQueue()
        self.background_jobs = queue.SimpleQueue()
        self.fields = {}
        self.edit_track = 0
        self.microphone = ""
        self.backing_output = ""
        self.input_channel = 0
        self.spectrum = None
        self.loop_region = None
        self.loop_playback = tk.BooleanVar(value=False)
        self.grid = tk.IntVar(value=4)
        self.take_choice = tk.StringVar()
        self.pitch_scroll = 0
        self.clip_selection = None
        self.panel_kind = None
        self.history = EditHistory()
        self.before = {}
        self.saved = {}
        self.status = tk.StringVar(value="Ready")
        self.position = tk.StringVar(value="00:00.0")
        self.title_var = tk.StringVar(value="Projects")
        self.subtitle = tk.StringVar(value="")
        self.selection_text = tk.StringVar(value="Select a note in the piano roll to edit it.")

        root.title("Music Tools")
        root.geometry("1210x780")
        root.minsize(1110, 650)
        root.configure(bg=INK)
        root.iconbitmap(default=str(ROOT / "assets/music-tools.ico"))
        root.protocol("WM_DELETE_WINDOW", self.close)
        root.bind("<Control-s>", lambda _: self.save())
        root.bind("<Control-r>", lambda _: record_dialog(self))
        root.bind("<Control-z>", lambda event: self.step_edit(event))
        root.bind("<Control-y>", lambda event: self.step_edit(event, forward=True))
        root.bind("<Control-e>", lambda _: self.toggle_clip())
        root.bind("<space>", self.space)
        root.bind("<Delete>", self.remove_selected)
        self.style()
        self.build()
        self.refresh()
        root.after(70, self.receive)
        root.after(40, self.tick)

    def style(self):
        style = ttk.Style()
        style.theme_use("clam")
        style.configure("TFrame", background=SURFACE)
        style.configure("Main.TFrame", background=INK)
        style.configure("Roll.TFrame", background=PANEL)
        style.configure("TScrollbar", background=BLUE, troughcolor=INK, bordercolor=LINE,
                        lightcolor=BLUE, darkcolor=BLUE, arrowcolor=TEXT)
        style.configure("TCombobox", fieldbackground="#e5e7e9", foreground=INK,
                        background=BLUE, arrowcolor=TEXT, bordercolor=LINE)
        style.configure("TNotebook", background=INK, bordercolor=LINE)
        style.configure("TNotebook.Tab", background=BLUE, foreground=TEXT, padding=(14, 7))
        style.map("TNotebook.Tab", background=[("selected", PANEL)])
        style.configure("Horizontal.TProgressbar", background=AMBER, troughcolor=INK, bordercolor=LINE)

    def label(self, parent, text="", *, variable=None, bg=SURFACE, fg=TEXT, font=FONT, **options):
        return tk.Label(parent, text=text, textvariable=variable, bg=bg, fg=fg,
                        font=font, anchor="w", **options)

    def button(self, parent, text, command, *, primary=False, compact=False):
        return tk.Button(
            parent, text=text, command=command, font=("Segoe UI Semibold", 9 if compact else 10),
            bg=AMBER if primary else BLUE, fg=INK if primary else TEXT,
            activebackground="#ffce8e" if primary else "#385474", activeforeground=INK if primary else TEXT,
            disabledforeground="#a5aab0", padx=10 if compact else 14, pady=5 if compact else 7,
            relief="flat", borderwidth=0, highlightthickness=1, highlightbackground=LINE,
            highlightcolor=AMBER, cursor="hand2",
        )

    def build(self):
        r = self.root
        top = tk.Frame(r, bg=INK, padx=20, pady=13)
        top.pack(fill="x")
        self.brand = tk.PhotoImage(file=str(ROOT / "assets/music-tools.png")).subsample(2)
        tk.Label(top, image=self.brand, bg=INK, padx=0).pack(side="left", padx=(0, 11))
        self.label(top, "Music Tools", bg=INK, font=("Bahnschrift SemiBold", 23)).pack(side="left")
        self.button(top, "Import audio, video or MIDI", self.import_file, primary=True).pack(side="right")
        self.button(top, "New", self.new_project).pack(side="right", padx=(0, 8))
        self.button(top, "Open project…", self.open_existing).pack(side="right", padx=(0, 8))
        self.button(top, "Add melody…", lambda: add_melody_dialog(self)).pack(side="right", padx=(0,8))

        self.label(r, "", bg=LINE, font=("Segoe UI", 1)).pack(fill="x")
        body = tk.Frame(r, bg=INK)
        body.pack(fill="both", expand=True)
        sidebar = tk.Frame(body, width=276, bg=SIDEBAR, padx=14, pady=18)
        sidebar.pack(side="left", fill="y")
        sidebar.pack_propagate(False)
        self.label(sidebar, "Projects", bg=SIDEBAR, font=("Bahnschrift SemiBold", 18)).pack(fill="x", padx=4)
        holder = tk.Frame(sidebar, bg=SIDEBAR)
        holder.pack(fill="both", expand=True, pady=(16, 4))
        self.library = tk.Listbox(
            holder, bg=SIDEBAR, fg=TEXT, font=("Segoe UI Semibold", 10),
            selectbackground="#31475e", selectforeground="#fff2cc", bd=0, relief="flat",
            activestyle="none", highlightthickness=1, highlightbackground=LINE, highlightcolor=AMBER,
            exportselection=False, height=8,
        )
        self.library.pack(side="left", fill="both", expand=True)
        library_scroll = ttk.Scrollbar(holder, command=self.library.yview)
        library_scroll.pack(side="right", fill="y")
        self.library.configure(yscrollcommand=library_scroll.set)
        self.library.bind("<<ListboxSelect>>", self.open_selection)
        self.button(sidebar, "Open Voice MIDI", lambda: open_voice_tool(self), compact=True).pack(fill="x", pady=(10,0))
        self.button(sidebar, "Open project folder", self.open_folder, compact=True).pack(fill="x", pady=(6, 0))

        self.main_area = tk.Frame(body, bg=SURFACE, padx=23, pady=15)
        self.main_area.pack(fill="both", expand=True)
        header = tk.Frame(self.main_area, bg=SURFACE)
        header.pack(fill="x")
        self.label(header, variable=self.title_var, font=TITLE_FONT).pack(side="top", anchor="w")
        self.label(header, variable=self.subtitle, fg=MUTED, font=("Segoe UI", 9)).pack(side="top", anchor="w",
                                                                                        pady=(0, 4))

        toolbar = tk.Frame(self.main_area, bg=SURFACE)
        toolbar.pack(fill="x", pady=(9, 10))
        self.play_button = self.button(toolbar, "▶  Play mix", lambda: self.play("midi"), primary=True)
        self.play_button.pack(side="left", padx=(0, 6))
        record = self.button(toolbar, "● Record", lambda: record_dialog(self), compact=True)
        record.configure(fg="#ffbbb5", activeforeground="#ffddd7")
        record.pack(side="left", padx=(0, 6))
        self.source_button = self.button(toolbar, "Play source", lambda: self.play("source"), compact=True)
        self.source_button.pack(side="left", padx=(0, 6))
        self.button(toolbar, "Stop", self.stop, compact=True).pack(side="left")
        self.label(toolbar, variable=self.position, font=("Consolas", 13, "bold"), fg=AMBER).pack(
            side="left", padx=(10, 4))
        self.export_menu = tk.Menu(r, tearoff=False, bg=PANEL, fg=TEXT, activebackground=BLUE)
        self.export_menu.add_command(label="MIDI file…", command=self.export_midi)
        self.export_menu.add_command(label="Sheet music…", command=lambda: score_dialog(self))
        self.export_menu.add_command(label="WAV audio…", command=self.render_dialog)
        self.export_menu.add_command(label="Portrait video…", command=lambda: video_dialog(self))
        control = self.button(toolbar, "Export ▾", lambda: self.export_menu.tk_popup(
            control.winfo_rootx(), control.winfo_rooty()+control.winfo_height()))
        control.pack(side="right")
        self.button(toolbar, "Mixer", self.open_mixer, compact=True).pack(side="right", padx=(0, 6))
        self.button(toolbar, "Spectrum", self.open_spectrum, compact=True).pack(side="right", padx=(0, 6))

        strip = tk.Frame(self.main_area, bg=INK, padx=8, pady=5)
        strip.pack(fill="x")
        self.undo_button = self.button(strip, "Undo", lambda: self.step_edit(), compact=True)
        self.undo_button.pack(side="left")
        self.redo_button = self.button(strip, "Redo", lambda: self.step_edit(forward=True), compact=True)
        self.redo_button.pack(side="left", padx=(4, 8))
        self.button(strip, "Edit clip", self.toggle_clip, compact=True).pack(side="left")
        self.clip_menu = tk.Menu(self.root, tearoff=False)
        for name, action in (
            ("Move…", "move"), ("Duplicate…", "duplicate"), ("Split at playhead", "split"),
            ("Trim…", "trim"), ("Rename MIDI clip…", "rename"), ("Delete clip", "delete"),
        ):
            self.clip_menu.add_command(label=name, command=lambda op=action: self.clip_action(op))
        clip_actions = self.button(strip, "Clip ▾", lambda: self.clip_menu.tk_popup(
            clip_actions.winfo_rootx(), clip_actions.winfo_rooty() + clip_actions.winfo_height()), compact=True)
        clip_actions.pack(side="left", padx=4)
        self.button(strip, "Loop…", self.set_loop, compact=True).pack(side="left", padx=(4, 3))
        from .studio_ui import check
        check(strip, "Repeat", self.loop_playback, bg=INK, command=self.repeat_changed).pack(side="left")
        self.panes = ttk.Panedwindow(self.main_area, orient="vertical")
        self.panes.pack(fill="both", expand=True, pady=(1, 0))
        self.panes.bind("<Configure>", self.fit_clip_panel)
        self.timeline = Arrangement(self.panes, self)
        self.panes.add(self.timeline, weight=1)
        for label, zoom in (("+", 1.55), ("−", 1 / 1.55), ("Fit", 0)):
            self.button(strip, label, lambda factor=zoom: self.timeline.change_zoom(
                self.timeline.zoom * factor), compact=True).pack(side="right", padx=(4, 0))
        self.snap_label = tk.StringVar(value="1/16")
        snap = ttk.Combobox(strip, textvariable=self.snap_label, width=6, state="readonly",
                            values=("Off", "1/4", "1/8", "1/16", "1/32"))
        snap.pack(side="right", padx=(5, 3))
        snap.bind("<<ComboboxSelected>>", self.change_grid)
        self.label(strip, "Snap", bg=INK, fg=MUTED).pack(side="right")

        self.clip_panel = tk.Frame(self.panes, bg=PANEL, padx=9, pady=6)
        head = tk.Frame(self.clip_panel, bg=PANEL)
        head.pack(fill="x", pady=(0, 5))
        self.clip_caption = tk.StringVar()
        self.label(head, variable=self.clip_caption, bg=PANEL, fg=AMBER,
                   font=("Segoe UI Semibold", 10)).pack(side="left")
        self.button(head, "Hide", self.hide_clip, compact=True).pack(side="right")
        self.midi_tools = tk.Frame(head, bg=PANEL)
        self.button(self.midi_tools, "Octave +", lambda: self.shift_octave(12), compact=True).pack(side="right")
        self.button(self.midi_tools, "Octave −", lambda: self.shift_octave(-12), compact=True).pack(side="right", padx=4)
        self.button(self.midi_tools, "Quantize", self.quantize, compact=True).pack(side="right")
        self.button(self.midi_tools, "Pitch curve…", self.edit_curve, compact=True).pack(side="right", padx=4)
        self.midi_panel = tk.Frame(self.clip_panel, bg=PANEL)
        self.roll = PianoRoll(self.midi_panel, self)
        editor = tk.Frame(self.midi_panel, bg=PANEL, pady=4)
        editor.pack(side="bottom", fill="x")
        self.roll.pack(fill="both", expand=True)
        details = tk.Frame(editor, bg=PANEL)
        details.pack(fill="x")
        for field, label_text in (("pitch", "MIDI pitch"), ("start", "Start (s)"), ("end", "End (s)"),
                                  ("velocity", "Velocity"), ("track", "Track #")):
            group = tk.Frame(details, bg=PANEL)
            group.pack(side="left", padx=(0, 10))
            self.label(group, label_text, bg=PANEL, fg=MUTED, font=("Segoe UI", 9)).pack(anchor="w")
            value = tk.StringVar()
            entry = tk.Entry(group, textvariable=value, width=8, bg="#22354a", fg=TEXT, bd=0,
                             font=("Consolas", 11), insertbackground=TEXT, highlightthickness=1,
                             highlightbackground=LINE, highlightcolor=AMBER)
            entry.pack(ipady=5)
            entry.bind("<Return>", lambda _: self.apply_note())
            self.fields[field] = value
        self.button(details, "Apply note edit", self.apply_note, compact=True).pack(side="left", anchor="s")
        self.label(details, variable=self.selection_text, bg=PANEL, fg=MUTED
                   ).pack(side="left", anchor="s", padx=(8, 0), pady=8)
        self.wave_panel = tk.Frame(self.clip_panel, bg=PANEL)
        self.waveform = Waveform(self.wave_panel, self)
        take_bar = tk.Frame(self.wave_panel, bg=PANEL)
        take_bar.pack(fill="x", pady=(0, 6))
        self.take_picker = ttk.Combobox(take_bar, textvariable=self.take_choice, state="readonly", width=19)
        self.take_picker.pack(side="left")
        self.take_picker.bind("<<ComboboxSelected>>", lambda _: self.show_audio_source())
        self.button(take_bar, "Audition", self.audition_phrase, compact=True).pack(side="left", padx=(5, 0))
        self.button(take_bar, "Use phrase", self.comp_phrase, compact=True).pack(side="left", padx=5)
        self.button(take_bar, "Vocal to MIDI", self.convert_phrase, compact=True).pack(side="right")
        self.button(take_bar, "Trim to phrase", self.trim_phrase, compact=True).pack(side="right", padx=5)
        waveform_fields = tk.Frame(self.wave_panel, bg=PANEL)
        waveform_fields.pack(fill="x", pady=(5, 0))
        for label, var in (("From (s)", self.waveform.start), ("To (s)", self.waveform.end)):
            self.label(waveform_fields, label, bg=PANEL, fg=MUTED).pack(side="left", padx=(0, 5))
            field = ttk.Entry(waveform_fields, width=9, textvariable=var)
            field.pack(side="left", padx=(0, 12))
            field.bind("<Return>", lambda _: self.waveform.draw())
        self.label(waveform_fields, "Drag across the waveform to select a phrase.", bg=PANEL, fg=MUTED
                   ).pack(side="left")
        self.waveform.pack(fill="both", expand=True, before=waveform_fields)
        foot = tk.Frame(r, bg=INK, padx=19, pady=8)
        foot.pack(side="bottom", before=body, fill="x")
        self.label(foot, variable=self.status, bg=INK, fg=MUTED, font=("Segoe UI", 9)).pack(fill="x")

    def refresh(self, select=None):
        self.project_files = list(dict.fromkeys([*sorted(self.catalog.glob("*/project.json")),
                                                *self.external_projects]))
        self.library.delete(0, tk.END)
        index = None
        if self.demo_only or not self.project_files:
            self.project_files = [None, *self.project_files]
        for i, path in enumerate(self.project_files):
            try:
                text = load_project(path).title if path else "Harbor Sketch  ·  Demo"
            except (OSError, ValueError, TypeError, KeyError):
                text = path.parent.name
            self.library.insert(tk.END, "  " + text)
            if path == select:
                index = i
        index = index if index is not None else 0
        self.library.selection_set(index)
        self.library.see(index)
        self.load(self.project_files[index])

    def open_selection(self, _=None):
        choice = self.library.curselection()
        if self.busy or not choice:
            return
        path = self.project_files[choice[0]]
        if path == self.path:
            return
        if self.confirm_switch():
            self.load(path)
        else:
            self.library.selection_clear(0, tk.END)
            self.library.selection_set(self.project_files.index(self.path))

    def confirm_switch(self):
        if not self.dirty:
            return True
        answer = messagebox.askyesnocancel("Unsaved project", "Save changes to this project?", parent=self.root)
        return answer is False or (answer is True and self.save())

    def load(self, path):
        try:
            project, history = open_document(path) if path else (demo(), EditHistory())
        except (OSError, ValueError, TypeError, KeyError) as error:
            self.status.set(f"Could not open project · {error}")
            return
        self.stop()
        self.project = project
        self.history = history
        self.before = asdict(project)
        self.saved = self.before
        self.path = path
        self.edit_track = 0
        self.dirty = False
        self.roll.project = project
        self.loop_region = None
        self.loop_playback.set(False)
        self.hide_clip()
        self.clip_selection = self.timeline.selected = None
        self.timeline.zoom = 1
        self.timeline.left = 0
        self.timeline.canvas.yview_moveto(0)
        self.roll.cursor = self.roll.left = 0
        self.roll.zoom = 1
        self.cursor = 0
        self.set_clock(0)
        self.select_note(None)
        self.update_project_text()
        return True

    def update_project_text(self):
        p = self.project
        self.title_var.set(p.title + (" *" if self.dirty else ""))
        counts = (
            f"{len(p.notes)} note{'s' if len(p.notes) != 1 else ''}",
            f"{len(p.tracks)} MIDI layer{'s' if len(p.tracks) != 1 else ''}",
            f"{len(p.audio_tracks)} audio layer{'s' if len(p.audio_tracks) != 1 else ''}",
        )
        self.subtitle.set("  ·  ".join((*counts, f"{p.duration:.1f} s")))
        self.timeline.draw()
        self.undo_button.configure(state="normal" if self.history.undo else "disabled")
        self.redo_button.configure(state="normal" if self.history.redo else "disabled")
        available = self.project.source_file and Path(self.project.source_file).suffix.lower() not in {".mid", ".midi"}
        self.source_button.configure(state="normal" if available else "disabled")
        self.status.set(p.review or "Space plays the mix. Click the timeline to set the playback position.")

    def open_folder(self):
        self.catalog.mkdir(parents=True, exist_ok=True)
        os.startfile(str(self.path.parent if self.path else self.catalog))

    def open_existing(self):
        if self.busy or not self.confirm_switch():
            return
        picked = filedialog.askopenfilename(parent=self.root, title="Open Music Tools project",
                                            filetypes=[("Music Tools projects", "*.json")])
        if picked:
            path = Path(picked).resolve()
            if not self.load(path):
                return
            if path not in self.project_files:
                self.external_projects.append(path)
            self.refresh(path)

    def new_project(self):
        if self.busy or not self.confirm_switch():
            return
        name = simpledialog.askstring("New project", "Project name", parent=self.root)
        if name:
            try:
                path = project_path(name, self.catalog)
                save_project(path, Project(name), create=True)
                self.refresh(path)
            except (OSError, ValueError) as error:
                messagebox.showerror("Could not create project", str(error), parent=self.root)

    def import_file(self):
        if self.busy or not self.confirm_switch():
            return
        selected = filedialog.askopenfilename(
            parent=self.root, title="Import audio, video or MIDI",
            filetypes=[("Audio, video and MIDI", "*.mp4 *.mov *.mkv *.webm *.wav *.mp3 *.m4a *.flac *.ogg *.mid *.midi"),
                       ("All files", "*.*")])
        if not selected:
            return
        source = Path(selected)
        name = simpledialog.askstring("Import recording", "Project name", initialvalue=source.stem, parent=self.root)
        if not name:
            return
        command = "import-midi" if source.suffix.lower() in {".mid", ".midi"} else "transcribe"
        self.submit("Reading source and detecting notes…" if command == "transcribe" else "Importing MIDI…",
                    lambda: self.run_cli("--projects-dir", self.catalog, command, source, "--title", name, timeout=180),
                    lambda result: self.refresh(Path(result["project"])))

    def save(self):
        if self.busy:
            return False
        try:
            path = self.path or project_path(self.project.title, self.catalog)
            save_project(path, self.project, create=self.path is None, history=self.history)
            self.dirty = False
            self.saved = asdict(self.project)
            if self.path is None:
                self.refresh(path)
            else:
                self.update_project_text()
            self.status.set(f"Saved · {path.parent.name}")
        except (OSError, ValueError) as error:
            messagebox.showerror("Could not save project", str(error), parent=self.root)
            return False
        return True

    def select_note(self, index, extend=False):
        if extend and index is not None:
            if index in self.selected_notes:
                self.selected_notes.remove(index)
            else:
                self.selected_notes.add(index)
            index = index if index in self.selected_notes else next(iter(self.selected_notes), None)
        else:
            self.selected_notes = {index} if index is not None else set()
        self.show_note(index)

    def show_note(self, index):
        self.selected = index
        self.roll.selected = self.selected_notes
        if index is None:
            self.selection_text.set("Double-click to draw notes")
            for field in self.fields.values():
                field.set("")
        else:
            note = self.project.notes[index]
            self.edit_track = note.track
            detail = f"  ·  {len(note.bends)} curve points" if note.bends else ""
            count = len(self.selected_notes)
            self.selection_text.set(f"{count} notes selected" if count > 1 else f"{pitch_name(note.pitch)}{detail}")
            for name, variable in self.fields.items():
                value = getattr(note, name)
                variable.set((f"{value:.5f}".rstrip("0").rstrip(".") if value else "0")
                             if isinstance(value, float) else str(value + (name == "track")))
        self.roll.draw()

    def apply_note(self):
        if self.selected is None or self.busy:
            return
        values = {key: v.get() for key, v in self.fields.items()}
        try:
            changes = {"velocity": int(values["velocity"])}
            if len(self.selected_notes) == 1:
                changes.update(start=float(values["start"]), end=float(values["end"]),
                               pitch=int(values["pitch"]), track=int(values["track"]) - 1)
            self.apply_notes([{"note": i + 1, **changes} for i in sorted(self.selected_notes)],
                             self.selected_notes)
        except ValueError as error:
            self.status.set(str(error))

    def edit_curve(self):
        if len(self.selected_notes) != 1 or self.busy:
            self.status.set("Select one note to edit its pitch curve.")
            return
        original = self.project.notes[self.selected]
        initial = ", ".join(f"{t:g}:{offset:g}" for t, offset in original.bends)
        text = simpledialog.askstring(
            "Pitch curve", "Enter seconds:semitones pairs separated by commas."
            "\nBegin at 0 seconds. Leave blank to clear the curve.",
            initialvalue=initial, parent=self.root,
        )
        if text is None:
            return
        try:
            points = tuple(tuple(float(x.strip()) for x in p.split(":")) for p in text.split(",") if p.strip())
            self.apply_notes([{"note": self.selected + 1, "bends": points}], self.selected_notes)
        except (TypeError, ValueError) as error:
            self.status.set(str(error))

    def remove_selected(self, event=None):
        if self.busy or (event and isinstance(event.widget, (tk.Entry, ttk.Entry, ttk.Combobox, tk.Text))):
            return
        timeline_has_focus = event and event.widget is self.timeline.canvas
        if (not timeline_has_focus and self.clip_is_open and self.selected_notes
                and self.clip_selection and self.clip_selection[0] == "midi"):
            self.apply_notes([{"note": i + 1, "delete": True} for i in sorted(self.selected_notes)], set())
        elif self.clip_selection:
            self.clip_action("delete")
        return "break"

    def changed(self, selection, status="Unsaved edits · Ctrl+S to save", *, record=True):
        self.stop(keep_position=True)
        current = asdict(self.project)
        if record:
            self.history.record(self.before, current)
        self.before = current
        self.dirty = current != self.saved
        self.previews.pop(("midi", self.path), None)
        self.roll.project = self.project
        self.select_note(selection)
        self.update_project_text()
        if self.clip_is_open:
            self.show_clip()
        self.status.set(status)

    def seek(self, seconds):
        self.stop(keep_position=True)
        self.cursor = seconds
        self.roll.move_cursor(seconds)
        self.waveform.move_cursor(seconds)
        self.timeline.cursor()
        self.set_clock(seconds)

    def space(self, event):
        if isinstance(event.widget, (tk.Entry, ttk.Entry, tk.Text, tk.Button, tk.Listbox, ttk.Combobox, tk.Checkbutton)):
            return
        if self.active_audio == "midi":
            self.stop(keep_position=True)
        else:
            self.play("midi")
        return "break"

    def set_clock(self, seconds):
        minutes, seconds = divmod(seconds, 60)
        self.position.set(f"{int(minutes):02}:{seconds:04.1f}")

    def play(self, kind):
        if self.busy:
            return
        p = self.project
        if kind == "midi" and not (p.notes or p.audio_tracks):
            self.status.set("Add notes or an audio layer before playing the mix.")
            return
        if self.active_audio == kind:
            self.stop(keep_position=True)
            return
        self.stop(keep_position=True)
        key = (kind, self.path)
        if key in self.previews:
            try:
                self.open_audio(self.previews[key], kind)
            except OSError as error:
                self.status.set(str(error))
                messagebox.showerror("Music Tools", str(error), parent=self.root)
            return
        with tempfile.NamedTemporaryFile(dir=self.cache.name, suffix=".reserve", delete=False) as reserve:
            target = Path(reserve.name).with_suffix(".wav")

        def prepare():
            if kind == "source":
                decode(Path(p.source_file), target)
            else:
                self.render_mix(p, target)
            return target

        def done(path):
            self.previews[key] = path
            self.open_audio(path, kind)

        self.submit("Preparing playback…", prepare, done)

    def open_spectrum(self):
        from .spectrum_ui import SpectrumWindow

        if self.spectrum is None or not self.spectrum.winfo_exists():
            self.spectrum = SpectrumWindow(self)
        self.spectrum.lift()

    def open_mixer(self):
        key = self.clip_selection
        mixer_dialog(self, key[1] - 1 if key and key[0] == "audio" else None)

    def render_mix(self, project, target, *, sample_rate=SAMPLE_RATE):
        if not has_vst(project):
            return render(project, target, sample_rate=sample_rate)
        with tempfile.TemporaryDirectory(prefix="music-tools-vst3-") as staging:
            staged = Path(staging) / "project.json"
            save_project(staged, project, create=True)
            return self.run_cli("render", staged, "--sample-rate", sample_rate, "-o", target, timeout=150)

    def open_audio(self, path, kind, *, display_offset=0):
        loop = self.loop_region if kind == "midi" and self.loop_playback.get() else None
        if kind == "take":
            self.cursor = display_offset
        elif not loop and self.cursor >= wav_duration(path) - .04:
            self.cursor = 0
        self.player.start(path, self.cursor - display_offset, loop=loop, display_offset=display_offset)
        self.active_audio = kind
        self.play_button.configure(text="Ⅱ  Pause mix" if kind == "midi" else "▶  Play mix")
        self.source_button.configure(text="Pause source" if kind == "source" else "Play source")
        self.status.set({"source": "Playing source audio", "midi": "Playing project mix",
                         "take": "Auditioning vocal phrase"}[kind])

    def tick(self):
        if self.active_audio:
            try:
                mode, pos = self.player.state()
                if mode == "playing":
                    self.cursor = pos
                    self.roll.move_cursor(pos, follow=True)
                    self.waveform.move_cursor(pos)
                    self.timeline.cursor(follow=True)
                    self.set_clock(pos)
                else:
                    self.stop(keep_position=self.active_audio == "take")
            except OSError as error:
                self.stop()
                self.status.set(str(error))
        self.root.after(40, self.tick)

    def stop(self, keep_position=False):
        self.player.stop()
        was_playing = self.active_audio
        self.active_audio = None
        self.play_button.configure(text="▶  Play mix")
        self.source_button.configure(text="Play source")
        if not keep_position:
            self.cursor = 0
            self.roll.move_cursor(0)
            self.waveform.move_cursor(0)
            if self.project:
                self.timeline.cursor()
            self.set_clock(0)
        if was_playing and self.project:
            self.status.set("Paused" if keep_position else self.project.review or "Playback stopped")

    def export_midi(self):
        if self.busy or not self.project.notes:
            return
        dest = filedialog.asksaveasfilename(parent=self.root, title="Export MIDI", defaultextension=".mid",
                                            filetypes=[("Standard MIDI", "*.mid")],
                                            initialfile=f"{self.project.title}.mid")
        if dest:
            try:
                write_midi(self.project, Path(dest))
                self.status.set(f"Saved MIDI · {dest}")
            except (OSError, ValueError) as error:
                messagebox.showerror("Could not export MIDI", str(error), parent=self.root)

    def render_dialog(self):
        if self.busy or not (self.project.notes or self.project.audio_tracks):
            return
        dialog = tk.Toplevel(self.root, bg=SURFACE, padx=20, pady=17)
        dialog.title("Render WAV")
        dialog.transient(self.root)
        dialog.resizable(False, False)
        self.label(dialog, "Render WAV", font=("Bahnschrift SemiBold", 22)).pack(fill="x")
        self.label(dialog, "Instrument", fg=MUTED).pack(fill="x", pady=(9, 3))
        paths = {f"{file.parent.name} / {file.stem}": file for file in scan_plugins()}
        selected = tk.StringVar(value="Project instruments")
        ttk.Combobox(dialog, state="readonly", width=36, textvariable=selected,
                     values=[selected.get(), *paths, "Browse for VST3…"]).pack(fill="x")
        state = tk.StringVar()
        self.label(dialog, variable=state, fg=MUTED, wraplength=330).pack(fill="x", pady=(5, 0))
        preset = [None]
        def choose_preset():
            path = filedialog.askopenfilename(parent=dialog, title="Pick a VST3 preset",
                                              filetypes=[("VST3 preset", "*.vstpreset")])
            if path:
                preset[0] = Path(path)
                state.set(f"Preset · {preset[0].name}")

        def export():
            name = selected.get()
            plugin = paths.get(name)
            if name == "Browse for VST3…":
                chosen = filedialog.askopenfilename(parent=dialog, title="Select VST3 instrument",
                                                    filetypes=[("VST3 instrument", "*.vst3")])
                if not chosen:
                    return
                plugin = Path(chosen)
            dest = filedialog.asksaveasfilename(parent=dialog, title="Save audio", defaultextension=".wav",
                                                filetypes=[("Wave audio", "*.wav")],
                                                initialfile=f"{self.project.title}.wav")
            if not dest:
                return
            dialog.destroy()
            project = self.project
            def run():
                if plugin is None:
                    return self.render_mix(project, Path(dest))
                with tempfile.TemporaryDirectory(prefix="music-tools-vst3-") as staging:
                    staged = Path(staging) / "project.json"
                    save_project(staged, project, create=True)
                    args = ["render", staged, "--vst3", plugin, "-o", dest]
                    if preset[0]:
                        args.extend(["--preset", preset[0]])
                    return self.run_cli(*args, timeout=100)
            self.submit("Rendering WAV…", run, lambda _: self.status.set(f"Saved WAV · {dest}"))
        actions = tk.Frame(dialog, bg=SURFACE)
        actions.pack(fill="x", pady=(10, 0))
        self.button(actions, "Load VST3 preset…", choose_preset, compact=True).pack(side="left")
        self.button(actions, "Save WAV…", export, primary=True).pack(side="right")
        dialog.grab_set()

    def run_cli(self, *args, timeout):
        python = Path(sys.executable)
        if sys.platform == "win32" and python.name.lower() == "pythonw.exe":
            python = python.with_name("python.exe")
        result = subprocess.run([str(python), "-X", "utf8", str(ROOT / "music_tools_entry.py"),
                                 *(str(x) for x in args), "--print-json"],
                                capture_output=True, encoding="utf-8", errors="replace",
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0), timeout=timeout)
        try:
            payload = json.loads(result.stdout)
        except ValueError:
            raise RuntimeError(result.stderr.strip() or "The audio worker stopped before returning a result.")
        if result.returncode:
            raise RuntimeError(payload.get("error", "The audio worker failed."))
        return payload

    def submit(self, status, task, done):
        if self.busy:
            return
        self.busy = True
        self.status.set(status)
        def run():
            try:
                self.jobs.put((done, task(), None))
            except Exception as error:
                self.jobs.put((done, None, error))
        threading.Thread(target=run, daemon=True).start()

    def receive(self):
        while not self.background_jobs.empty():
            done, result = self.background_jobs.get_nowait()
            done(result)
        try:
            done, result, error = self.jobs.get_nowait()
        except queue.Empty:
            pass
        else:
            self.busy = False
            if error is None:
                try:
                    done(result)
                except (OSError, ValueError, RuntimeError) as finish_error:
                    error = finish_error
            if error:
                self.status.set(str(error).splitlines()[-1][:220])
                messagebox.showerror("Music Tools", str(error), parent=self.root)
        self.root.after(70, self.receive)

    def close(self):
        if self.busy:
            self.status.set("Wait for the current audio operation to finish.")
            return
        if self.confirm_switch():
            self.stop()
            self.cache.cleanup()
            self.root.destroy()


def configure_windows():
    ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
    ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("MarinoLinic.MusicTools")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--demo", action="store_true")
    parser.add_argument("--projects-dir", type=Path, default=PROJECTS)
    args = parser.parse_args()
    configure_windows()
    root = tk.Tk()
    MusicTools(root, demo_only=args.demo, catalog=args.projects_dir)
    root.mainloop()
