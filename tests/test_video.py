from dataclasses import replace
from pathlib import Path
import json
from subprocess import CompletedProcess
import tempfile
import unittest
from unittest.mock import patch

from PIL import ImageColor

from music_tools.core import Chord, Note, Project
from music_tools.pitch_video import PortraitRoll, TEXT, TRACKS
from music_tools.video import export_video


class VideoExportTests(unittest.TestCase):
    def test_default_video_uses_the_desktop_falling_stage(self):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            native = folder / "MusicTools" / "bin" / "music-tools.exe"
            native.parent.mkdir(parents=True)
            native.touch()
            target = folder / "duet.mp4"

            def render(command, **kwargs):
                self.assertEqual(Path(command[0]), native)
                self.assertEqual(command[1], "--video")
                self.assertEqual(command[5:], ["falling", "1080", "30"])
                self.assertEqual(json.loads(Path(command[3]).read_text(encoding="utf-8"))["title"], "Duet")
                Path(command[4]).write_bytes(b"video")
                return CompletedProcess(command, 0, '{"width":1080,"height":1920}', "")

            with patch("music_tools.video.native_executable", return_value=native), patch(
                "music_tools.video.subprocess.run", render
            ):
                info = export_video(Project("Duet", [Note(0, 1, 60)]), target)
            self.assertEqual((info["view"], info["width"], info["height"]), ("falling", 1080, 1920))
            self.assertEqual(target.read_bytes(), b"video")


class PortraitRollTests(unittest.TestCase):
    def test_keys_use_note_on_and_off_even_with_a_single_chord_marker(self):
        project = Project("Chord", [Note(.75, 1.5, 60), Note(1, 2, 67)], chords=[Chord(0, "C")])
        roll = PortraitRoll(project, 360, 640)

        def lit(time, pitch):
            frame = roll.frame(time, 2.6)
            pixel = frame.getpixel((roll.key_left + 11, round(roll._y(pitch))))
            return pixel == ImageColor.getrgb(TRACKS[0])

        self.assertFalse(lit(.5, 60))
        self.assertTrue(lit(.9, 60))
        self.assertFalse(lit(.9, 67))
        self.assertTrue(lit(1.25, 60))
        self.assertTrue(lit(1.25, 67))
        self.assertFalse(lit(1.5, 60))
        self.assertFalse(lit(2, 67))

    def test_playhead_tracks_bent_pitch_and_range_fits_extremes(self):
        glide = Note(0, 3, 96, bends=((0, -20), (2, 12)))
        project = Project("Glide", [glide])
        roll = PortraitRoll(project, 360, 640)
        self.assertLess(roll.low, 76)
        self.assertGreater(roll.high, 108)
        image = roll.frame(1, 3.6)
        self.assertEqual(image.getpixel((roll.cursor, round(roll._y(92)))), ImageColor.getrgb(TEXT))
        steady = PortraitRoll(replace(project, notes=[Note(0,3,96)]), 360, 640)
        image = steady.frame(1, 3.6)
        self.assertEqual(image.getpixel((steady.cursor, round(steady._y(96)))), ImageColor.getrgb(TEXT))
