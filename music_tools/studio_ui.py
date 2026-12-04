"""Track mixing and microphone recording in the Windows editor."""
from dataclasses import replace
from pathlib import Path
import tkinter as tk
from tkinter import filedialog, messagebox, simpledialog, ttk
from uuid import uuid4

from .arrangement import bar_size, grid_size
from .automation_ui import automation_dialog
from .core import MAX_AUDIO_TRACKS, MAX_SECONDS, Track
from .fx_ui import rack_dialog
from .roll import AMBER, INK, LINE, MUTED, PANEL, TEXT, TRACK_COLORS
from .takes import TakeRecorder, append_passes, append_take, devices, import_take, new_take_path, vocal_melody

VOICES = {"Keys": "keys", "Strings": "strings", "Mallets": "mallet", "Bass": "bass",
          "Strings and keys": "strings_keys", "Strings and mallets": "strings_mallet",
          "Sub bass": "sub", "Glide": "glide"}


def window(app, title):
    dialog = tk.Toplevel(app.root, bg=PANEL, padx=18, pady=14)
    dialog.title(title)
    if app.root.state() == "normal":
        dialog.transient(app.root)
    dialog.resizable(False, False)
    dialog.grab_set()
    dialog.bind("<Escape>", lambda _: dialog.destroy())
    app.label(dialog, title, bg=PANEL, font=("Bahnschrift SemiBold", 22)).pack(fill="x")
    return dialog


def number_field(app, parent, label, variable, row, column=0, width=10):
    app.label(parent, label, bg=PANEL, fg=MUTED).grid(row=row, column=column, sticky="w", padx=(0, 12), pady=5)
    entry = tk.Entry(parent, textvariable=variable, width=width, bg="#22354a", fg=TEXT, insertbackground=TEXT,
                     font=("Consolas", 11), relief="flat", highlightthickness=1, highlightbackground=LINE,
                     highlightcolor=AMBER)
    entry.grid(row=row, column=column+1, sticky="ew", pady=5, ipady=3)
    return entry


def check(parent, name, value, *, bg=PANEL, command=None):
    return tk.Checkbutton(parent, text=name, variable=value, bg=bg, fg=TEXT, activebackground=bg,
                          activeforeground=TEXT, selectcolor=INK, highlightcolor=AMBER, font=("Segoe UI", 10),
                          command=command)


def record_dialog(app):
    if app.busy:
        return
    offset = min(app.project.duration, app.cursor)
    if app.path is None:
        if not messagebox.askyesno("Save project", "Save this project before recording your take?", parent=app.root):
            return
        if not app.save():
            return
        app.seek(offset)
    project = app.project
    if offset >= MAX_SECONDS - .002 and not app.loop_region:
        app.status.set("No room for another take at the current playhead.")
        return
    app.stop(keep_position=True)
    dialog = window(app, "Record voice")
    record_range = tk.StringVar()
    app.label(dialog, variable=record_range, bg=PANEL, fg=AMBER).pack(fill="x", pady=(3, 12))
    form = tk.Frame(dialog, bg=PANEL)
    form.pack(fill="x")
    form.columnconfigure(1, weight=1)
    try:
        hardware = devices()
    except (OSError, RuntimeError) as error:
        dialog.destroy()
        messagebox.showerror("Audio devices", str(error), parent=app.root)
        return
    inputs = {d.label: d for d in hardware if d.inputs and d.rate}
    mic = tk.StringVar(value=app.microphone if app.microphone in inputs else next(iter(inputs), ""))
    output = tk.StringVar()
    channel = tk.StringVar(value="1")
    use_backing = tk.BooleanVar(value=bool(project.notes or project.audio_tracks))
    loop = app.loop_region
    loop_passes = tk.BooleanVar(value=bool(loop and app.loop_playback.get()))
    click = tk.BooleanVar(value=False)
    target = tk.StringVar(value="New vocal track")
    targets = ["New vocal track", *(f"{i}. {track.name}" for i, track in enumerate(project.audio_tracks, 1))]
    passes = tk.StringVar(value="4")
    count_in = tk.StringVar(value="0")
    sample_rate = tk.StringVar()
    fields = []
    for row, label, var, choices in (
        (0, "Microphone", mic, list(inputs)),
        (1, "Input channel", channel, ("1",)),
        (2, "Headphone output", output, ()), (3, "Target", target, targets),
        (4, "Loop passes", passes, ("2", "3", "4", "6", "8", "12", "16")),
        (5, "Count-in (bars)", count_in, ("0", "1", "2")),
    ):
        app.label(form, label, bg=PANEL, fg=MUTED).grid(row=row, column=0, sticky="w", padx=(0, 14), pady=6)
        control = ttk.Combobox(form, textvariable=var, values=choices, state="readonly", width=46)
        control.grid(row=row, column=1, sticky="ew", pady=6)
        fields.append(control)
    app.label(dialog, "", variable=sample_rate, bg=PANEL, fg=MUTED).pack(fill="x")
    backing_check = check(dialog, "Play backing mix while recording", use_backing)
    backing_check.pack(anchor="w", pady=(5, 8))
    if not (project.notes or project.audio_tracks):
        backing_check.configure(state="disabled")
    options = tk.Frame(dialog, bg=PANEL)
    options.pack(fill="x")
    loop_check = check(options, "Record loop", loop_passes, command=lambda: show_range())
    loop_check.pack(side="left")
    check(options, "Metronome while recording", click).pack(side="left", padx=(12, 0))
    if not loop:
        loop_check.configure(state="disabled")

    def show_range():
        if loop and loop_passes.get():
            record_range.set(f"Loop  {loop[0]:.2f}–{loop[1]:.2f} s")
            fields[4].configure(state="readonly")
        else:
            record_range.set(f"Start at {offset:.2f} s")
            fields[4].configure(state="disabled")

    show_range()
    meter = ttk.Progressbar(dialog, maximum=100)
    meter.pack(fill="x")
    status = tk.StringVar(value="Microphone off")
    app.label(dialog, variable=status, bg=PANEL, fg=MUTED, wraplength=490).pack(fill="x", pady=(6, 12))
    buttons = tk.Frame(dialog, bg=PANEL)
    buttons.pack(fill="x")
    recorder = None
    preparing = False
    recording_start = offset
    recording_track = None
    recording_period = 0

    def select_mic(_=None):
        device = inputs.get(mic.get())
        choices = [d.label for d in hardware if device and d.host == device.host and d.outputs >= 2]
        fields[2].configure(values=choices)
        output.set(app.backing_output if app.backing_output in choices else next(iter(choices), ""))
        fields[1].configure(values=list(range(1, device.inputs + 1)) if device else ())
        channel.set("1")
        sample_rate.set(f"{device.rate:,} Hz · Mono take" if device else "No microphone detected")

    def finish():
        nonlocal recorder
        active, recorder = recorder, None
        if active is None:
            return
        try:
            file = new_take_path(app.path.parent)
            duration = active.finish(file)
            if recording_period or recording_track is not None:
                app.project = append_passes(project, file, recording_start, duration,
                                            recording_period or duration, recording_track)
            else:
                name = f"Vocal take {len(project.audio_tracks) + 1}"
                app.project = append_take(project, file, name, recording_start, duration)
        except (OSError, ValueError, RuntimeError) as error:
            status.set(str(error))
            record_button.configure(text="Record", command=start, state="normal")
            cancel.configure(text="Close", state="normal")
            backing_check.configure(state="normal" if project.notes or project.audio_tracks else "disabled")
            for field in fields:
                field.configure(state="readonly")
            loop_check.configure(state="normal" if loop else "disabled")
            show_range()
            return
        dialog.destroy()
        app.changed(app.selected, "Vocal take saved to disk. Ctrl+S saves the layer in this project.")
        track = recording_track + 1 if recording_track is not None else len(app.project.audio_tracks)
        clip = next(iter(app.project.audio_tracks[track - 1].active_clips), None)
        if clip:
            app.select_at("audio", track, clip.start)
            app.open_clip()
        if active.overruns:
            app.status.set("Vocal take saved. The audio device reported a dropout. Review the take before exporting.")

    def close():
        if recorder:
            finish()
        elif not preparing:
            dialog.destroy()

    def tick():
        if recorder:
            meter["value"] = recorder.level * 100
            captured = recorder.frames / recorder.rate
            if recorder.output_frames < recorder.count_in:
                remaining = (recorder.count_in - recorder.output_frames) / recorder.rate
                status.set(f"Count-in   {remaining:.1f} s")
            else:
                prefix = f"Take {int(captured / recording_period) + 1}" if recording_period else "Recording"
                status.set(f"{prefix}   {captured:.1f} s" +
                           ("   ·   Input clipping" if recorder.level >= .99 else ""))
            if recorder.frames >= recorder.limit or not recorder.running:
                finish()
                return
            dialog.after(75, tick)

    def start():
        nonlocal preparing, recording_start, recording_period, recording_track
        device = inputs.get(mic.get())
        if device is None:
            status.set("Choose a microphone.")
            return
        output_device = next((d for d in hardware if d.label == output.get()), None)
        bars = int(count_in.get())
        if (use_backing.get() or bars or click.get()) and output_device is None:
            status.set("Choose a stereo output on the same audio system, or turn off the backing mix.")
            return
        recorded_channel = int(channel.get()) - 1
        recording_track = targets.index(target.get()) - 1
        recording_track = recording_track if recording_track >= 0 else None
        if recording_track is None and len(project.audio_tracks) >= MAX_AUDIO_TRACKS:
            status.set("Select an existing audio track to keep another take.")
            return
        recording_start = loop[0] if loop_passes.get() else offset
        recording_period = (round((loop[1] - loop[0]) * device.rate) / device.rate) if loop_passes.get() else 0
        seconds = (recording_period * int(passes.get())) if recording_period else MAX_SECONDS - recording_start
        if seconds > MAX_SECONDS + 1e-9:
            status.set("Choose fewer passes or a shorter loop. A recording can be up to five minutes.")
            return
        count = int(passes.get()) if recording_period else 1
        if recording_track is not None:
            layer = project.audio_tracks[recording_track]
            if len(layer.takes or layer.active_clips) + count > 128:
                status.set("This track has reached its take limit.")
                return
        app.microphone, app.backing_output = mic.get(), output.get()
        app.input_channel = recorded_channel
        beats, denominator = project.meter or (4, 4)
        take = TakeRecorder(device.rate, seconds, period=recording_period, count_in=bars * bar_size(project),
                            beat=grid_size(project, 1) * 4 / denominator, beats_per_bar=beats, click=click.get())

        def begin(backing_path):
            nonlocal preparing, recorder
            preparing = False
            try:
                take.start(device, recorded_channel, output=output_device, backing_path=backing_path, offset=recording_start)
            except (ValueError, RuntimeError, OSError) as error:
                failed(error)
                return
            recorder = take
            for field in fields:
                field.configure(state="disabled")
            backing_check.configure(state="disabled")
            loop_check.configure(state="disabled")
            record_button.configure(text="Stop and keep take", command=finish, state="normal")
            cancel.configure(state="disabled")
            tick()

        def failed(error):
            nonlocal preparing
            preparing = False
            status.set(f"Could not start recording. {error}")
            record_button.configure(state="normal")
            cancel.configure(state="normal")

        if use_backing.get():
            preparing = True
            record_button.configure(state="disabled")
            cancel.configure(state="disabled")
            status.set("Preparing backing mix · Microphone off")
            folder = Path(app.cache.name)
            dry = folder / f"overdub-{uuid4().hex}.wav"

            def prepare():
                try:
                    app.render_mix(project, dry, sample_rate=device.rate)
                    return dry, None
                except Exception as error:
                    return None, error

            app.submit("Preparing backing mix…", prepare, lambda result: failed(result[1]) if result[1] else begin(result[0]))
        else:
            begin(None)

    cancel = app.button(buttons, "Close", close)
    cancel.pack(side="left")
    record_button = app.button(buttons, "Record", start, primary=True)
    record_button.pack(side="right")
    fields[0].bind("<<ComboboxSelected>>", select_mic)
    select_mic()
    if mic.get() == app.microphone and inputs.get(mic.get()):
        channel.set(str(min(app.input_channel + 1, inputs[mic.get()].inputs)))
    if not inputs:
        record_button.configure(state="disabled")
    dialog.protocol("WM_DELETE_WINDOW", close)
    dialog.bind("<Escape>", lambda _: close())
    dialog.after_idle(fields[0].focus_set)


def mixer_dialog(app, audio_index=None):
    if app.busy:
        return
    app.stop(keep_position=True)
    dialog = window(app, "Track mixer")
    notebook = ttk.Notebook(dialog)
    notebook.pack(fill="both", expand=True, pady=(10, 12))
    tracks = tk.Frame(notebook, bg=PANEL, padx=10, pady=10)
    master = tk.Frame(notebook, bg=PANEL, padx=15, pady=10)
    notebook.add(tracks, text="Layers")
    notebook.add(master, text="Master effects")
    layer_list = tk.Listbox(tracks, width=28, height=12, exportselection=False, bg=INK, fg=TEXT,
                            selectbackground="#304963", selectforeground=TEXT, relief="flat", activestyle="none",
                            font=("Segoe UI", 10), highlightthickness=1, highlightbackground=LINE, highlightcolor=AMBER)
    layer_list.grid(row=0, column=0, sticky="nsew")
    scroll = ttk.Scrollbar(tracks, command=layer_list.yview)
    scroll.grid(row=0, column=1, sticky="ns")
    layer_list.configure(yscrollcommand=scroll.set)
    editor = tk.Frame(tracks, bg=PANEL, padx=13)
    editor.grid(row=0, column=2, sticky="nsew")
    details = tk.StringVar()
    app.label(editor, variable=details, bg=PANEL, fg=AMBER).grid(row=0, column=0, columnspan=2, sticky="w")
    values = {key: tk.StringVar() for key in (
        "name", "gain_db", "pan", "reverb_send", "start", "trim_start", "duration")}
    for row, (key, label) in enumerate((
        ("name", "Name"), ("gain_db", "Gain (dB)"), ("pan", "Pan (L −100 / R +100)"),
        ("reverb_send", "Reverb send (%)"),
    ), start=1):
        number_field(app, editor, label, values[key], row, width=24 if key == "name" else 10)
    mutes = tk.Frame(editor, bg=PANEL)
    mutes.grid(row=5, column=0, columnspan=2, sticky="w")
    mute, solo = tk.BooleanVar(), tk.BooleanVar()
    check(mutes, "Mute", mute).pack(side="left")
    check(mutes, "Solo", solo).pack(side="left", padx=(10, 0))
    audio_fields = tk.Frame(editor, bg=PANEL)
    audio_fields.grid(row=6, column=0, columnspan=2, sticky="ew")
    for row, (key, label) in enumerate((("start", "Timeline start (s)"), ("trim_start", "Trim in (s)"),
                                        ("duration", "Play length (s)"))):
        number_field(app, audio_fields, label, values[key], row)
    voice_fields = tk.Frame(editor, bg=PANEL)
    voice_fields.grid(row=7, column=0, columnspan=2, sticky="ew")
    voice = tk.StringVar()
    app.label(voice_fields, "Instrument voice", bg=PANEL, fg=MUTED).pack(anchor="w")
    ttk.Combobox(voice_fields, textvariable=voice, state="readonly", values=list(VOICES)).pack(fill="x", pady=(3, 8))
    selected = 0

    def active_layer():
        n = len(app.project.tracks)
        return (app.project.tracks, selected) if selected < n else (app.project.audio_tracks, selected - n)

    def show_layer(_=None):
        nonlocal selected
        if layer_list.curselection():
            selected = layer_list.curselection()[0]
        layers, index = active_layer()
        layer = layers[index]
        is_audio = selected >= len(app.project.tracks)
        tail = f"  ·  {len(layer.active_clips)} clips" if is_audio and layer.clips is not None else ""
        details.set(f"{'AUDIO' if is_audio else 'MIDI'}  {index + 1}" + tail)
        values["name"].set(layer.name)
        values["gain_db"].set(f"{layer.mix.gain_db:g}")
        values["pan"].set(f"{layer.mix.pan * 100:g}")
        values["reverb_send"].set(f"{layer.mix.reverb_send * 100:g}")
        mute.set(layer.mix.mute)
        solo.set(layer.mix.solo)
        if is_audio:
            for field in ("start", "trim_start", "duration"):
                values[field].set(f"{getattr(layer, field):.6f}".rstrip("0").rstrip("."))
            if layer.clips is None:
                audio_fields.grid()
            else:
                audio_fields.grid_remove()
            voice_fields.grid_remove()
            midi_button.configure(state="normal" if layer.active_clips else "disabled")
        else:
            voice.set(next(label for label, code in VOICES.items() if code == layer.voice))
            voice_fields.grid()
            audio_fields.grid_remove()
            midi_button.configure(state="disabled")

    def refresh_layer_list(index):
        layer_list.delete(0, tk.END)
        for kind, layers in (("M", app.project.tracks), ("A", app.project.audio_tracks)):
            for i, layer in enumerate(layers, 1):
                tail = "  ·  Mute" if layer.mix.mute else "  ·  Solo" if layer.mix.solo else ""
                layer_list.insert(tk.END, f"  {kind}{i}   {layer.name}{tail}")
        layer_list.selection_set(index)
        layer_list.see(index)
        show_layer()

    def apply_layer():
        layers, index = active_layer()
        original = layers[index]
        try:
            changes = {
                "name": values["name"].get().strip(),
                "mix": replace(original.mix, gain_db=float(values["gain_db"].get()),
                               pan=float(values["pan"].get()) / 100, mute=mute.get(), solo=solo.get(),
                               reverb_send=float(values["reverb_send"].get()) / 100),
            }
            if selected < len(app.project.tracks):
                changes["voice"] = VOICES[voice.get()]
            elif original.clips is None:
                changes.update((field, float(values[field].get())) for field in ("start", "trim_start", "duration"))
            layers[index] = replace(original, **changes)
            app.project.validate()
        except ValueError as error:
            layers[index] = original
            messagebox.showerror("Track mixer", str(error), parent=dialog)
            return
        app.changed(app.selected, "Track mix updated · Ctrl+S to save")
        if selected < len(app.project.tracks):
            app.edit_track = index
        refresh_layer_list(selected)

    def add_track():
        name = simpledialog.askstring("New MIDI layer", "Track name", parent=dialog)
        if not name or not name.strip():
            return
        try:
            app.project.tracks.append(Track(name.strip()))
            app.project.validate()
        except ValueError as error:
            app.project.tracks.pop()
            messagebox.showerror("New MIDI layer", str(error), parent=dialog)
            return
        app.changed(app.selected, "MIDI layer added · Add note uses the new layer")
        app.edit_track = len(app.project.tracks) - 1
        refresh_layer_list(app.edit_track)

    def add_audio():
        if app.path is None:
            messagebox.showinfo("Add audio", "Save this project before adding an audio layer.", parent=dialog)
            return
        file = filedialog.askopenfilename(parent=dialog, title="Add audio layer",
                                          filetypes=[("Audio files", "*.wav *.mp3 *.m4a *.flac *.ogg *.aac")])
        if not file:
            return
        source, project = Path(file), app.project
        folder, start = app.path.parent, min(project.duration, app.cursor)
        dialog.destroy()
        app.submit("Adding audio layer…", lambda: import_take(project, source, folder, start, source.stem),
                   lambda result: update_project(result, "Audio layer added at the playhead · Ctrl+S to save"))

    def update_project(result, message):
        app.project = app.roll.project = result
        app.changed(app.selected, message)

    def convert():
        index = selected - len(app.project.tracks)
        if index < 0:
            return
        project = app.project
        dialog.destroy()
        layer = project.audio_tracks[index]
        if layer.clips is not None or layer.takes:
            app.select_at("audio", index + 1, layer.active_clips[0].start)
            app.open_clip()
            app.status.set("Select the phrase to convert in the waveform editor.")
            return
        app.submit("Converting vocal take to MIDI…", lambda: vocal_melody(project, index),
                   lambda result: update_project(result, "MIDI melody added muted. Use the mixer to audition it."))

    def layer_rack():
        layers, index = active_layer()
        layer = layers[index]
        midi = layers is app.project.tracks

        def save(slots, instrument):
            options = {"instrument": instrument} if midi else {}
            layers[index] = replace(layer, mix=replace(layer.mix, effects=slots), **options)
            app.changed(app.selected, "Layer rack updated · Ctrl+S to save")
            refresh_layer_list(selected)

        rack_dialog(app, dialog, f"{layer.name} · Effects", layer.mix.effects,
                    layer.instrument if midi else None, midi, save)

    actions = tk.Frame(tracks, bg=PANEL)
    actions.grid(row=1, column=0, columnspan=3, sticky="ew", pady=(12, 0))
    app.button(actions, "Add MIDI layer", add_track, compact=True).pack(side="left")
    app.button(actions, "Add audio…", add_audio, compact=True).pack(side="left", padx=5)
    midi_button = app.button(actions, "Vocal to MIDI", convert, compact=True)
    midi_button.pack(side="left")
    app.button(actions, "Apply layer", apply_layer, primary=True, compact=True).pack(side="right")
    app.button(actions, "Effects…", layer_rack, compact=True).pack(side="right", padx=5)
    app.button(actions, "Automation…", lambda: automation_dialog(
        app, dialog, "midi" if selected < len(app.project.tracks) else "audio", active_layer()[1] + 1),
        compact=True).pack(side="right")
    layer_list.bind("<<ListboxSelect>>", show_layer)

    master_controls = (
        ("gain_db", "Master gain (dB)", 1), ("reverb", "Reverb mix (%)", 100),
        ("room_size", "Room size (%)", 100), ("damping", "Damping (%)", 100),
        ("width", "Stereo width (%)", 100), ("delay", "Delay mix (%)", 100),
        ("delay_ms", "Delay time (ms)", 1), ("feedback", "Feedback (%)", 100),
        ("reverb_return_db", "Shared return (dB)", 1),
    )
    master_values = {}
    for i, (key, label, multiplier) in enumerate(master_controls):
        variable = tk.StringVar(value=f"{getattr(app.project.master, key) * multiplier:g}")
        column, row = divmod(i, 5)
        number_field(app, master, label, variable, row, column * 3)
        master_values[key] = (variable, multiplier)
    master.grid_columnconfigure(2, minsize=26)
    app.label(master, "Room size, damping, and width also shape the shared return.", bg=PANEL, fg=MUTED
              ).grid(row=5, column=0, columnspan=5, sticky="w", pady=(12, 6))

    def apply_master():
        try:
            values = {key: float(v.get()) / mult for key, (v, mult) in master_values.items()}
            app.project.master = replace(app.project.master, **values)
        except ValueError as error:
            messagebox.showerror("Master effects", str(error), parent=dialog)
            return
        app.changed(app.selected, "Master effects updated · Ctrl+S to save")

    def master_rack():
        def save(slots, _):
            app.project.master = replace(app.project.master, effects=slots)
            app.changed(app.selected, "Master rack updated · Ctrl+S to save")

        rack_dialog(app, dialog, "Master insert rack", app.project.master.effects, None, False, save)

    app.button(master, "Apply master", apply_master, primary=True).grid(row=6, column=3, columnspan=2, sticky="e")
    app.button(master, "Insert rack…", master_rack).grid(row=6, column=0, columnspan=2, sticky="w")
    footer = tk.Frame(dialog, bg=PANEL)
    footer.pack(fill="x")
    app.button(footer, "Close", dialog.destroy).pack(side="right")
    refresh_layer_list(app.edit_track if audio_index is None else len(app.project.tracks) + audio_index)
    dialog.after_idle(layer_list.focus_set)
