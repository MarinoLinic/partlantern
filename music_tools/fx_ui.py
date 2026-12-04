"""Insert racks and the VST3 parameter editor."""
from dataclasses import replace
from pathlib import Path
import tkinter as tk
from tkinter import filedialog, ttk

from .audio import scan_plugins
from .effects import Effect, PROCESSORS, VST
from .roll import AMBER, INK, LINE, MUTED, PANEL, TEXT


def _dialog(app, parent, title):
    dlg = tk.Toplevel(parent, bg=PANEL, padx=16, pady=14)
    dlg.title(title)
    dlg.transient(parent)
    dlg.resizable(False, False)
    previous = parent.grab_current()
    dlg.grab_set()

    def restore(event):
        if event.widget is dlg and previous and previous.winfo_exists():
            previous.grab_set()

    dlg.bind("<Destroy>", restore)
    dlg.bind("<Escape>", lambda _: dlg.destroy())
    app.label(dlg, title, bg=PANEL, font=("Bahnschrift SemiBold", 20)).pack(fill="x", pady=(0, 10))
    return dlg


def plugin_dialog(app, parent, current, instrument, accept):
    from .studio_ui import number_field

    dlg = _dialog(app, parent, "VST3 instrument" if instrument else "VST3 effect")
    form = tk.Frame(dlg, bg=PANEL)
    form.pack(fill="x")
    path = tk.StringVar(value=current.path if current else "")
    name = tk.StringVar(value=current.plugin_name if current else "")
    preset = tk.StringVar(value=current.preset if current else "")
    app.label(form, "Installed plugins", bg=PANEL, fg=MUTED).grid(row=0, column=0, sticky="w", pady=4)
    installed = {f"{p.stem}  ·  {p.parent.name}": p for p in scan_plugins()}
    chosen = tk.StringVar()
    selector = ttk.Combobox(form, textvariable=chosen, values=list(installed), state="readonly", width=43)
    selector.grid(row=0, column=1, sticky="ew")
    selector.bind("<<ComboboxSelected>>", lambda _: path.set(str(installed[chosen.get()])))
    number_field(app, form, "Plugin path", path, 1, width=44)
    number_field(app, form, "Component name", name, 2, width=44)
    number_field(app, form, "Preset path", preset, 3, width=44)

    def browse():
        found = filedialog.askopenfilename(parent=dlg, title="Select a VST3 plugin",
                                           filetypes=[("Windows VST3", "*.vst3")])
        if found:
            path.set(found)

    def choose_preset():
        found = filedialog.askopenfilename(parent=dlg, title="Select a VST3 preset",
                                           filetypes=[("VST3 preset", "*.vstpreset")])
        if found:
            preset.set(found)

    app.button(form, "Browse…", browse, compact=True).grid(row=1, column=2, padx=(8, 0))
    app.button(form, "Browse…", choose_preset, compact=True).grid(row=3, column=2, padx=(8, 0))
    status = tk.StringVar(value="Enter a component name only for a bundle with several plugins.")
    app.label(dlg, variable=status, bg=PANEL, fg=MUTED, wraplength=560).pack(fill="x", pady=(4, 8))

    knob = tk.StringVar()
    amount = tk.StringVar()
    parameter_row = tk.Frame(dlg, bg=PANEL)
    parameter_row.pack(fill="x", pady=3)
    picker = ttk.Combobox(parameter_row, textvariable=knob, state="readonly", width=34)
    picker.pack(side="left", padx=(0, 8))
    editor = tk.Entry(parameter_row, textvariable=amount, width=8)
    editor.pack(side="left", ipady=4)
    defaults = {}
    settings = dict(current.parameters) if current else {}

    def show_value(_=None):
        key = knob.get()
        amount.set(f"{settings.get(key, defaults[key]):.6g}" if key in defaults else "")

    def set_value():
        key = knob.get()
        if key not in defaults:
            return True
        if not amount.get().strip():
            settings.pop(key, None)
            return True
        try:
            value = float(amount.get())
            if not 0 <= value <= 1:
                raise ValueError
        except ValueError:
            status.set("Enter a parameter value from 0 to 1.")
            return False
        if value != defaults[key] or key in settings:
            settings[key] = value
        return True

    picker.bind("<<ComboboxSelected>>", show_value)
    app.button(parameter_row, "Set value", set_value, compact=True).pack(side="left", padx=(7, 0))
    app.label(dlg, "Plugin parameter values use a 0–1 scale.", bg=PANEL, fg=MUTED).pack(fill="x")

    def read(commit):
        if app.busy or not set_value():
            return
        try:
            spec = VST(path.get().strip(), name.get().strip(), preset.get().strip(), dict(settings))
        except ValueError as error:
            status.set(str(error))
            return
        command = ["plugin-info", spec.path]
        if spec.plugin_name:
            command.extend(("--plugin-name", spec.plugin_name))
        if spec.preset:
            command.extend(("--preset", spec.preset))
        status.set("Checking plugin…")
        read_button.configure(state="disabled")
        use_button.configure(state="disabled")

        def inspect():
            try:
                return app.run_cli(*command, timeout=30), None
            except Exception as error:
                return None, str(error)

        def done(result):
            if not dlg.winfo_exists():
                return
            read_button.configure(state="normal")
            use_button.configure(state="normal")
            data, error = result
            if (path.get().strip(), name.get().strip(), preset.get().strip()) != (spec.path, spec.plugin_name, spec.preset):
                status.set("Plugin selection changed. Check it again.")
                return
            if error:
                status.set(error[:620])
                return
            if not data["instrument" if instrument else "effect"]:
                status.set("Choose a VST3 instrument." if instrument else "Choose a VST3 audio effect.")
                return
            defaults.clear()
            defaults.update((p["key"], p["value"]) for p in data["parameters"])
            if set(spec.parameters) - defaults.keys():
                status.set("Some parameter overrides belong to another plugin. Select the plugin again to reset them.")
                return
            if commit:
                dlg.destroy()
                accept(spec)
                return
            picker.configure(values=list(defaults))
            knob.set(next(iter(defaults), ""))
            show_value()
            status.set(f"{data['name']} · {len(defaults)} parameters")

        app.submit("Checking VST3…", inspect, done)

    def clear_parameters(*_):
        settings.clear()
        defaults.clear()
        picker.configure(values=())
        knob.set("")
        amount.set("")

    path.trace_add("write", clear_parameters)
    name.trace_add("write", clear_parameters)
    preset.trace_add("write", clear_parameters)
    buttons = tk.Frame(dlg, bg=PANEL)
    buttons.pack(fill="x", pady=(12, 0))
    read_button = app.button(buttons, "Read parameters", lambda: read(False))
    read_button.pack(side="left")
    use_button = app.button(buttons, "Use plugin", lambda: read(True), primary=True)
    use_button.pack(side="right")


def rack_dialog(app, parent, title, saved, instrument, allow_instrument, apply):
    from .studio_ui import check, number_field

    dlg = _dialog(app, parent, title)
    slots = list(saved)
    voice = instrument
    picked = None
    edits = {}
    bypass = tk.BooleanVar()
    status = tk.StringVar()
    if allow_instrument:
        row = tk.Frame(dlg, bg=PANEL)
        row.pack(fill="x", pady=(0, 8))
        voice_text = tk.StringVar()

        def set_voice(value):
            nonlocal voice
            voice = value
            label = (value.plugin_name or Path(value.path).stem) if value else "Built-in voice"
            voice_text.set(f"Instrument  ·  {label}")

        set_voice(voice)
        app.label(row, variable=voice_text, bg=PANEL, fg=AMBER, width=37).pack(side="left")
        app.button(row, "VST3 instrument…", lambda: plugin_dialog(app, dlg, voice, True, set_voice),
                   compact=True).pack(side="right")
        app.button(row, "Use built-in", lambda: set_voice(None), compact=True).pack(side="right", padx=6)
    stage = tk.Frame(dlg, bg=PANEL)
    stage.pack(fill="x")
    listing = tk.Listbox(stage, height=10, width=30, bg=INK, fg=TEXT, selectbackground="#304963",
                         selectforeground=TEXT, font=("Segoe UI", 10), exportselection=False, relief="flat")
    listing.pack(side="left", fill="y")
    scroll = ttk.Scrollbar(stage, command=listing.yview)
    scroll.pack(side="left", fill="y")
    listing.configure(yscrollcommand=scroll.set)
    controls = tk.Frame(stage, bg=PANEL, width=340)
    controls.pack(side="left", fill="both", expand=True, padx=(14, 0))

    def store():
        if picked is None:
            return True
        slot = slots[picked]
        try:
            changes = {key: float(value.get()) for key, value in edits.items()}
            if slot.vst:
                slots[picked] = replace(slot, bypass=bypass.get(), tail_seconds=changes["tail_seconds"])
            else:
                slots[picked] = replace(slot, bypass=bypass.get(), settings=changes)
        except ValueError as error:
            status.set(str(error))
            return False
        return True

    def show(index):
        nonlocal picked, edits
        picked = index
        listing.delete(0, tk.END)
        for i, slot in enumerate(slots, 1):
            listing.insert(tk.END, f"  {i:02}   {slot.label}" + ("   ·   Bypassed" if slot.bypass else ""))
        for child in controls.winfo_children():
            child.destroy()
        edits = {}
        status.set("")
        if index is None:
            app.label(controls, "No inserts", bg=PANEL, fg=MUTED, width=29).grid(row=0, column=0, sticky="w")
            return
        listing.selection_set(index)
        listing.see(index)
        slot = slots[index]
        app.label(controls, slot.label, bg=PANEL, fg=AMBER, width=29).grid(row=0, column=0, columnspan=2, sticky="w")
        bypass.set(slot.bypass)
        check(controls, "Bypass", bypass).grid(row=1, column=0, sticky="w")
        if slot.vst:
            edits["tail_seconds"] = tk.StringVar(value=f"{slot.tail_seconds:g}")
            number_field(app, controls, "Tail (s)", edits["tail_seconds"], 2)

            def update(value):
                slots[index] = replace(slots[index], vst=value)
                show(index)

            app.button(controls, "Plugin settings…",
                       lambda: store() and plugin_dialog(app, dlg, slots[index].vst, False, update),
                       compact=True).grid(row=3, column=0, columnspan=2, sticky="w", pady=8)
        else:
            for row, (key, value) in enumerate(slot.values().items(), 2):
                edits[key] = tk.StringVar(value=f"{value:g}")
                number_field(app, controls, PROCESSORS[slot.kind][1][key][0], edits[key], row)

    def selected(_=None):
        choice = listing.curselection()
        if choice and choice[0] != picked:
            if store():
                show(choice[0])
            else:
                listing.selection_clear(0, tk.END)
                listing.selection_set(picked)

    def append(slot):
        slots.append(slot)
        show(len(slots)-1)

    def add(choice):
        if len(slots) >= 16:
            status.set("This rack already has 16 slots.")
        elif store():
            if choice == "VST3 effect…":
                plugin_dialog(app, dlg, None, False, lambda spec: append(Effect("vst3", vst=spec)))
            else:
                append(Effect(next(key for key, (label, _) in PROCESSORS.items() if choice == label)))

    def move(step):
        if picked is not None and 0 <= picked + step < len(slots) and store():
            other = picked + step
            slots[other], slots[picked] = slots[picked], slots[other]
            show(other)

    def remove():
        if picked is not None:
            del slots[picked]
            show(min(picked, len(slots)-1) if slots else None)

    def save():
        if store():
            apply(tuple(slots), voice)
            dlg.destroy()

    picker = tk.StringVar(value="Parametric EQ")
    insert = tk.Frame(dlg, bg=PANEL)
    insert.pack(fill="x", pady=(8, 0))
    ttk.Combobox(insert, textvariable=picker, state="readonly", width=23,
                 values=[*(name for name, _ in PROCESSORS.values()), "VST3 effect…"]).pack(side="left")
    app.button(insert, "Add", lambda: add(picker.get()), compact=True).pack(side="left", padx=5)
    for label, command in (("Up", lambda: move(-1)), ("Down", lambda: move(1)), ("Remove", remove)):
        app.button(insert, label, command, compact=True).pack(side="left", padx=3)
    app.label(dlg, variable=status, bg=PANEL, fg=AMBER, wraplength=480).pack(fill="x", pady=(6, 0))
    footer = tk.Frame(dlg, bg=PANEL)
    footer.pack(fill="x", pady=(8, 0))
    app.button(footer, "Cancel", dlg.destroy).pack(side="left")
    app.button(footer, "Apply rack", save, primary=True).pack(side="right")
    listing.bind("<<ListboxSelect>>", selected)
    show(0 if slots else None)
