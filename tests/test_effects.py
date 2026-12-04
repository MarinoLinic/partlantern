from dataclasses import replace
from pathlib import Path
import tempfile
import unittest
import wave
from unittest.mock import patch

import numpy as np

from music_tools.audio import render
from music_tools.core import Note, Project, load_project, save_project
from music_tools.effects import Effect, VST, load_vst, process_effects
from music_tools.mix import AudioTrack, MasterMix, TrackMix
from music_tools.spectrum import analyze, inspect_wav


class EffectTests(unittest.TestCase):
    def test_audio_layer_eq_and_master_rack_are_independent(self):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            rate = 44100
            time = np.arange(rate) / rate
            samples = (.30 * np.sin(2*np.pi*140*time) + .05 * np.sin(2*np.pi*2400*time))
            source = folder/"source.wav"
            with wave.open(str(source), "wb") as wav:
                wav.setparams((1, 2, rate, 0, "NONE", "not compressed"))
                wav.writeframes((samples*32767).astype("<i2").tobytes())
            clip = AudioTrack("Voice", str(source), 0, 1, 1)
            dry = Project("Rack", audio_tracks=[clip])
            project = replace(dry, audio_tracks=[replace(clip, mix=TrackMix(effects=(
                Effect("highpass", {"cutoff_frequency_hz": 1600}),
            )))], master=MasterMix(effects=(Effect("gain", {"gain_db": -6}),)))
            path = folder/"project.json"
            save_project(path, project, create=True)
            self.assertEqual(load_project(path), project)
            plain, wet = folder/"dry.wav", folder/"wet.wav"
            render(dry, plain)
            render(project, wet)
            a, b = inspect_wav(plain, .2), inspect_wav(wet, .2)
            self.assertAlmostEqual(a["peak_hz"], 140, delta=2)
            self.assertAlmostEqual(b["peak_hz"], 2400, delta=2)
            self.assertLess(b["peak_dbfs"], a["peak_dbfs"] - 15)

    def test_bypassed_insert_keeps_legacy_playback(self):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            project = Project("Piano", [Note(0, .2, 60)])
            dry, bypass = folder/"dry.wav", folder/"bypass.wav"
            render(project, dry)
            project.master = MasterMix(effects=(Effect("reverb", bypass=True),))
            render(project, bypass)
            self.assertEqual(dry.read_bytes(), bypass.read_bytes())

    def test_no_false_spectrum_peak_for_silence(self):
        self.assertIsNone(analyze(np.zeros((8192, 2), dtype=np.int16), 44100)[2])

    def test_plugin_state_and_effect_order_round_trip(self):
        with tempfile.TemporaryDirectory() as work:
            instrument = VST("A.vst3", preset="R.vstpreset", parameters={"volume": .7})
            plugin = Effect("vst3", bypass=True, vst=VST("B.vst3", plugin_name="B mono"), tail_seconds=.5)
            project = Project("Rack state")
            project.tracks[0] = replace(project.tracks[0], instrument=instrument,
                mix=TrackMix(effects=(Effect("reverb"), plugin, Effect("limiter"))))
            target = Path(work)/"project.json"
            save_project(target, project, create=True)
            self.assertEqual(load_project(target), project)

    def test_only_bypassed_plugins_are_not_loaded(self):
        x = np.zeros((2, 512), dtype=np.float32)
        rack = (Effect("vst3", bypass=True, vst=VST("missing.vst3")),)
        self.assertIs(process_effects(x, rack, 44100), x)

    def test_windows_vst3_bundle_resolves_its_native_binary(self):
        with tempfile.TemporaryDirectory() as work:
            bundle = Path(work)/"Instrument.vst3"
            binary = bundle/"Contents"/"x86_64-win"/bundle.name
            binary.parent.mkdir(parents=True)
            binary.touch()
            with patch("pedalboard.load_plugin") as load, patch("music_tools.effects.sys.platform", "win32"):
                load_vst(VST(str(bundle)))
            self.assertEqual(Path(load.call_args.args[0]), binary.resolve())
