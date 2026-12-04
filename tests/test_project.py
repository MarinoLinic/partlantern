import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from xml.etree import ElementTree as ET

import mido

from music_tools.arrangement import open_document
from music_tools.audio import _sustained_releases
from music_tools.core import Note, Project, Sustain, Track, demo, import_midi, load_project, save_project, write_midi
from music_tools.effects import VST
from music_tools.expression import offset_at
from music_tools.score import export_score, musicxml


class ProjectTests(unittest.TestCase):
    def test_relocated_project_finds_saved_preset_and_keeps_external_plugin(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            file = root / "Moved" / ".local/projects/study/project.json"
            old = root / "Former" / ".local/projects/study"
            preset = file.parent / "instrument.vstpreset"
            preset.parent.mkdir(parents=True)
            preset.touch()
            external = str(root / "external.vst3")
            track = Track(instrument=VST(external, preset=str(old / preset.name)))
            saved = Project("Study", tracks=[track])
            save_project(file, saved, create=True)
            original = file.read_bytes()

            for loaded in (load_project(file), open_document(file)[0]):
                self.assertEqual(Path(loaded.tracks[0].instrument.preset), preset)
                self.assertEqual(loaded.tracks[0].instrument.path, external)
            self.assertEqual(file.read_bytes(), original)

    def test_independent_curves_survive_midi_roundtrip(self):
        project = Project("Glide", [
            Note(0,2,60,bends=((0,-6),(1,0))),
            Note(0,2,67,bends=((0,5),(1,0))),
        ])
        with tempfile.TemporaryDirectory() as folder:
            target = Path(folder)/"test.mid"
            write_midi(project,target)
            midi = mido.MidiFile(target,charset="utf-8")
            channels={msg.channel for track in midi.tracks for msg in track if msg.type=="pitchwheel"}
            self.assertEqual(len(channels),2)
            restored=import_midi(target,"Round trip")
            self.assertEqual(len(restored.notes),2)
            bends={n.pitch:n.bends for n in restored.notes}
            self.assertAlmostEqual(offset_at(bends[60],.5),-3,delta=.07)
            self.assertAlmostEqual(offset_at(bends[67],.5),2.5,delta=.07)

    def test_score_contains_notes_in_three_parts(self):
        score=ET.fromstring(musicxml(demo()))
        self.assertEqual(len(score.findall("part")),3)
        self.assertGreater(len(score.findall(".//pitch")),40)
        self.assertTrue(score.findall(".//tie"))

    def test_basic_score_can_export_without_native_model(self):
        project = Project("Standalone", [Note(0, 1, 60)], meter=(6, 8), score_fifths=-2)
        with patch("music_tools.score.native_executable", return_value=None):
            score = ET.fromstring(musicxml(project))
        self.assertEqual(score.findtext(".//time/beats"), "6")
        self.assertEqual(score.findtext(".//time/beat-type"), "8")
        self.assertEqual(score.findtext(".//key/fifths"), "-2")

    def test_annotated_score_requires_an_available_native_model(self):
        for project in (
            Project("Ottava", [Note(0, 1, 72)], score_octave_shifts=[[0, 1]]),
            Project("Rubato", [Note(0, 1, 60)], score_beat_map=[[0, 0], [1, 3]]),
            Project("Pizzicato", [Note(0, 1, 60, track=1)],
                    tracks=[Track("Strings"), Track("Strings pizz.")]),
        ):
            with self.subTest(project=project.title):
                with patch("music_tools.score.native_executable", return_value=None):
                    with self.assertRaisesRegex(ValueError, "PARTLANTERN_NATIVE"):
                        musicxml(project)
                with patch("music_tools.score.native_executable", return_value=Path("music-tools")):
                    with patch("music_tools.score.subprocess.run", side_effect=OSError):
                        with self.assertRaisesRegex(ValueError, "PARTLANTERN_NATIVE"):
                            musicxml(project)

    def test_midi_and_project_keep_sustain_and_meter(self):
        project = Project(
            "Pedal", [Note(0, .2, 60), Note(.1, .3, 64, track=1)],
            tracks=[Track("Piano"), Track("Second piano")],
            sustain=[Sustain(0, 127, 1), Sustain(.6, 0, 1)],
            meter=(6, 4),
        )
        with tempfile.TemporaryDirectory() as folder:
            project_path = Path(folder) / "project.json"
            save_project(project_path, project, create=True)
            saved = load_project(project_path)
            self.assertEqual(saved.sustain, project.sustain)
            self.assertEqual(saved.meter, (6, 4))
            self.assertEqual(saved.duration, .6)
            midi_path = Path(folder) / "pedal.mid"
            write_midi(saved, midi_path)
            restored = import_midi(midi_path, "Round trip")
            self.assertEqual(restored.meter, (6, 4))
            self.assertEqual([(event.value, event.track) for event in restored.sustain], [(127, 1), (0, 1)])
            self.assertAlmostEqual(restored.sustain[0].time, 0, places=3)
            self.assertAlmostEqual(restored.sustain[1].time, .6, places=3)

    def test_sustain_releases_at_pedal_up_or_rearticulation(self):
        project = Project(
            "Repeated note",
            [Note(0, .2, 60), Note(.3, .45, 60), Note(.6, .7, 67)],
            sustain=[Sustain(.1, 127), Sustain(.5, 0)],
        )
        self.assertEqual(_sustained_releases(project), [.3, .5, .7])

    def test_score_pdf_has_ink(self):
        import pymupdf
        with tempfile.TemporaryDirectory() as folder:
            target=Path(folder)/"demo.pdf"
            export_score(demo(),target)
            with pymupdf.open(target) as result:
                first=result[0].get_pixmap(alpha=False)
                self.assertGreater(sum(level<100 for level in first.samples),2000)


if __name__=="__main__":
    unittest.main()
