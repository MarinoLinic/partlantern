"""Piano-roll widget. The note model and time coordinates are shared with the editor."""
from __future__ import annotations

import math
import tkinter as tk
from tkinter import font as tkfont, ttk

from .core import pitch_name
from .expression import offset_at

INK = "#09121e"
PANEL = "#122032"
LINE = "#2a3a50"
TEXT = "#f5efe0"
MUTED = "#adc0cf"
AMBER = "#f3bd74"
TRACK_COLORS = ("#77d9ce", "#f3bd74", "#d9a8cf", "#8ab9eb", "#c9d482", "#edab91")


class PianoRoll(ttk.Frame):
    KEY_WIDTH = 65
    HEADER = 35

    def __init__(self, parent, app):
        super().__init__(parent, style="Roll.TFrame")
        self.canvas = tk.Canvas(self, bg=INK, highlightthickness=0, takefocus=True, height=100)
        self.scroll = ttk.Scrollbar(self, orient="horizontal", command=self.move)
        self.canvas.pack(fill="both", expand=True)
        self.scroll.pack(fill="x")
        self.canvas.bind("<Configure>", lambda _: self.draw())
        self.canvas.bind("<Button-1>", self.click)
        self.canvas.bind("<Double-Button-1>", self.insert)
        self.canvas.bind("<B1-Motion>", self.motion)
        self.canvas.bind("<ButtonRelease-1>", self.release)
        self.canvas.bind("<Shift-MouseWheel>", self.wheel)
        self.canvas.bind("<Control-a>", lambda _: self.app.select_all_notes())
        self.canvas.bind("<Insert>", lambda _: self.app.add_note_at_playhead())
        self.app = app
        self.project = None
        self.clip = None
        self.drag = None
        self.low, self.high, self.row = 48, 72, 1
        self.selected = set()
        self.cursor = 0.0
        self.left = 0.0
        self.zoom = 1
        self.span = 8
        self.width = 1

    def change_zoom(self, value):
        self.zoom = max(1, min(8, value))
        self.draw()

    def show(self, clip):
        if self.clip != clip:
            self.clip = clip
            self.zoom = 1
            self.left = clip.start if clip else 0
        self.draw()

    @property
    def origin(self):
        return self.clip.start if self.clip else 0

    @property
    def total_span(self):
        if self.clip:
            return self.clip.end - self.clip.start
        return max(4.0, self.project.duration) if self.project else 8

    def move(self, action, amount, mode=None):
        if action == "moveto":
            position = self.origin + float(amount) * self.total_span
        else:
            position = self.left + float(amount) * self.span * (.85 if mode == "pages" else .12)
        self.left = max(self.origin, min(position, self.origin + self.total_span - self.span))
        self.draw()

    def wheel(self, event):
        self.move("scroll", -event.delta / 120, "units")
        return "break"

    def x(self, seconds):
        return self.KEY_WIDTH + (seconds - self.left) * self.width / self.span

    def move_cursor(self, seconds, *, follow=False):
        self.cursor = seconds
        if (follow and self.zoom > 1 and self.origin <= seconds <= self.origin + self.total_span
                and not self.left <= seconds <= self.left + self.span):
            self.left = min(max(self.origin, seconds - .04 * self.span), self.origin + self.total_span - self.span)
            self.draw()
        else:
            self.draw_cursor()

    def draw_cursor(self):
        c = self.canvas
        c.delete("playhead")
        if not self.project or not self.left <= self.cursor <= self.left + self.span:
            return
        x = self.x(self.cursor)
        c.create_line(x, self.HEADER - 8, x, c.winfo_height(), fill=AMBER, width=2, tags="playhead")
        c.create_polygon(x - 5, 20, x + 5, 20, x, 28, fill=AMBER, tags="playhead")

    def draw(self):
        c = self.canvas
        c.delete("all")
        width, height = c.winfo_width(), c.winfo_height()
        self.width = max(1, width - self.KEY_WIDTH)
        self.span = self.total_span / self.zoom
        self.left = max(self.origin, min(self.left, self.origin + self.total_span - self.span))
        self.scroll.set((self.left - self.origin) / self.total_span, (self.left - self.origin + self.span) / self.total_span)
        if not self.project or not self.clip:
            return

        from .arrangement import bar_size, clip_notes, grid_size

        notes = clip_notes(self.project, self.clip)
        pitches = [n.pitch for _, n in notes] + [n.pitch+p for _, n in notes for _, p in n.bends] or [48, 72]
        base_low = max(0, math.floor(min(pitches)) - 4)
        base_high = min(127, math.ceil(max(pitches)) + 4)
        shift = max(-base_low, min(self.app.pitch_scroll, 127 - base_high))
        low, high = self.low, self.high = base_low + shift, base_high + shift
        row = self.row = max(1, (height - self.HEADER) / (high - low + 1))
        c.create_rectangle(0, 0, width, self.HEADER, fill=PANEL, outline="")
        for pitch in range(low, high + 1):
            top = self.HEADER + (high - pitch) * row
            black = pitch % 12 in {1, 3, 6, 8, 10}
            c.create_rectangle(self.KEY_WIDTH, top, width, top + row,
                               fill="#102034" if black else "#15263a", outline="")
            c.create_line(0, top, width, top, fill=LINE if pitch % 12 == 0 else "#203247")
            if not black:
                c.create_rectangle(0, top + 1, self.KEY_WIDTH - 1, top + row, fill="#dbd4bf", outline="")
            else:
                c.create_rectangle(0, top + 1, self.KEY_WIDTH - 1, top + row, fill="#a09f97", outline="")
                c.create_rectangle(0, top - 1, self.KEY_WIDTH - 21, top + row + 1,
                                   fill="#1c2b3b", outline="#081321")
            if pitch % 12 == 0 and row >= 6:
                c.create_text(self.KEY_WIDTH - 8, top + row * .5, text=pitch_name(pitch), anchor="e",
                              fill="#172534", font=("Consolas", 9, "bold"))
        c.create_rectangle(0, 0, self.KEY_WIDTH - 1, self.HEADER, fill=PANEL, outline="")
        c.create_text(14, 10, anchor="w", text="PIANO", fill=MUTED, font=("Segoe UI Semibold", 8))
        grid = grid_size(self.project, self.app.grid.get() or 4)
        if self.width * grid / self.span >= 8:
            for i in range(math.ceil(self.left / grid), math.floor((self.left + self.span) / grid) + 1):
                x = self.x(i * grid)
                c.create_line(x, self.HEADER, x, height, fill="#22394c")
        bar = max(.002, bar_size(self.project))
        step = bar * max(1, math.ceil(self.span * 65 / self.width / bar))
        first = math.ceil(self.left / step)
        for index in range(first, math.ceil((self.left + self.span) / step)):
            seconds = index * step
            x = self.x(seconds)
            c.create_line(x, 19, x, height, fill=LINE)
            c.create_text(x + 5, 10, text=f"{round(seconds / bar) + 1}", anchor="w", fill=MUTED,
                          font=("Consolas", 9))
        chords = sorted(self.project.chords,key=lambda chord: chord.time)
        label_font = tkfont.Font(font=("Segoe UI Semibold", 9))
        for i, chord in enumerate(chords):
            if self.left <= chord.time <= self.left + self.span:
                x = self.x(chord.time)
                next_x = self.x(chords[i+1].time) if i+1 < len(chords) else width
                space = min(width, next_x) - x - 9
                label = chord.label
                while label and label_font.measure(label + ("…" if label != chord.label else "")) > space:
                    label = label[:-1]
                if label and label != chord.label:
                    label += "…"
                c.create_line(x, 22, x, height, fill="#3d5264", dash=(2, 4))
                if label:
                    c.create_text(x + 6, 27, text=label, anchor="w", fill=AMBER, font=("Segoe UI Semibold", 9))
        visible = [
            (i, n) for i, n in notes if n.end >= self.left and n.start <= self.left + self.span
        ]
        for i, note in visible:
            top = self.HEADER + (high - note.pitch) * row + 1.5
            bottom = top + max(2, row - 2.5)
            start = max(self.KEY_WIDTH, self.x(note.start))
            end = min(width, self.x(note.end))
            end = max(start + 2, end)
            color = TRACK_COLORS[note.track % len(TRACK_COLORS)]
            tagged = f"note:{i}"
            if note.bends:
                first = max(note.start,self.left)
                last = min(note.end,self.left+self.span)
                moments = {first,last,*(note.start+t for t,_ in note.bends if first < note.start+t < last)}
                curve = [(self.x(t), self.HEADER+(high-note.pitch-offset_at(note.bends,t-note.start)+.5)*row)
                         for t in sorted(moments)]
                if len(curve) >= 2:
                    c.create_line(curve, fill="#fff7e5" if i in self.selected else color,
                                  width=max(3, min(6,row*.65)), tags=(tagged,), capstyle="round")
                continue
            if not low <= note.pitch <= high:
                continue
            visible_top = top
            c.create_rectangle(start, visible_top, end, bottom, fill=color, outline="#fffbef" if i in self.selected else "",
                               width=2, tags=(tagged,))
            if row >= 13 and end - start >= 45:
                c.create_text(start + 6, (top + bottom) / 2, text=pitch_name(note.pitch), fill=INK,
                              font=("Consolas", 9, "bold"), anchor="w", tags=(tagged,))
        c.create_line(self.KEY_WIDTH - 1, 0, self.KEY_WIDTH - 1, height, fill=LINE)
        self.draw_cursor()

    def hit(self, event):
        for candidate in reversed(self.canvas.find_overlapping(event.x, event.y, event.x, event.y)):
            for tag in self.canvas.gettags(candidate):
                if tag.startswith("note:"):
                    return int(tag.split(":")[1])
        return None

    def time(self, x):
        return self.left + (x - self.KEY_WIDTH) * self.span / self.width

    def pitch(self, y):
        return max(0, min(127, self.high - math.floor((y - self.HEADER) / self.row)))

    def click(self, event):
        self.canvas.focus_set()
        if not self.clip:
            return
        index = self.hit(event)
        if index is not None:
            shift = bool(event.state & 1)
            if shift or index not in self.selected:
                self.app.select_note(index, extend=shift)
            if index in self.selected:
                note = self.project.notes[index]
                edge = 0 <= self.x(note.end) - event.x < 7 and self.x(note.end) - self.x(note.start) >= 12
                self.drag = event.x, event.y, edge
        elif event.x >= self.KEY_WIDTH:
            self.app.select_note(None)
            self.app.seek(min(self.clip.end, self.app.snap(self.time(event.x))))

    def insert(self, event):
        self.drag = None
        if self.clip and event.x >= self.KEY_WIDTH and event.y >= self.HEADER and self.hit(event) is None:
            self.app.draw_note(self.time(event.x), self.pitch(event.y))

    def motion(self, event):
        if self.drag:
            x, y, resize = self.drag
            self.canvas.configure(cursor="sb_h_double_arrow" if resize else "fleur")
            self.canvas.delete("note-drag")
            for index in self.selected:
                note = self.project.notes[index]
                dx, dy = event.x - x, event.y - y
                left = max(self.KEY_WIDTH, self.x(note.start) + (0 if resize else dx))
                right = min(self.canvas.winfo_width(), self.x(note.end) + dx)
                top = self.HEADER + (self.high - note.pitch) * self.row + (0 if resize else dy)
                if right >= left and self.HEADER <= top <= self.canvas.winfo_height():
                    self.canvas.create_rectangle(left, top, right, top + max(2, self.row - 1), outline=AMBER,
                                                 tags="note-drag")

    def release(self, event):
        if self.drag:
            x, y, resize = self.drag
            self.drag = None
            self.canvas.delete("note-drag")
            self.canvas.configure(cursor="")
            if abs(event.x - x) >= 3 or abs(event.y - y) >= 3:
                self.app.move_notes(self.time(event.x) - self.time(x), self.pitch(event.y) - self.pitch(y), resize)
