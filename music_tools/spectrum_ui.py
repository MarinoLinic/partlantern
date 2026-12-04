"""Live readout of the spectrum of the current playback buffer."""
import math
import tkinter as tk

from .roll import AMBER, INK, LINE, MUTED, PANEL, TEXT
from .spectrum import FFT_SIZE, analyze


class SpectrumWindow(tk.Toplevel):
    def __init__(self, app):
        super().__init__(app.root, bg=PANEL, padx=16, pady=12)
        self.app = app
        self.title("Spectrum")
        self.geometry("740x365")
        self.minsize(470, 280)
        self.hold = False
        self.result = None
        self.readout = tk.StringVar(value="Play the mix or source to see its spectrum")
        heading = tk.Frame(self, bg=PANEL)
        heading.pack(fill="x", pady=(0, 8))
        app.label(heading, "Spectrum", bg=PANEL, font=("Bahnschrift SemiBold", 22)).pack(side="left")
        self.hold_button = app.button(heading, "Freeze", self.toggle_hold, compact=True)
        self.hold_button.pack(side="right")
        self.graph = tk.Canvas(self, bg=INK, highlightthickness=0)
        self.graph.pack(fill="both", expand=True)
        self.graph.bind("<Configure>", lambda _: self.draw())
        app.label(self, variable=self.readout, bg=PANEL, fg=MUTED).pack(
            side="bottom", before=self.graph, fill="x", pady=(8, 0))
        self.bind("<Escape>", lambda _: self.destroy())
        self.after(90, self.update_graph)

    def toggle_hold(self):
        self.hold = not self.hold
        self.hold_button.configure(text="Resume" if self.hold else "Freeze")

    def update_graph(self):
        player = self.app.player
        if not self.hold and player.samples is not None and self.app.active_audio:
            _, cursor = player.state()
            index = max(0, min(round(cursor * player.rate), len(player.samples)))
            samples = player.samples[max(0, index-FFT_SIZE):index]
            if samples.size:
                self.result = analyze(samples, player.rate)
                _, _, peak, level = self.result
                name = "Source" if self.app.active_audio == "source" else "Mix"
                self.readout.set(f"{name}   ·   {peak:,.1f} Hz peak   ·   {level:.1f} dBFS" if peak else f"{name}   ·   Silence")
                self.draw()
        self.after(90, self.update_graph)

    def draw(self):
        c = self.graph
        c.delete("all")
        w, h = c.winfo_width(), c.winfo_height()
        if w < 100 or h < 100:
            return
        left, right, top, bottom = 48, w-18, 24, h-30

        def x(hz):
            return left + (right-left) * math.log10(hz/20) / 3

        def y(db):
            return bottom - (bottom-top) * (max(-90, min(0, db))+90) / 90

        for db in range(0, -91, -15):
            row = y(db)
            c.create_line(left, row, right, row, fill=LINE)
            c.create_text(left-8, row, anchor="e", text=str(db), fill=MUTED, font=("Consolas", 9))
        for hz, label in ((20, "20"), (50, "50"), (100, "100"), (200, "200"), (500, "500"),
                          (1000, "1k"), (2000, "2k"), (5000, "5k"), (10000, "10k"), (20000, "20k")):
            column = x(hz)
            c.create_line(column, top, column, bottom, fill=LINE)
            c.create_text(column, bottom+13, text=label, fill=MUTED, font=("Consolas", 9))
        c.create_text(6, 4, anchor="nw", text="dBFS", fill=MUTED, font=("Consolas", 8))
        c.create_text(right, bottom+25, anchor="e", text="Hz", fill=MUTED, font=("Consolas", 8))
        if self.result:
            hz, db, _, _ = self.result
            points = [(x(f), y(d)) for f, d in zip(hz, db)]
            c.create_polygon(*points, (points[-1][0], bottom), (left, bottom), fill="#1b3c48")
            c.create_line(*points, fill="#77d9ce", width=2)
        else:
            c.create_text((left+right)/2, (top+bottom)/2, text="Waiting for playback",
                          fill=TEXT, font=("Segoe UI", 12))
