import tempfile
import unittest
import wave
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import numpy as np

from music_tools.audio import render
from music_tools.core import Note, Project, load_project, save_project
from music_tools.mix import AudioTrack, MasterMix, TrackMix
from music_tools.takes import Device, TakeRecorder


def pcm(path, data, rate=44100):
    with wave.open(str(path), "wb") as file:
        file.setparams((data.shape[1], 2, rate, len(data), "NONE", "not compressed"))
        file.writeframes(data.astype("<i2").tobytes())


def samples(path):
    with wave.open(str(path), "rb") as file:
        return np.frombuffer(file.readframes(file.getnframes()), dtype="<i2").reshape(-1, file.getnchannels())


class StudioTests(unittest.TestCase):
    def test_mixed_project_roundtrip_and_audio_solo(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            take = folder / "take.wav"
            signal = (6000 * np.sin(2*np.pi * 275 * np.arange(44100) / 44100)).reshape(-1, 1)
            pcm(take, signal)
            track = AudioTrack("Vocal", str(take), .5, .3, 1., .2, TrackMix(-6, -1, solo=True))
            project = Project("Duet", [Note(0, .4, 60)], audio_tracks=[track])
            project_file = folder / "project.json"
            save_project(project_file, project, create=True)
            self.assertEqual(load_project(project_file), project)
            self.assertEqual(project.duration, .8)
            target = folder / "out.wav"
            render(project, target)
            data = samples(target)
            self.assertFalse(data[:22050].any())
            self.assertFalse(data[:, 1].any())
            self.assertGreater(int(np.max(data[23000:33000, 0])), 1800)
            self.assertFalse(data[35282:].any())

    def test_master_effects_ring_out_on_an_audio_only_project(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            clip = folder / "note.wav"
            tone = (8000 * np.sin(2*np.pi * 330 * np.arange(4410) / 44100)).reshape(-1, 1)
            pcm(clip, tone)
            project = Project("Tape", audio_tracks=[AudioTrack("Tone", str(clip), 0, .1, .1)])
            dry, wet = folder / "dry.wav", folder / "wet.wav"
            render(project, dry)
            render(replace(project, master=MasterMix(reverb=.6, delay=.5, delay_ms=200)), wet)
            self.assertGreater(len(samples(wet)), len(samples(dry)))
            self.assertFalse(samples(dry)[6000:].any())
            self.assertGreater(np.max(np.abs(samples(wet)[9000:12500])), 100)

    def test_overdub_removes_device_lead_and_keeps_selected_input_channel(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            rate = 8000
            mix = folder / "mix.wav"
            pcm(mix, np.full((rate, 2), 512), rate)
            recorder = TakeRecorder(rate, .004)
            mic, output = Device(0, "Test input", "Test", rate, 2, 0), Device(1, "Output", "Test", rate, 0, 2)
            incoming = np.column_stack((np.zeros(34), np.arange(34) + 128)).astype(np.int16)
            speaker = np.zeros_like(incoming)
            opened = []

            class FakeStream:
                active = True

                def __init__(self, **kwargs):
                    self.callback = kwargs["callback"]
                    opened.append(kwargs["device"])

                def start(self):
                    import sounddevice as sd
                    times = SimpleNamespace(inputBufferAdcTime=0, outputBufferDacTime=2/rate)
                    status = SimpleNamespace(input_overflow=False, output_underflow=False)
                    try:
                        self.callback(incoming, speaker, len(incoming), times, status)
                    except sd.CallbackStop:
                        self.active = False

                def stop(self):
                    self.active = False

                def close(self):
                    self.active = False

            with patch("sounddevice.check_input_settings"), patch("sounddevice.check_output_settings"), \
                    patch("sounddevice.Stream", FakeStream):
                recorder.start(mic, 1, output=output, backing_path=mix, offset=.25)
                self.assertFalse(recorder.running)
                target = folder / "recorded.wav"
                self.assertEqual(recorder.finish(target), .004)
            self.assertEqual(opened, [(0, 1)])
            np.testing.assert_array_equal(samples(target)[:, 0], incoming[2:, 1])
            np.testing.assert_array_equal(speaker, np.full_like(speaker, 512))
