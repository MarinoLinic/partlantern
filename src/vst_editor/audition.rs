use crate::audio;
use anyhow::{Context, Result, bail};
use cpal::{
    FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use vst3_host::{
    Plugin,
    audio::AudioBuffers,
    midi::{MidiChannel, MidiEvent},
};

pub(super) struct Audition {
    plugin: Arc<Mutex<Plugin>>,
    stream: Stream,
    failed: Arc<AtomicBool>,
    notes: Arc<Mutex<u128>>,
}

impl Audition {
    pub(super) fn start(plugin: Arc<Mutex<Plugin>>, rate: u32) -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("Choose a default audio output to play the piano")?;
        let config = device.default_output_config()?;
        let format = config.sample_format();
        let config = config.config();
        if config.sample_rate.0 != rate {
            bail!("The audio output sample rate changed. Reopen the plug-in to use this device.");
        }
        let failed = Arc::new(AtomicBool::new(false));
        let notes = Arc::new(Mutex::new(0));
        let mut processor = plugin.lock().unwrap_or_else(|error| error.into_inner());
        processor.start_processing()?;
        let sampler = Sampler {
            plugin: plugin.clone(),
            failed: failed.clone(),
            notes: notes.clone(),
            previous: 0,
            block: AudioBuffers::new(0, 2, audio::VST_BLOCK, f64::from(rate)),
            frame: audio::VST_BLOCK,
        };
        let stream = match format {
            SampleFormat::F32 => sampler.output::<f32>(&device, &config),
            SampleFormat::I16 => sampler.output::<i16>(&device, &config),
            SampleFormat::U16 => sampler.output::<u16>(&device, &config),
            SampleFormat::I32 => sampler.output::<i32>(&device, &config),
            _ => Err(anyhow::anyhow!(
                "The selected audio output uses an unsupported sample format"
            )),
        }
        .and_then(|stream| {
            stream.play()?;
            Ok(stream)
        });
        match stream {
            Ok(stream) => {
                drop(processor);
                Ok(Self {
                    plugin,
                    stream,
                    failed,
                    notes,
                })
            }
            Err(error) => {
                let _ = processor.stop_processing();
                Err(error)
            }
        }
    }

    pub(super) fn set_notes(&self, notes: u128) {
        *self.notes.lock().unwrap_or_else(|error| error.into_inner()) = notes;
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

impl Drop for Audition {
    fn drop(&mut self) {
        let _ = self.stream.pause();
        let mut plugin = self
            .plugin
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _ = plugin.stop_processing();
    }
}

struct Sampler {
    plugin: Arc<Mutex<Plugin>>,
    failed: Arc<AtomicBool>,
    notes: Arc<Mutex<u128>>,
    previous: u128,
    block: AudioBuffers,
    frame: usize,
}

impl Sampler {
    fn output<T: SizedSample + FromSample<f32>>(
        mut self,
        device: &cpal::Device,
        config: &StreamConfig,
    ) -> Result<Stream> {
        let channels = config.channels as usize;
        let failed = self.failed.clone();
        Ok(device.build_output_stream(
            config,
            move |frames: &mut [T], _| {
                for frame in frames.chunks_exact_mut(channels) {
                    let [left, right] = self.next_sample();
                    if channels == 1 {
                        frame[0] = T::from_sample((left + right) * 0.5);
                    } else {
                        frame[0] = T::from_sample(left);
                        frame[1] = T::from_sample(right);
                        frame[2..].fill(T::from_sample(0.));
                    }
                }
            },
            move |_| failed.store(true, Ordering::Relaxed),
            None,
        )?)
    }

    fn next_sample(&mut self) -> [f32; 2] {
        if self.frame == audio::VST_BLOCK {
            self.frame = 0;
            self.block.clear();
            if let Ok(mut plugin) = self.plugin.try_lock() {
                let notes = self.notes.try_lock().map_or(self.previous, |notes| *notes);
                if queue_notes(&mut plugin, self.previous, notes)
                    .and_then(|()| plugin.process_audio(&mut self.block))
                    .is_err()
                {
                    self.failed.store(true, Ordering::Relaxed);
                    self.block.clear();
                }
                self.previous = notes;
            }
        }
        let sample = [
            self.block.outputs[0][self.frame],
            self.block.outputs[1][self.frame],
        ];
        self.frame += 1;
        sample.map(|value| value.clamp(-1., 1.))
    }
}

fn queue_notes(plugin: &mut Plugin, previous: u128, notes: u128) -> vst3_host::Result<()> {
    let channel = MidiChannel::Ch1;
    for (mut keys, pressed) in [(previous & !notes, false), (notes & !previous, true)] {
        while keys != 0 {
            let note = keys.trailing_zeros() as u8;
            let event = if pressed {
                MidiEvent::NoteOn {
                    channel,
                    note,
                    velocity: 92,
                }
            } else {
                MidiEvent::NoteOff {
                    channel,
                    note,
                    velocity: 0,
                }
            };
            plugin.send_midi_event_at(event, 0)?;
            keys &= keys - 1;
        }
    }
    Ok(())
}
