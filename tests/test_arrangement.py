from dataclasses import asdict, replace
import json
from pathlib import Path
import tempfile
import unittest

import numpy as np

from music_tools.arrangement import edit, midi_regions, open_document
from music_tools.audio import render
from music_tools.cli import main
from music_tools.core import Note, Project, Sustain, load_project, save_project, write_midi
from music_tools.mix import AudioTrack, TrackMix
from music_tools.takes import TakeRecorder, append_passes
from test_mixing import pcm, samples


class ArrangementTests(unittest.TestCase):
    def test_clip_edit_preserves_bend_and_sustain_details(self):
        project = Project("Glide", [Note(1, 3, 62, bends=((0, -12), (1, 0), (2, 4)))],
                          sustain=[Sustain(1.5, 127), Sustain(2.5, 0)])
        first = midi_regions(project)[0]
        self.assertEqual((first.start, first.end), (1, 3))
        split = edit(project, "midi_clip", region=1, action="split", time=2)
        self.assertEqual(split.notes[0].bends, ((0., -12.), (1., 0.)))
        self.assertEqual(split.notes[1].bends, ((0., 0.), (1., 4.)))
        self.assertEqual(split.sustain, project.sustain)
        moved = edit(split, "midi_clip", region=2, action="move", time=4)
        self.assertEqual((moved.notes[1].start, moved.notes[1].end), (4, 5))
        self.assertIn(Sustain(4, 127), moved.sustain)
        self.assertIn(Sustain(4.5, 0), moved.sustain)
        self.assertEqual(project.notes[0].bends, ((0, -12), (1, 0), (2, 4)))
        with tempfile.TemporaryDirectory() as folder:
            write_midi(moved, Path(folder) / "glide.mid")

    def test_edit_cli_roundtrip_undo_and_redo(self):
        with tempfile.TemporaryDirectory() as folder:
            paths = [Path(folder) / name for name in ("original.json", "patch.json", "edit.json",
                                                       "undo.json", "redo.json")]
            original, patch, changed, undone, redone = paths
            project = Project("Arrangement", notes=[Note(.25, .5, 60), Note(.25, .5, 64)])
            save_project(original, project)
            patch.write_text(json.dumps([
                {"op": "notes", "changes": [{"note": 1, "velocity": 74}, {"note": 2, "velocity": 74}]},
                {"op": "midi_clip", "region": 1, "action": "duplicate", "time": .75},
            ]), encoding="utf-8")
            from contextlib import redirect_stdout
            from io import StringIO

            with redirect_stdout(StringIO()):
                self.assertEqual(main(["edit", str(original), str(patch), "-o", str(changed)]), 0)
                self.assertEqual(main(["undo", str(changed), "-o", str(undone)]), 0)
                self.assertEqual(main(["redo", str(undone), "-o", str(redone)]), 0)
            updated, history = open_document(changed)
            self.assertEqual(len(updated.notes), 4)
            self.assertTrue(all(n.velocity == 74 for n in updated.notes))
            self.assertEqual(len(history.undo), 1)
            self.assertEqual(load_project(undone), project)
            self.assertEqual(load_project(redone), updated)
            self.assertEqual(load_project(original), project)

    def test_loop_count_in_aligns_capture_and_wraps_backing(self):
        rate = 8000
        recorder = TakeRecorder(rate, .125, period=.05, count_in=.05)
        recorder.backing = np.repeat(np.arange(rate, dtype=np.int16)[:, None], 2, axis=1)
        recorder.offset_frames = 100
        result = np.zeros((1060, 2), dtype=np.int16)
        recorder.write_backing(result, len(result))
        sine_click = result[:400, 0]
        self.assertGreater(np.max(np.abs(sine_click)), 100)
        np.testing.assert_array_equal(result[400:800, 0], np.arange(100, 500))
        np.testing.assert_array_equal(result[800:1060, 0], np.arange(100, 360))
        signal = np.arange(1500, dtype=np.int16)[:, None]
        input_lead = 17
        skip = recorder.count_in + input_lead
        self.assertTrue(recorder._capture(signal[:300], 0, skip))
        self.assertFalse(recorder._capture(signal[300:], 0, skip))
        np.testing.assert_array_equal(np.frombuffer(b"".join(recorder.chunks), "<i2"),
                                      signal[skip:skip + recorder.limit, 0])

    def test_comp_uses_correct_source_offsets_and_renders_automation(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            rate = 8000
            file = folder / "passes.wav"
            source = np.repeat(np.array([1500, 7000, 12000]), rate)[:, None]
            pcm(file, source, rate)
            project = append_passes(Project("Vocal takes"), file, .25, 3., 1.)
            before = asdict(project)
            project = edit(project, "comp", track=1, take=2, start=.5, end=1.)
            layer = project.audio_tracks[0]
            self.assertEqual([clip.trim_start for clip in layer.active_clips], [0, 1.25, .75])
            self.assertEqual(before["audio_tracks"][0]["takes"], asdict(layer)["takes"])
            dry = folder / "comp.wav"
            render(project, dry, sample_rate=rate)
            data = samples(dry)
            self.assertGreater(np.max(data[5600:7300]), 3 * np.max(data[2600:3350]))
            # This exact timeline interval sits differently from the clip's source time.
            project = edit(project, "automation", kind="audio", track=1, parameter="gain_db",
                           points=[[0, 0], [.75, 0], [1, -30]])
            project = edit(project, "automation", kind="audio", track=1, parameter="pan",
                           points=[[0, -1], [1.2, -1]])
            automated = folder / "automated.wav"
            render(project, automated, sample_rate=rate)
            edited = samples(automated)
            self.assertFalse(edited[:, 1].any())
            self.assertGreater(np.max(edited[5500:5900, 0]), 20 * np.max(edited[8250:8900, 0]))

    def test_shared_return_rings_only_from_sent_tracks(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            rate = 16000
            take = folder / "pulse.wav"
            signal = np.zeros((rate // 4, 1))
            signal[800:2200, 0] = 9000 * np.sin(np.arange(1400) * .22)
            pcm(take, signal, rate)
            dry = AudioTrack("Dry", str(take), 1, .25, .25)
            wet = replace(dry, start=0, mix=TrackMix(reverb_send=.85))
            outputs = []
            for i, layers in enumerate(([dry, wet], [dry, replace(wet, mix=TrackMix())])):
                path = folder / f"return-{i}.wav"
                render(Project("Room", audio_tracks=layers), path, sample_rate=rate)
                outputs.append(samples(path))
            room, bypass = outputs
            self.assertGreater(len(room), len(bypass))
            self.assertTrue(np.any(room[rate // 2:rate * 3 // 4]))
            self.assertFalse(bypass[rate // 2:rate * 3 // 4].any())
