"""Actions that connect the arrangement, note and audio editors to the project."""
from pathlib import Path
import threading
import tkinter as tk
from tkinter import simpledialog, ttk
from uuid import uuid4
import wave

from .arrangement import bar_size, clip_notes, edit, grid_size, midi_regions
from .core import MAX_SECONDS


class EditorActions:
    def background(self, task, done):
        threading.Thread(target=lambda: self.background_jobs.put((done, task())), daemon=True).start()

    def step_edit(self, event=None, *, forward=False):
        if self.busy or (event and isinstance(event.widget, (tk.Entry, ttk.Entry, tk.Text, ttk.Combobox))):
            return
        try:
            self.project = self.history.step(self.project, forward=forward)
        except ValueError as error:
            self.status.set(str(error))
            return "break"
        self.changed(None, "Edit redone" if forward else "Edit undone", record=False)
        return "break"

    def snap(self, seconds):
        step = grid_size(self.project, self.grid.get()) if self.grid.get() else 0
        result = round(seconds / step) * step if step else seconds
        return min(MAX_SECONDS, max(0, round(result, 9)))

    def change_grid(self, _=None):
        self.grid.set({"Off": 0, "1/4": 1, "1/8": 2, "1/16": 4, "1/32": 8}[self.snap_label.get()])
        self.roll.draw()

    @property
    def clip_is_open(self):
        return str(self.clip_panel) in self.panes.panes()

    def choose_clip(self, key):
        if key != self.clip_selection:
            self.clip_selection = self.timeline.selected = key
            self.take_choice.set("Clip audio")
            self.pitch_scroll = 0
            self.select_note(None)
            self.timeline.draw()
            if self.clip_is_open:
                self.show_clip()
        if key[0] == "midi":
            self.edit_track = key[1] - 1

    def open_clip(self):
        if not self.clip_selection:
            if self.timeline.regions:
                self.choose_clip(next(iter(self.timeline.regions)))
            else:
                self.create_clip(self.edit_track + 1, self.snap(self.cursor))
                return
        self.show_clip()
        if self.clip_selection[0] == "midi":
            self.roll.canvas.focus_set()
        else:
            self.waveform.canvas.focus_set()

    def hide_clip(self):
        if self.clip_is_open:
            self.panes.forget(self.clip_panel)

    def fit_clip_panel(self, _=None):
        if self.clip_is_open:
            span = self.panes.winfo_height()
            sash = self.panes.sashpos(0)
            limit = max(70, span - 200)
            target = max(min(85, limit), min(sash, limit))
            if sash != target:
                self.panes.sashpos(0, target)

    def toggle_clip(self):
        if self.clip_is_open:
            self.hide_clip()
        else:
            self.open_clip()
        return "break"

    def show_clip(self):
        clip = self.timeline.regions.get(self.clip_selection)
        if clip is None:
            self.hide_clip()
            self.clip_selection = self.timeline.selected = None
            return
        kind, track, _ = self.clip_selection
        opening = not self.clip_is_open
        if opening:
            self.panes.add(self.clip_panel, weight=0)
        if opening or kind != self.panel_kind:
            self.panel_kind = kind
            self.panes.update_idletasks()
            desired = 264 if kind == "midi" else 220
            self.panes.sashpos(0, max(85, self.panes.winfo_height() - desired))
            self.fit_clip_panel()
        if kind == "midi":
            self.wave_panel.pack_forget()
            self.midi_tools.pack(side="right", padx=(0, 5))
            self.midi_panel.pack(fill="both", expand=True)
            self.clip_caption.set(f"Piano roll  ·  {clip.name or self.project.tracks[track - 1].name}")
            self.roll.show(clip)
        else:
            self.midi_panel.pack_forget()
            self.midi_tools.pack_forget()
            self.wave_panel.pack(fill="both", expand=True)
            layer = self.project.audio_tracks[track - 1]
            self.clip_caption.set(f"Waveform  ·  {layer.name}")
            sources = ("Clip audio", *(f"Take {i}" for i in range(1, len(layer.takes) + 1)))
            self.take_picker.configure(values=sources)
            if not self.clip_selection[2]:
                self.take_choice.set(sources[1])
            elif self.take_choice.get() not in sources:
                self.take_choice.set(sources[0])
            self.show_audio_source()

    def show_audio_source(self):
        key = self.clip_selection
        clip = self.timeline.regions.get(key)
        if clip:
            source = self.take_picker.current()
            if key[2] == 0 and source == 0:
                self.take_picker.current(1)
                source = 1
            if source > 0:
                clip = self.project.audio_tracks[key[1] - 1].takes[source - 1]
            self.waveform.show(clip)
            self.waveform.move_cursor(self.cursor)

    def create_clip(self, track, start):
        if self.busy:
            return
        target = min(MAX_SECONDS, start + bar_size(self.project),
                     min((c.start for c in midi_regions(self.project) if c.track == track - 1 and c.start > start),
                         default=MAX_SECONDS))
        try:
            self.project = edit(self.project, "midi_clip", region=track, action="create", time=start, end=target,
                                name=self.project.tracks[track - 1].name)
        except ValueError as error:
            self.status.set(str(error))
            return
        self.changed(None)
        self.select_at("midi", track, start)
        self.open_clip()

    def select_at(self, kind, track, start):
        key = next((k for k, clip in self.timeline.regions.items()
                    if k[:2] == (kind, track) and abs(clip.start - start) < 1e-8), None)
        if key:
            self.choose_clip(key)

    def clip_action(self, action, time=None, end=None):
        if self.busy:
            return
        key = self.clip_selection
        clip = self.timeline.regions.get(key)
        if clip is None:
            self.status.set("Select a clip first.")
            return
        kind, track, index = key
        if index == 0:
            self.status.set("Open the track's takes and use a phrase to place an audio clip.")
            return
        options = {"region": index} if kind == "midi" else {"track": track, "index": index}
        if action == "rename":
            if kind != "midi":
                self.status.set("Rename this audio track in the mixer.")
                return
            name = simpledialog.askstring("Rename MIDI clip", "Clip name", initialvalue=clip.name, parent=self.root)
            if name is None:
                return
            options["name"] = name.strip()
        if action == "split":
            time = self.cursor
        if action in {"move", "duplicate", "trim"} and time is None:
            time = simpledialog.askfloat("Clip position", "Start (seconds)",
                                         initialvalue=clip.end if action == "duplicate" else clip.start,
                                         minvalue=0, maxvalue=MAX_SECONDS, parent=self.root)
            if time is None:
                return
        if action == "trim" and end is None:
            end = simpledialog.askfloat("Clip trim", "End (seconds)", initialvalue=clip.end,
                                        minvalue=0, maxvalue=MAX_SECONDS, parent=self.root)
            if end is None:
                return
        if action == "move" and abs(clip.start - time) < 1e-9:
            return
        try:
            self.project = edit(self.project, kind + "_clip", **options, action=action,
                                time=time if time is not None else 0, end=end if end is not None else 0)
            was_open = self.clip_is_open
            self.clip_selection = self.timeline.selected = None
            self.changed(None)
            if action != "delete":
                self.select_at(kind, track, clip.start if action == "rename" else time)
                if was_open and self.clip_selection:
                    self.show_clip()
        except (ValueError, TypeError) as error:
            self.status.set(str(error))

    def draw_note(self, time, pitch):
        clip = self.roll.clip
        start = max(clip.start, self.snap(time))
        end = min(clip.end, start + grid_size(self.project, self.grid.get() or 4))
        if end - start < .002:
            return
        self.apply_notes([{"start": start, "end": end, "pitch": pitch, "track": clip.track}],
                         {len(self.project.notes)})

    def add_note_at_playhead(self):
        if self.roll.clip and not self.busy:
            pitch = simpledialog.askinteger("Add MIDI note", "MIDI pitch (60 = C4)", initialvalue=60,
                                            minvalue=0, maxvalue=127, parent=self.root)
            if pitch is not None:
                self.draw_note(self.cursor, pitch)
        return "break"

    def apply_notes(self, changes, selection):
        if self.busy:
            return
        selection = set(selection)
        try:
            self.project = edit(self.project, "notes", changes=changes)
        except ValueError as error:
            self.status.set(str(error))
            return
        pick = next(iter(selection), None)
        self.changed(None)
        if pick is not None:
            note = self.project.notes[pick]
            key = next((k for k, clip in self.timeline.regions.items()
                        if k[:2] == ("midi", note.track + 1) and clip.start <= note.start < clip.end), None)
            if key:
                self.choose_clip(key)
        self.selected_notes = selection
        self.show_note(pick)

    def select_all_notes(self):
        if self.roll.clip:
            self.selected_notes = {i for i, _ in clip_notes(self.project, self.roll.clip)}
            self.show_note(next(iter(self.selected_notes), None))
        return "break"

    def move_notes(self, delta, pitch, resize=False):
        if not self.selected_notes:
            return
        indices = sorted(self.selected_notes)
        notes = [self.project.notes[i] for i in indices]
        clip = self.roll.clip
        if resize:
            anchor = self.project.notes[self.selected].end
            delta = self.snap(anchor + delta) - anchor
            delta = max(max(.002 - (n.end - n.start) for n in notes),
                        min(delta, clip.end - max(n.end for n in notes)))
            changes = [{"note": i + 1, "end": n.end + delta} for i, n in zip(indices, notes)]
        else:
            anchor = self.project.notes[self.selected].start
            delta = self.snap(anchor + delta) - anchor
            delta = max(clip.start - min(n.start for n in notes), min(delta, clip.end - max(n.end for n in notes)))
            pitch = max(-min(n.pitch for n in notes), min(pitch, 127 - max(n.pitch for n in notes)))
            changes = [{"note": i + 1, "start": n.start + delta, "end": n.end + delta, "pitch": n.pitch + pitch}
                       for i, n in zip(indices, notes)]
        self.apply_notes(changes, indices)

    def shift_octave(self, amount):
        self.pitch_scroll = max(-108, min(108, self.pitch_scroll + amount))
        self.roll.draw()

    def quantize(self):
        if not self.selected_notes:
            self.status.set("Select notes to quantize. Shift-click adds notes to the selection.")
            return
        if not self.grid.get():
            self.status.set("Choose a snap grid to quantize notes.")
            return
        clip = self.roll.clip
        changes = []
        for i in sorted(self.selected_notes):
            n = self.project.notes[i]
            start = max(clip.start, min(clip.end - (n.end - n.start), self.snap(n.start)))
            changes.append({"note": i + 1, "start": start, "end": start + (n.end - n.start)})
        self.apply_notes(changes, self.selected_notes)

    def set_loop(self):
        if self.busy:
            return
        clip = self.timeline.regions.get(self.clip_selection)
        start, stop = self.loop_region or ((clip.start, clip.end) if clip else (
            self.snap(self.cursor), min(MAX_SECONDS, self.snap(self.cursor) + bar_size(self.project))))
        text = simpledialog.askstring("Loop range", "Start and end in seconds, separated by a comma.",
                                      initialvalue=f"{start:.6g}, {stop:.6g}", parent=self.root)
        if text is None:
            return
        try:
            start, end = (float(value.strip()) for value in text.split(","))
            if not 0 <= start <= end - .05 or end > MAX_SECONDS:
                raise ValueError()
        except ValueError:
            self.status.set("Enter a loop between 0 and 300 seconds and at least 50 ms long.")
            return
        self.apply_loop(start, end)

    def apply_loop(self, start, end):
        if end - start >= .05:
            self.stop(keep_position=True)
            self.loop_region = start, end
            self.loop_playback.set(True)
            self.timeline.draw()
            self.status.set(f"Loop  {start:g}–{end:g} s")

    def repeat_changed(self):
        if self.loop_playback.get() and self.loop_region is None:
            self.loop_playback.set(False)
            self.set_loop()
        else:
            self.stop(keep_position=True)

    def trim_phrase(self):
        if self.take_picker.current() > 0:
            self.status.set("Use phrase places an alternate take in the arrangement.")
            return
        try:
            start, end = self.waveform.choose_range()
            self.clip_action("trim", start, end)
        except ValueError as error:
            self.status.set(str(error))

    def comp_phrase(self):
        if self.busy:
            return
        take = self.take_picker.current()
        if take <= 0:
            self.status.set("Choose an alternate take first.")
            return
        try:
            start, end = self.waveform.choose_range()
            track = self.clip_selection[1]
            self.project = edit(self.project, "comp", track=track, take=take, start=start, end=end)
            self.changed(None, f"Take {take}  ·  {start:.2f}–{end:.2f} s placed on the track")
            self.select_at("audio", track, start)
            self.show_clip()
        except ValueError as error:
            self.status.set(str(error))

    def convert_phrase(self):
        from .takes import vocal_melody

        try:
            phrase = self.waveform.phrase()
            index = self.clip_selection[1] - 1
        except ValueError as error:
            self.status.set(str(error))
            return
        project = self.project

        def done(result):
            self.project = result
            self.changed(None, "MIDI melody added muted. Use the mixer to audition it.")

        self.submit("Converting vocal phrase to MIDI…", lambda: vocal_melody(project, index, phrase), done)

    def audition_phrase(self):
        try:
            phrase = self.waveform.phrase()
        except ValueError as error:
            self.status.set(str(error))
            return

        def prepare():
            import numpy as np
            from .audio import SAMPLE_RATE, _audio_layer

            audio = _audio_layer(phrase, SAMPLE_RATE)
            target = Path(self.cache.name) / f"phrase-{uuid4().hex}.wav"
            with wave.open(str(target), "wb") as out:
                out.setparams((2, 2, SAMPLE_RATE, 0, "NONE", "not compressed"))
                out.writeframes((np.clip(audio.T, -1, 1) * 32767).astype("<i2").tobytes())
            return target

        self.submit("Preparing vocal phrase…", prepare, lambda path: self.open_audio(
            path, "take", display_offset=phrase.start))
