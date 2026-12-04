import tempfile
import unittest
from pathlib import Path

import numpy as np
from scipy import signal
from scipy.io import wavfile

from music_tools.duet import cancel_playback, playback_clock, warp_reference
from music_tools.vocal_pitch import segment_notes
from music_tools.vocal_tuning import tune_vocal


class DuetTest(unittest.TestCase):
    def test_reference_offset_and_added_voice(self):
        rate = 8000
        rng = np.random.default_rng(301)
        reference = signal.sosfilt(
            signal.butter(2, (250, 1800), fs=rate, btype="bandpass", output="sos"),
            rng.normal(0, .1, 23 * rate),
        ).astype(np.float32)
        source = reference[2 * rate:22 * rate]
        echo = signal.lfilter(np.r_[.6, np.zeros(87), .25], [1], source)
        time = np.arange(len(source)) / rate
        added = .06 * np.sin(2 * np.pi * 290 * time) * (time >= 6) * (time < 13)
        recording = (echo + added).astype(np.float32)
        clock, _ = playback_clock(recording, reference, rate)
        self.assertAlmostEqual(clock[0, 1], 2, places=3)
        isolated = cancel_playback(recording, warp_reference(reference, len(recording), rate, clock), rate)
        self.assertLess(np.linalg.norm(isolated - added), .35 * np.linalg.norm(echo))
        self.assertGreater(np.dot(isolated, added) / np.dot(added, added), .78)

    def test_short_gap_keeps_the_note_and_pitch_curve(self):
        pitches = np.r_[np.full(30, 61.1), np.full(19, 62.2)]
        confidence = np.ones_like(pitches)
        confidence[10:13] = 0
        notes = segment_notes(pitches, confidence)
        self.assertEqual([note.pitch for note in notes], [61, 62])
        self.assertEqual(notes[0].start, 0)
        self.assertAlmostEqual(notes[0].bends[0][1], .1)
        self.assertEqual(notes[0].end, notes[1].start)

    def test_manual_shift_moves_only_the_selected_audio(self):
        rate = 24000
        time = np.arange(rate * 2) / rate
        original = (.2 * np.sin(2 * np.pi * 220 * time)).astype(np.float32)
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            source, edits, target = (folder / name for name in ("source.wav", "edits.json", "tuned.wav"))
            wavfile.write(source, rate, original)
            edits.write_text('[{"start": 0.5, "end": 1.5, "semitones": 3}]', encoding="utf-8")
            tune_vocal(source, edits, target)
            out_rate, output = wavfile.read(target)
        self.assertEqual(out_rate, rate)
        self.assertEqual(len(output), len(original))
        np.testing.assert_array_equal(output[:rate // 2], original[:rate // 2])
        np.testing.assert_array_equal(output[3 * rate // 2:], original[3 * rate // 2:])
        excerpt = output[round(.7 * rate):round(1.3 * rate)]
        spectrum = abs(np.fft.rfft(excerpt * np.hanning(len(excerpt))))
        hz = spectrum.argmax() * rate / len(excerpt)
        self.assertAlmostEqual(hz, 220 * 2 ** (3 / 12), delta=2)
