"""Clip arrangement and clip-level waveform editing."""
import math
import subprocess
import tkinter as tk
from tkinter import ttk

from .arrangement import audio_slice, bar_size, grid_size, midi_regions
from .core import MAX_SECONDS
from .roll import AMBER, INK, LINE, MUTED, PANEL, TEXT, TRACK_COLORS


class Arrangement(tk.Frame):
    LABEL = 145
    RULER = 29
    ROW = 40

    def __init__(self, parent, app):
        super().__init__(parent, bg=INK)
        self.app = app
        self.selected = None
        self.regions = {}
        self.zoom = 1
        self.left = 0
        self.span = 8
        self.width = 1
        self.drag = None
        self.loop_drag = None
        self.canvas = tk.Canvas(self, bg=INK, highlightthickness=0, takefocus=True)
        self.horizontal = ttk.Scrollbar(self, orient="horizontal", command=self.scroll)
        self.vertical = ttk.Scrollbar(self, orient="vertical", command=self.canvas.yview)
        self.horizontal.pack(side="bottom", fill="x")
        self.vertical.pack(side="right", fill="y")
        self.canvas.pack(fill="both", expand=True)
        self.canvas.configure(yscrollcommand=self.vertical.set)
        for event, action in (
            ("<Configure>", lambda _: self.draw()), ("<Button-1>", self.press),
            ("<Double-Button-1>", self.open), ("<B1-Motion>", self.motion),
            ("<ButtonRelease-1>", self.release), ("<Button-3>", self.menu),
            ("<MouseWheel>", self.wheel), ("<Return>", lambda _: self.app.open_clip()),
        ):
            self.canvas.bind(event, action)

    def bounds(self):
        project = self.app.project
        loop = self.app.loop_region
        return min(MAX_SECONDS, max(8., project.duration + 2, loop[1] if loop else 0))

    def x(self, time):
        return self.LABEL + (time - self.left) * self.width / self.span

    def time(self, x):
        return min(MAX_SECONDS, max(0, self.left + (x - self.LABEL) * self.span / self.width))

    def scroll(self, mode, value, unit=None):
        total = self.bounds()
        position = float(value) * total if mode == "moveto" else self.left + float(value) * self.span * (
            .8 if unit == "pages" else .12)
        self.left = max(0, min(position, total - self.span))
        self.draw()

    def change_zoom(self, value):
        focus = (self.left + self.span / 2) if self.zoom > 1 else self.app.cursor
        self.zoom = max(1, min(32, value))
        self.left = max(0, focus - self.bounds() / self.zoom / 2)
        self.draw()

    def wheel(self, event):
        if event.state & 1:
            self.scroll("scroll", -event.delta / 120, "units")
        else:
            self.canvas.yview_scroll(int(-event.delta / 120), "units")
        return "break"

    def draw(self):
        p = self.app.project
        if p is None:
            return
        c = self.canvas
        c.delete("all")
        width = c.winfo_width()
        self.width = max(1, width - self.LABEL)
        total = self.bounds()
        self.span = total / self.zoom
        self.left = max(0, min(self.left, total - self.span))
        self.horizontal.set(self.left / total, (self.left + self.span) / total)
        tracks = [*p.tracks, *p.audio_tracks]
        height = max(c.winfo_height(), self.RULER + len(tracks) * self.ROW)
        c.configure(scrollregion=(0, 0, width, height), yscrollincrement=self.ROW)
        c.create_rectangle(0, 0, width, self.RULER, fill=PANEL, outline="")
        numerator, denominator = p.meter or (4, 4)
        c.create_text(12, self.RULER / 2, text=f"{p.tempo:g} BPM", fill=MUTED, anchor="w", font=("Consolas", 9))
        c.create_text(self.LABEL - 12, self.RULER / 2, text=f"{numerator}/{denominator}",
                      fill=MUTED, anchor="e", font=("Consolas", 9))
        for index, track in enumerate(tracks):
            top = self.RULER + index * self.ROW
            kind, layer = ("midi", index + 1) if index < len(p.tracks) else ("audio", index - len(p.tracks) + 1)
            color = TRACK_COLORS[index % len(TRACK_COLORS)]
            c.create_rectangle(0, top, width, top + self.ROW, fill=PANEL if index % 2 else "#142437", outline=LINE)
            c.create_rectangle(0, top + 1, 3, top + self.ROW - 1, fill=color, outline="")
            c.create_text(12, top + 11, text=f"{kind.upper()} {layer}" + ("  ·  Muted" if track.mix.mute else ""),
                          anchor="w", fill=color, font=("Consolas", 8))
            name = track.name
            c.create_text(12, top + 25, text=name[:18] + ("…" if len(name) > 18 else ""), fill=TEXT,
                          anchor="w", font=("Segoe UI Semibold", 10))
        bar = max(.002, bar_size(p))
        step = bar * max(1, math.ceil(self.span * 65 / self.width / bar))
        if self.app.loop_region:
            start, stop = self.app.loop_region
            if stop >= self.left and start <= self.left + self.span:
                x0, x1 = max(self.LABEL, self.x(start)), min(width, self.x(stop))
                c.create_rectangle(x0, 0, x1, self.RULER, fill="#665338", outline=AMBER)
                for x in (x0, x1):
                    c.create_line(x, self.RULER, x, height, fill="#6a5940", dash=(3, 4))
        beat = grid_size(p, 1)
        if self.width * beat / self.span >= 18:
            for i in range(math.ceil(self.left / beat), math.floor((self.left + self.span) / beat) + 1):
                x = self.x(i * beat)
                c.create_line(x, self.RULER, x, height, fill="#25374b")
        for i in range(math.ceil(self.left / step), math.floor((self.left + self.span) / step) + 1):
            x = self.x(i * step)
            c.create_line(x, 0, x, height, fill=LINE)
            c.create_text(x + 5, self.RULER / 2, anchor="w", text=f"{round(i * step / bar) + 1}",
                          fill=TEXT, font=("Consolas", 10))

        self.regions = {("midi", clip.track + 1, i): clip for i, clip in enumerate(midi_regions(p), 1)}
        self.regions.update({("audio", layer, index): clip for layer, track in enumerate(p.audio_tracks, 1)
                             for index, clip in enumerate(track.active_clips, 1)})
        self.regions.update({("audio", layer, 0): track.takes[0] for layer, track in enumerate(p.audio_tracks, 1)
                             if track.takes and not track.active_clips})
        for key, clip in self.regions.items():
            kind, layer, _ = key
            index = layer - 1 + (len(p.tracks) if kind == "audio" else 0)
            x0, x1 = max(self.LABEL, self.x(clip.start)), min(width, self.x(clip.end))
            if x1 <= x0:
                continue
            x1 = max(x0 + 3, x1)
            top = self.RULER + index * self.ROW
            selected = key == self.selected
            color = TRACK_COLORS[index % len(TRACK_COLORS)]
            tag = f"clip:{kind}:{layer}:{key[2]}"
            c.create_rectangle(x0, top + 5, x1, top + self.ROW - 5, fill=color,
                               outline="#fff7e5" if selected else "#102031", width=2, tags=tag)
            name = (clip.name or p.tracks[layer - 1].name) if kind == "midi" else (
                p.audio_tracks[layer - 1].name if key[2] else f"{len(p.audio_tracks[layer - 1].takes)} takes")
            if not key[2]:
                c.itemconfigure(tag, fill="#223b52", outline=color, dash=(4, 3))
            max_chars = int((x1 - x0 - 12) / 7)
            if max_chars >= 3:
                c.create_text(x0 + 7, top + self.ROW / 2, anchor="w", fill=INK if key[2] else TEXT, tags=tag,
                              text=name if len(name) <= max_chars else name[:max_chars - 1] + "…",
                              font=("Segoe UI Semibold", 10))
        c.create_line(self.LABEL, 0, self.LABEL, height, fill=LINE)
        if not self.regions:
            c.create_text(self.LABEL + self.width / 2, self.RULER + self.ROW + 34,
                          text="Double-click a MIDI lane to create a clip. Use Record or Add audio for a vocal track.",
                          fill=MUTED, font=("Segoe UI", 10))
        self.cursor()

    def cursor(self, follow=False):
        time = self.app.cursor
        if follow and self.zoom > 1 and not self.left <= time <= self.left + self.span:
            self.left = max(0, time - self.span * .1)
            self.draw()
            return
        self.canvas.delete("playhead")
        if self.left <= time <= self.left + self.span:
            x = self.x(time)
            height = max(self.canvas.winfo_height(), self.RULER + self.ROW * (
                len(self.app.project.tracks) + len(self.app.project.audio_tracks)))
            self.canvas.create_line(x, 0, x, height, fill=AMBER, width=2, tags="playhead")

    def hit(self, event):
        y = self.canvas.canvasy(event.y)
        for item in reversed(self.canvas.find_overlapping(event.x, y, event.x, y)):
            for tag in self.canvas.gettags(item):
                if tag.startswith("clip:"):
                    _, kind, layer, index = tag.split(":")
                    return kind, int(layer), int(index)
        return None

    def press(self, event):
        self.canvas.focus_set()
        key = self.hit(event)
        if self.canvas.canvasy(event.y) < self.RULER and event.x >= self.LABEL and event.state & 1:
            self.loop_drag = event.x
            return
        if key:
            self.app.choose_clip(key)
            self.drag = key, event.x
        elif event.x >= self.LABEL:
            self.app.seek(self.app.snap(self.time(event.x)))

    def motion(self, event):
        if self.loop_drag is not None:
            self.canvas.delete("drag")
            left, right = sorted((self.loop_drag, max(self.LABEL, event.x)))
            self.canvas.create_rectangle(left, 0, right, self.RULER, fill="#665338", outline=AMBER, tags="drag")
            return
        if not self.drag or abs(event.x - self.drag[1]) < 5:
            return
        key, x = self.drag
        if key not in self.regions:
            return
        clip = self.regions[key]
        start = self.app.snap(clip.start + self.time(event.x) - self.time(x))
        self.canvas.delete("drag")
        y = self.canvas.canvasy(event.y)
        self.canvas.create_rectangle(max(self.LABEL, self.x(start)), y - 10,
                                     max(self.LABEL, self.x(start + clip.end - clip.start)), y + 10,
                                     outline=AMBER, width=2, tags="drag")

    def release(self, event):
        drag, self.drag = self.drag, None
        self.canvas.delete("drag")
        if self.loop_drag is not None:
            left, right = sorted((self.loop_drag, event.x))
            self.loop_drag = None
            self.app.apply_loop(self.app.snap(self.time(left)), self.app.snap(self.time(right)))
            return
        if drag and drag[0] in self.regions and abs(event.x - drag[1]) >= 5:
            clip = self.regions[drag[0]]
            position = self.app.snap(clip.start + self.time(event.x) - self.time(drag[1]))
            self.app.clip_action("move", position)

    def open(self, event):
        self.drag = None
        key = self.hit(event)
        if key:
            self.app.choose_clip(key)
            self.app.open_clip()
        elif event.x >= self.LABEL:
            row = int((self.canvas.canvasy(event.y) - self.RULER) // self.ROW)
            if 0 <= row < len(self.app.project.tracks):
                self.app.create_clip(row + 1, self.app.snap(self.time(event.x)))

    def menu(self, event):
        key = self.hit(event)
        if key:
            self.app.choose_clip(key)
            self.app.clip_menu.tk_popup(event.x_root, event.y_root)


class Waveform(tk.Frame):
    """Draw the real source waveform and select a timeline phrase."""

    def __init__(self, parent, app):
        super().__init__(parent, bg=PANEL)
        self.app = app
        self.source = None
        self.peaks = {}
        self.pending = set()
        self.clip = None
        self.canvas = tk.Canvas(self, bg=INK, highlightthickness=0, height=92, takefocus=True)
        self.canvas.pack(fill="both", expand=True)
        self.start, self.end = tk.StringVar(), tk.StringVar()
        self.canvas.bind("<Configure>", lambda _: self.draw())
        self.canvas.bind("<Button-1>", self.anchor)
        self.canvas.bind("<B1-Motion>", self.range)
        self.canvas.bind("<ButtonRelease-1>", self.range)
        self.origin = None
        self.cursor = 0.

    def show(self, clip):
        source = (clip.file, clip.trim_start, clip.duration)
        if source != self.source or clip != self.clip:
            self.start.set(f"{clip.start:.6f}".rstrip("0").rstrip("."))
            self.end.set(f"{clip.end:.6f}".rstrip("0").rstrip("."))
        self.clip = clip
        self.source = source
        if source not in self.peaks and source not in self.pending:
            self.pending.add(source)
            def read():
                import numpy as np

                from .audio import _audio_layer

                try:
                    data = _audio_layer(clip, 8000)
                    chunk = max(1, math.ceil(data.shape[1] / 650))
                    return list(zip(np.minimum.reduceat(data.min(axis=0), np.arange(0, data.shape[1], chunk)),
                                    np.maximum.reduceat(data.max(axis=0), np.arange(0, data.shape[1], chunk))))
                except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
                    return str(error)

            def show(result):
                self.pending.discard(source)
                if len(self.peaks) >= 32:
                    self.peaks.pop(next(iter(self.peaks)))
                self.peaks[source] = result
                self.draw()

            self.app.background(read, show)
        self.draw()

    def choose_range(self):
        start, end = float(self.start.get()), float(self.end.get())
        start = self.clip.start if abs(start - self.clip.start) < 1e-6 else start
        end = self.clip.end if abs(end - self.clip.end) < 1e-6 else end
        if not self.clip.start <= start <= end - .002 or end > self.clip.end:
            raise ValueError("Select a phrase within the waveform.")
        return start, end

    def phrase(self):
        return audio_slice(self.clip, *self.choose_range())

    def draw(self):
        c = self.canvas
        c.delete("all")
        if self.clip is None:
            return
        width = max(1, c.winfo_width())
        height = c.winfo_height()
        middle = height / 2
        result = self.peaks.get(self.source)
        if isinstance(result, list):
            try:
                start, end = self.choose_range()
            except ValueError:
                start = end = self.clip.start
            x0, x1 = ((t - self.clip.start) / self.clip.duration * width for t in (start, end))
            c.create_rectangle(x0, 0, x1, height, fill="#21384a", outline="")
            c.create_line(0, middle, width, middle, fill=LINE)
            for i, (low, high) in enumerate(result):
                x = width * (i + .5) / max(1, len(result))
                c.create_line(x, middle * (1 - high), x, middle * (1 - low), fill="#77d9ce")
        else:
            c.create_text(width / 2, middle, text="Reading waveform…" if result is None else "Waveform unavailable",
                          fill=MUTED, font=("Segoe UI", 10))
        self.move_cursor(self.cursor)

    def move_cursor(self, seconds):
        self.cursor = seconds
        self.canvas.delete("wave-cursor")
        if self.clip and self.clip.start <= seconds <= self.clip.end:
            x = (seconds - self.clip.start) / self.clip.duration * self.canvas.winfo_width()
            self.canvas.create_line(x, 0, x, self.canvas.winfo_height(), fill=AMBER, width=2, tags="wave-cursor")

    def time(self, x):
        return self.clip.start + max(0, min(1, x / max(1, self.canvas.winfo_width()))) * self.clip.duration

    def anchor(self, event):
        self.canvas.focus_set()
        self.origin = self.time(event.x) if self.clip else None

    def range(self, event):
        if self.origin is None:
            return
        time = self.time(event.x)
        if abs(time - self.origin) >= .002:
            start, stop = sorted((time, self.origin))
            self.start.set(f"{start:.6f}")
            self.end.set(f"{stop:.6f}")
            self.draw()
        elif event.type == tk.EventType.ButtonRelease:
            self.app.seek(time)
