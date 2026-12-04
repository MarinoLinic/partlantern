"""Draw and edit a track's mixer envelopes."""
import tkinter as tk
from tkinter import ttk

from .arrangement import edit
from .mix import AUTOMATION
from .roll import AMBER, INK, LINE, MUTED, PANEL, TEXT

LABELS = {"Volume (dB)": "gain_db", "Pan (%)": "pan", "Reverb send (%)": "reverb_send"}


def automation_dialog(app, parent, kind, track):
    layer = (app.project.tracks if kind == "midi" else app.project.audio_tracks)[track - 1]
    curves = {key: list(points) for key, points in layer.mix.automation.items()}
    span = min(300., max(4., app.project.duration, *(t for points in curves.values() for t, _ in points)))
    dialog = tk.Toplevel(parent, bg=PANEL, padx=16, pady=14)
    dialog.title("Track automation")
    dialog.transient(parent)
    dialog.grab_set()
    dialog.bind("<Escape>", lambda _: close())
    app.label(dialog, f"{layer.name}  ·  Automation", bg=PANEL, font=("Bahnschrift SemiBold", 21)).pack(fill="x")
    controls = tk.Frame(dialog, bg=PANEL)
    controls.pack(fill="x", pady=(8, 6))
    selection = tk.StringVar(value=next(iter(LABELS)))
    picker = ttk.Combobox(controls, textvariable=selection, values=list(LABELS), state="readonly", width=19)
    picker.pack(side="left")
    app.label(controls, "Click to add, drag to move, right-click to remove.", bg=PANEL, fg=MUTED).pack(
        side="left", padx=9)
    c = tk.Canvas(dialog, bg=INK, width=650, height=210, highlightthickness=0)
    c.pack(fill="both", expand=True)
    exact = tk.Frame(dialog, bg=PANEL)
    exact.pack(fill="x", pady=(7, 0))
    seconds, value = tk.StringVar(value=f"{app.cursor:.4g}"), tk.StringVar()
    for title, variable in (("Time (s)", seconds), ("Value", value)):
        app.label(exact, title, bg=PANEL, fg=MUTED).pack(side="left", padx=(0, 4))
        ttk.Entry(exact, width=9, textvariable=variable).pack(side="left", padx=(0, 10))
    app.button(exact, "Set point", lambda: set_point(), compact=True).pack(side="left")
    message = tk.StringVar()
    app.label(dialog, variable=message, bg=PANEL, fg=MUTED).pack(fill="x", pady=(6, 0))
    actions = tk.Frame(dialog, bg=PANEL)
    actions.pack(fill="x", pady=(5, 0))
    app.button(actions, "Clear curve", lambda: clear(), compact=True).pack(side="left")
    app.button(actions, "Close", lambda: close(), compact=True).pack(side="left", padx=6)
    app.button(actions, "Apply automation", lambda: apply(), primary=True, compact=True).pack(side="right")
    drag = None

    def parameter():
        return LABELS[selection.get()]

    def coord(t, v):
        low, high = AUTOMATION[parameter()]
        w, h = max(1, c.winfo_width() - 68), max(1, c.winfo_height() - 35)
        return 53 + t / span * w, 10 + (high - v) / (high - low) * h

    def point(x, y):
        low, high = AUTOMATION[parameter()]
        w, h = max(1, c.winfo_width() - 68), max(1, c.winfo_height() - 35)
        time = round(min(span, max(0, (x - 53) / w * span)), 4)
        return time, round(max(low, min(high, high - (y - 10) / h * (high - low))), 3)

    def draw(_=None):
        c.delete("all")
        key = parameter()
        low, high = AUTOMATION[key]
        mult = 1 if key == "gain_db" else 100
        for i in range(5):
            amount = high - i / 4 * (high - low)
            x, y = coord(0, amount)
            c.create_text(45, y, text=f"{amount * mult:g}", fill=MUTED, anchor="e", font=("Consolas", 9))
            c.create_line(x, y, coord(span, amount)[0], y, fill=LINE)
            x, y = coord(span * i / 4, low)
            c.create_line(x, 10, x, y, fill=LINE)
            c.create_text(x, y + 12, text=f"{span * i / 4:.2g}s", fill=MUTED, font=("Consolas", 9))
        points = curves.get(key, [])
        base = getattr(layer.mix, key)
        joined = ([(0, base)] if not points or points[0][0] else []) + points
        joined.append((span, joined[-1][1]))
        c.create_line([coord(t, v) for t, v in joined], fill=AMBER, width=2)
        for t, v in points:
            x, y = coord(t, v)
            c.create_oval(x-4, y-4, x+4, y+4, fill=AMBER, outline=TEXT)

    def select(_=None):
        key = parameter()
        value.set(f"{getattr(layer.mix, key) * (1 if key == 'gain_db' else 100):g}")
        draw()

    def near(event):
        points = curves.get(parameter(), [])
        return next((i for i, (t, v) in enumerate(points) if (
            (event.x - coord(t, v)[0]) ** 2 + (event.y - coord(t, v)[1]) ** 2 < 100)), None)

    def write(item, index=None):
        points = curves.setdefault(parameter(), [])
        if index is not None:
            points.pop(index)
        points[:] = sorted([p for p in points if p[0] != item[0]] + [item])
        draw()

    def press(event):
        nonlocal drag
        index = near(event)
        points = curves.get(parameter(), [])
        drag = points[index] if index is not None else point(event.x, event.y)
        write(drag, index)

    def motion(event):
        nonlocal drag
        points = curves.get(parameter(), [])
        if drag in points:
            index = points.index(drag)
            drag = point(event.x, event.y)
            write(drag, index)

    def remove(event):
        index = near(event)
        if index is not None:
            curves[parameter()].pop(index)
            draw()

    def set_point():
        try:
            key = parameter()
            time, amount = float(seconds.get()), float(value.get()) / (1 if key == "gain_db" else 100)
            low, high = AUTOMATION[key]
            if not (0 <= time <= span and low <= amount <= high):
                raise ValueError()
            write((time, amount))
            message.set("")
        except ValueError:
            message.set("Choose a time and value within the graph.")

    def clear():
        curves[parameter()] = []
        draw()

    def close():
        dialog.destroy()
        parent.grab_set()

    def apply():
        try:
            updated = app.project
            for key, points in curves.items():
                updated = edit(updated, "automation", kind=kind, track=track, parameter=key, points=points)
        except ValueError as error:
            message.set(str(error))
            return
        app.project = updated
        app.changed(app.selected, "Track automation updated · Ctrl+S to save")
        close()

    c.bind("<Configure>", draw)
    c.bind("<Button-1>", press)
    c.bind("<B1-Motion>", motion)
    c.bind("<Button-3>", remove)
    picker.bind("<<ComboboxSelected>>", select)
    dialog.protocol("WM_DELETE_WINDOW", close)
    select()
