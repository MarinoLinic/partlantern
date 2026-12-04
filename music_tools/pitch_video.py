"""Draw timed notes and continuous pitch bends on a portrait piano roll."""
from __future__ import annotations

import math
import os
from bisect import bisect_left, bisect_right
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

from .core import pitch_name
from .expression import offset_at
from .mix import audible_layers

BACKGROUND = "#0f211f"
TEXT = "#f4eddb"
MUTED = "#aebfb6"
GRID = "#1c3530"
ACCENT = "#f1cf91"
TRACKS = ("#81e2c5", "#f2bd76", "#bab2f6", "#e997ad", "#86c6ed", "#cedb8b")
BLACK_KEYS = {1, 3, 6, 8, 10}


def _font(filename, size):
    path = Path(os.environ.get("WINDIR", "C:/Windows")) / "Fonts" / filename
    try:
        return ImageFont.truetype(str(path), size)
    except OSError:
        return ImageFont.load_default(size=size)


def _fit(draw, label, font, width):
    if draw.textlength(label, font=font) <= width:
        return label
    while label and draw.textlength(label + "…", font=font) > width:
        label = label[:-1]
    return label + "…"


def _clock(seconds):
    minutes, remainder = divmod(int(seconds), 60)
    return f"{minutes}:{remainder:02d}"


def _mix(color, background, strength):
    a, b = (bytes.fromhex(value.lstrip("#")) for value in (color, background))
    return tuple(round(y + (x-y)*strength) for x, y in zip(a, b))


def _trace(note, start, end):
    points = [start, *(note.start+t for t, _ in note.bends if start < note.start+t < end), end]
    return [(t, note.pitch + offset_at(note.bends, t-note.start)) for t in points]


class PortraitRoll:
    def __init__(self, project, width, height):
        self.width, self.height = width, height
        self.scale = width / 720
        audible = audible_layers(project)
        self.notes = sorted((note for note in project.notes if audible[note.track]), key=lambda note: note.start)
        self.starts = [note.start for note in self.notes]
        self.chords = sorted(project.chords, key=lambda chord: chord.time)
        self.chord_times = [chord.time for chord in self.chords]
        self.tracks = [(i, project.tracks[i].name) for i in sorted({note.track for note in self.notes})]
        self.audio_tracks = [
            (i, layer) for i, layer in enumerate(project.audio_tracks, start=len(project.tracks)) if audible[i]
        ]
        self.tracks.extend((i, layer.name) for i, layer in self.audio_tracks)
        self.horizon = 7.2

        pitches = [
            note.pitch + offset
            for note in self.notes
            for offset in ([p for _, p in note.bends] if note.bends else [0])
        ] or [48, 72]
        center = (min(pitches) + max(pitches))/2
        self.low = math.floor(min(min(pitches)-2, center-11))
        self.high = math.ceil(max(max(pitches)+2, center+11))
        self.left = round(.205*width)
        self.right = round(.93*width)
        self.top = round(.287*height)
        self.bottom = round((.765 if self.audio_tracks else .818)*height)
        self.row = (self.bottom-self.top)/(self.high-self.low+1)
        self.cursor = round(self.left + .39*(self.right-self.left))
        self.speed = (self.right-self.left)/self.horizon
        self.margin = round(.07*width)
        self.key_left = round(.125*width)
        self.ruler = round(.24*height)
        self.display = _font("bahnschrift.ttf", round(width*.068))
        self.chord_font = _font("bahnschrift.ttf", round(width*.057))
        self.label = _font("segoeui.ttf", round(width*.0265))
        self.time_font = _font("consola.ttf", round(width*.0265))
        self.background = self._background(project.title)
        self.future = [_mix(color, GRID, .56) for color in TRACKS]

    def _y(self, pitch):
        return self.bottom - (pitch-self.low+.5)*self.row

    def _background(self, title):
        image = Image.new("RGB", (self.width,self.height), BACKGROUND)
        draw = ImageDraw.Draw(image)
        # The darker accidentals and octave rules stay fixed as time scrolls.
        for pitch in range(self.low,self.high+1):
            y = self._y(pitch)
            dark = pitch % 12 in BLACK_KEYS
            draw.rectangle((self.left, y-self.row/2, self.right, y+self.row/2),
                           fill="#19312c" if dark else "#213b34")
            draw.line((self.left, y+self.row/2, self.right, y+self.row/2), fill=GRID)
            if pitch % 12 == 0:
                draw.line((self.left,y+self.row/2,self.right,y+self.row/2),fill="#456053")
            self._key(draw, pitch)
            if pitch % 12 == 0 and self.row >= 4:
                draw.text((self.key_left-round(.011*self.width),y), pitch_name(pitch),
                          font=self.time_font,fill=MUTED,anchor="rm")

        left, right = self.margin,self.right
        draw.line((left, round(.057*self.height), right, round(.057*self.height)), fill="#456053")
        font = self.display
        heading_y = round(.088*self.height)
        text_width = right-left
        title = title.strip()
        size = font.size
        while size > round(self.width*.044) and draw.textlength(title, font=font) > text_width:
            size -= 1
            font = font.font_variant(size=size)
        draw.text((left, heading_y), _fit(draw,title,font,text_width), fill=TEXT, font=font, anchor="lt")
        draw.line((left, round(.216*self.height), right, round(.216*self.height)), fill="#456053")

        legend_x, legend_y = left, round(self.height*.861)
        track_fonts = self.label
        for i, name in self.tracks:
            radius = max(2, round(self.scale*4))
            dot_space = round(self.scale*15)
            available = right-legend_x
            if available < max(42, dot_space + round(draw.textlength(name, font=track_fonts))) and legend_x != left:
                legend_x = left
                legend_y += round(.029*self.height)
            if legend_y > round(.891*self.height):
                break
            shown = _fit(draw,name,track_fonts,right-legend_x-dot_space)
            draw.ellipse((legend_x,legend_y-radius,legend_x+radius*2,legend_y+radius),
                         fill=TRACKS[i % len(TRACKS)])
            draw.text((legend_x+dot_space,legend_y),shown, font=track_fonts, fill=MUTED, anchor="lm")
            legend_x += dot_space + round(draw.textlength(shown,font=track_fonts)) + round(.035*self.width)
        return image

    def _key(self, draw, pitch, color=None):
        y = self._y(pitch)
        black = pitch % 12 in BLACK_KEYS
        inset = round(.022*self.width) if black else 0
        fill = color or ("#23403a" if black else "#4b6356")
        draw.rectangle((self.key_left+inset, y-self.row/2, self.left-1, y+self.row/2),
                       fill=fill, outline=BACKGROUND)

    def frame(self, seconds, duration):
        image = self.background.copy()
        draw = ImageDraw.Draw(image)
        left_time = seconds-(self.cursor-self.left)/self.speed
        right_time = seconds+(self.right-self.cursor)/self.speed

        def x(time):
            return min(self.right,max(self.left,self.cursor+(time-seconds)*self.speed))

        for tick in range(max(0, math.ceil(left_time)), math.floor(right_time)+1):
            at = x(tick)
            draw.line((at,self.top,at,self.bottom), fill="#374e43" if tick%2==0 else "#2a443a")
            if tick%2 == 0 and self.left+3 < at < self.right - .055*self.width:
                draw.text((at,self.ruler), _clock(tick), font=self.time_font, fill=MUTED, anchor="mt")
        draw.line((self.cursor,self.top-round(.014*self.height),self.cursor,self.bottom),
                  fill=ACCENT,width=max(1, round(2*self.scale)))
        marker_size = round(self.width*.009)
        draw.polygon([
            (self.cursor-marker_size,self.top-round(.012*self.height)),
            (self.cursor+marker_size,self.top-round(.012*self.height)),
            (self.cursor,self.top-round(.004*self.height)),
        ], fill=ACCENT)

        live = []
        stroke = max(2, round(min(self.scale*11, self.row*.78)))
        for index in range(bisect_left(self.starts,right_time)):
            note = self.notes[index]
            start, end = max(left_time,note.start), min(right_time,note.end)
            if end <= start:
                continue
            track = note.track % len(TRACKS)
            color = TRACKS[track]
            for begin, finish, ink in ((start,min(seconds,end),color),
                                       (max(seconds,start),end,self.future[track])):
                if finish > begin:
                    trail = [(x(t),self._y(pitch)) for t,pitch in _trace(note,begin,finish)]
                    draw.line(trail,fill=ink,width=stroke,joint="curve")
            if note.start <= seconds < note.end:
                live.append((note.pitch+offset_at(note.bends,seconds-note.start), color))

        radius = max(2, round(.007*self.width))
        for pitch,color in live:
            y = self._y(pitch)
            self._key(draw,round(pitch),color)
            draw.ellipse((self.cursor-radius,y-radius,self.cursor+radius,y+radius),
                         fill=TEXT,outline=color,width=max(1,round(2*self.scale)))
        if self.audio_tracks:
            y = round(.79 * self.height)
            draw.rectangle((self.left, y, self.right, y + round(.032*self.height)), fill=GRID)
            for i, layer in self.audio_tracks:
                if layer.end > left_time and layer.start < right_time:
                    row = y + i % 3 * round(.009 * self.height)
                    draw.line((x(layer.start), row, x(layer.end), row), fill=TRACKS[i % len(TRACKS)],
                              width=max(2, round(4 * self.scale)))

        chord_index = bisect_right(self.chord_times,seconds)-1
        if chord_index >= 0 and live:
            label = self.chords[chord_index].label
            draw.text((self.margin,.167*self.height), _fit(draw,label,self.chord_font,self.right-self.margin),
                      font=self.chord_font,fill=ACCENT,anchor="lm")
        y = round(.932*self.height)
        draw.line((self.margin,y,self.right,y), fill="#456053",width=max(1,round(2*self.scale)))
        point = self.margin+(self.right-self.margin)*min(1, seconds/duration)
        draw.line((self.margin,y,point,y),fill=ACCENT,width=max(2,round(3*self.scale)))
        draw.text((self.margin,.951*self.height),_clock(seconds),font=self.time_font,fill=TEXT,anchor="lt")
        draw.text((self.right,.951*self.height),_clock(duration),font=self.time_font,fill=MUTED,anchor="rt")
        return image
