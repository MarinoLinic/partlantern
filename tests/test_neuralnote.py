import unittest

import numpy as np

from music_tools.neuralnote import decode


class NeuralNoteDecoderTests(unittest.TestCase):
    def test_empty_posteriorgram(self):
        silence = np.zeros((80, 88), dtype=np.float32)
        self.assertEqual(decode(silence, silence, onset=.5, frame=.3, minimum_ms=125), [])

    def test_overlapping_notes_keep_their_pitches_and_distinct_onsets(self):
        notes = np.zeros((80, 88), dtype=np.float32)
        onsets = notes.copy()
        notes[10:45, 39] = .7
        notes[20:49, 46] = .8
        onsets[10, 39] = onsets[20, 46] = .9
        result = decode(notes, onsets, onset=.5, frame=.3, minimum_ms=125)
        self.assertEqual([event[:3] for event in result], [(10, 45, 39), (20, 49, 46)])

    def test_sustained_energy_can_recover_a_note_without_an_onset(self):
        notes = np.zeros((55, 88), dtype=np.float32)
        onsets = notes.copy()
        notes[10:37, 39] = .7
        result = decode(notes, onsets, onset=.5, frame=.3, minimum_ms=125)
        self.assertEqual([event[:3] for event in result], [(10, 36, 39)])
