use crate::project::{AudioClip, Effect, Mix, Plugin, Project, Track};
use anyhow::{Context, Result, bail};
use cpal::{
    FromSample, Sample, SampleFormat, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};
use std::{
    f32::consts::TAU,
    fs::File,
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use vst3_host::{
    Vst3Host,
    audio::AudioBuffers,
    midi::{MidiChannel, MidiEvent},
    plugin::ProcessMode,
};

pub type Stereo = [f32; 2];
pub const EXPORT_RATE: u32 = 48_000;
const MAX_STEM_SECONDS: u32 = 306;

mod mix_cache;
mod native_stems;

pub(crate) use native_stems::render_worker as native_stem_worker;

pub fn command(exe: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

pub fn seconds(time: f64, rate: u32) -> usize {
    (time.max(0.) * f64::from(rate)).round() as usize
}

pub fn wav(path: &Path, audio: &[Stereo], rate: u32, create: bool) -> Result<()> {
    let mut options = File::options();
    options.write(true);
    if create {
        options.create_new(true);
    } else {
        options.create(true).truncate(true);
    }
    let mut file = hound::WavWriter::new(
        BufWriter::with_capacity(128 * 1024, options.open(path)?),
        hound::WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for sample in audio {
        for value in sample {
            file.write_sample((value.clamp(-1., 1.) * 32767.).round() as i16)?;
        }
    }
    file.finalize()?;
    Ok(())
}

pub fn decode(path: &Path, rate: u32, range: Option<(f64, f64)>) -> Result<Vec<Stereo>> {
    let mut process = command("ffmpeg");
    process.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    if let Some((start, _)) = range {
        process.args(["-ss", &start.to_string()]);
    }
    process.arg("-i").arg(path).args([
        "-vn",
        "-t",
        &range.map_or(300., |(_, duration)| duration).to_string(),
        "-ac",
        "2",
        "-ar",
        &rate.to_string(),
        "-f",
        "f32le",
        "pipe:1",
    ]);
    let status = process.output().context("start FFmpeg")?;
    if !status.status.success() {
        bail!(
            "Could not read {}: {}",
            path.display(),
            String::from_utf8_lossy(&status.stderr).trim()
        );
    }
    Ok(status
        .stdout
        .chunks_exact(8)
        .map(|bytes| {
            [
                f32::from_le_bytes(bytes[0..4].try_into().unwrap()),
                f32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            ]
        })
        .collect())
}

#[derive(Default)]
struct Playback {
    samples: Arc<Vec<Stereo>>,
    audition: Option<Arc<Vec<Stereo>>>,
    previous: Option<(Arc<Vec<Stereo>>, usize, usize)>,
    preview: Option<(Vec<Stereo>, usize, usize)>,
    position: usize,
    playing: bool,
    loop_range: Option<(usize, usize)>,
}

impl Playback {
    fn audible(&self) -> &Arc<Vec<Stereo>> {
        self.audition.as_ref().unwrap_or(&self.samples)
    }

    fn crossfade(&mut self, previous: Arc<Vec<Stereo>>) {
        self.previous = (self.playing && !previous.is_empty()).then_some((previous, 0, 240));
    }
}

pub struct Output {
    _stream: Option<Stream>,
    state: Arc<Mutex<Playback>>,
    pub rate: u32,
}

impl Output {
    pub fn open() -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("No default audio output is available")?;
        let supported = device.default_output_config()?;
        let config = supported.config();
        let rate = config.sample_rate.0;
        let state = Arc::new(Mutex::new(Playback::default()));
        let callback = |format| match format {
            SampleFormat::F32 => output_stream::<f32>(&device, &config, state.clone()),
            SampleFormat::I16 => output_stream::<i16>(&device, &config, state.clone()),
            SampleFormat::U16 => output_stream::<u16>(&device, &config, state.clone()),
            format => bail!("Unsupported audio output format {format}"),
        };
        let stream = callback(supported.sample_format())?;
        stream.play()?;
        Ok(Self {
            _stream: Some(stream),
            state,
            rate,
        })
    }

    pub fn swap(&self, samples: Vec<Stereo>) {
        let mut state = self.state.lock().unwrap();
        let old = std::mem::replace(&mut state.samples, Arc::new(samples));
        let preview = state.preview.take();
        if state.playing && state.audition.is_none() && !old.is_empty() {
            state.previous = Some(if let Some((window, offset, _)) = preview {
                (Arc::new(window), offset, 240)
            } else {
                (old, 0, 240)
            });
        }
    }

    pub fn set_audition(&self, samples: Vec<Stereo>) {
        let mut state = self.state.lock().unwrap();
        let previous = state.audible().clone();
        state.audition = Some(Arc::new(samples));
        state.preview = None;
        state.crossfade(previous);
    }

    pub fn clear_audition(&self) {
        let mut state = self.state.lock().unwrap();
        if let Some(previous) = state.audition.take() {
            state.crossfade(previous);
        }
    }

    pub fn apply_audition(&self) {
        let mut state = self.state.lock().unwrap();
        if let Some(audition) = state.audition.take() {
            state.samples = audition;
        }
    }

    pub fn preview(&self, samples: Vec<Stereo>, start: f64) {
        let mut state = self.state.lock().unwrap();
        let offset = seconds(start, self.rate);
        if (offset..offset + samples.len()).contains(&state.position) {
            state.preview = Some((samples, offset, 240));
        }
    }

    pub fn time(&self) -> f64 {
        self.state.lock().unwrap().position as f64 / f64::from(self.rate)
    }
    pub fn playing(&self) -> bool {
        self.state.lock().unwrap().playing
    }
    pub fn has_audio(&self) -> bool {
        !self.state.lock().unwrap().samples.is_empty()
    }
    pub fn samples(&self) -> Arc<Vec<Stereo>> {
        self.state.lock().unwrap().samples.clone()
    }

    pub fn seek(&self, time: f64) {
        self.state.lock().unwrap().position = seconds(time, self.rate);
    }
    pub fn pause(&self) {
        self.state.lock().unwrap().playing = false;
    }
    pub fn play(&self) {
        let mut state = self.state.lock().unwrap();
        if state.position >= state.samples.len() {
            state.position = state.loop_range.map_or(0, |r| r.0);
        }
        state.playing = !state.samples.is_empty();
    }
    pub fn set_loop(&self, range: Option<(f64, f64)>) {
        self.state.lock().unwrap().loop_range =
            range.map(|(a, b)| (seconds(a, self.rate), seconds(b, self.rate)));
    }
}

#[cfg(test)]
pub fn test_output(duration: f64) -> Output {
    Output {
        _stream: None,
        state: Arc::new(Mutex::new(Playback {
            samples: Arc::new(vec![[0.; 2]; seconds(duration, EXPORT_RATE)]),
            ..Playback::default()
        })),
        rate: EXPORT_RATE,
    }
}

#[cfg(test)]
#[test]
fn audition_is_reversible_and_keeps_the_transport_position() {
    let output = test_output(1.);
    let draft = vec![[0.5; 2]; EXPORT_RATE as usize];
    output.seek(0.25);
    output.play();
    output.set_audition(draft.clone());
    assert_eq!(output.state.lock().unwrap().audible()[0], [0.5; 2]);
    assert_eq!(output.samples()[0], [0.; 2]);
    output.clear_audition();
    assert_eq!(output.state.lock().unwrap().audible()[0], [0.; 2]);
    assert_eq!(output.time(), 0.25);
    assert!(output.playing());
    output.set_audition(draft);
    output.apply_audition();
    output.clear_audition();
    assert_eq!(output.samples()[0], [0.5; 2]);
    assert_eq!(output.time(), 0.25);
}

fn output_stream<T: Sample + cpal::SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &StreamConfig,
    state: Arc<Mutex<Playback>>,
) -> Result<Stream> {
    let channels = usize::from(config.channels);
    Ok(device.build_output_stream(
        config,
        move |output: &mut [T], _| {
            let mut state = state.lock().unwrap();
            for frame in output.chunks_mut(channels) {
                if state.playing {
                    if let Some((a, b)) = state.loop_range {
                        if state.position >= b {
                            state.position = a;
                        }
                    }
                    if state.position >= state.samples.len() && state.loop_range.is_none() {
                        state.playing = false;
                    }
                }
                let mut signal = if state.playing {
                    state
                        .audible()
                        .get(state.position)
                        .copied()
                        .unwrap_or_default()
                } else {
                    [0.; 2]
                };
                let position = state.position;
                if state.playing {
                    state.position += 1;
                    if state.audition.is_none()
                        && let Some((window, offset, fade)) = &mut state.preview
                        && position >= *offset
                        && let Some(changed) = window.get(position - *offset)
                    {
                        let ratio = *fade as f32 / 240.;
                        for ch in 0..2 {
                            signal[ch] = signal[ch] * ratio + changed[ch] * (1. - ratio);
                        }
                        *fade = fade.saturating_sub(1);
                    }
                    if let Some((old, offset, remaining)) = &mut state.previous {
                        let fade = *remaining as f32 / 240.;
                        if let Some(before) = position.checked_sub(*offset).and_then(|i| old.get(i))
                        {
                            for (out, old) in signal.iter_mut().zip(before) {
                                *out = *out * (1. - fade) + old * fade;
                            }
                        }
                        *remaining -= 1;
                        if *remaining == 0 {
                            state.previous = None;
                        }
                    }
                }
                if channels == 1 {
                    frame[0] = T::from_sample((signal[0] + signal[1]) * 0.5);
                } else {
                    for (channel, value) in frame.iter_mut().enumerate() {
                        *value = T::from_sample(if channel < 2 { signal[channel] } else { 0. });
                    }
                }
            }
        },
        |error| eprintln!("Audio output: {error}"),
        None,
    )?)
}

pub fn inputs() -> Vec<String> {
    let mut devices: Vec<String> = cpal::default_host()
        .input_devices()
        .into_iter()
        .flatten()
        .filter_map(|device| device.name().ok())
        .collect();
    devices.sort();
    devices.dedup();
    devices
}

pub fn default_input_name() -> String {
    cpal::default_host()
        .default_input_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_else(|| "No default microphone".into())
}

pub fn default_output_rate() -> u32 {
    cpal::default_host()
        .default_output_device()
        .and_then(|device| device.default_output_config().ok())
        .map_or(EXPORT_RATE, |config| config.sample_rate().0)
}

pub struct Recorder {
    stream: Stream,
    data: Arc<Mutex<Vec<f32>>>,
    pub rate: u32,
    pub name: String,
}

impl Recorder {
    pub fn open(choice: Option<&str>, channel: usize) -> Result<Self> {
        let host = cpal::default_host();
        let device = if let Some(name) = choice {
            host.input_devices()?
                .find(|device| device.name().is_ok_and(|value| value == name))
        } else {
            host.default_input_device()
        };
        let device = device.context("Windows could not find the selected recording input")?;
        let name = device.name().unwrap_or_else(|_| "Microphone".into());
        let supported = device.default_input_config()?;
        let config = supported.config();
        let rate = config.sample_rate.0;
        let data = Arc::new(Mutex::new(Vec::with_capacity(rate as usize * 5)));
        let stream = match supported.sample_format() {
            SampleFormat::F32 => input_stream::<f32>(&device, &config, data.clone(), channel),
            SampleFormat::I16 => input_stream::<i16>(&device, &config, data.clone(), channel),
            SampleFormat::U16 => input_stream::<u16>(&device, &config, data.clone(), channel),
            format => bail!("Unsupported microphone format {format}"),
        }?;
        stream.play()?;
        Ok(Self {
            stream,
            data,
            rate,
            name,
        })
    }

    pub fn count(&self) -> usize {
        self.data.lock().unwrap().len()
    }
    pub fn level(&self) -> f32 {
        let data = self.data.lock().unwrap();
        data.iter()
            .rev()
            .take(1200)
            .map(|sample| sample.abs())
            .fold(0., f32::max)
    }

    pub fn finish(self, path: &Path, skip: f64) -> Result<f64> {
        drop(self.stream);
        let data = self.data.lock().unwrap();
        let samples = data
            .get(seconds(skip, self.rate)..)
            .filter(|samples| !samples.is_empty())
            .context("No audio was captured")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut writer = hound::WavWriter::new(
            BufWriter::with_capacity(
                128 * 1024,
                File::options().write(true).create_new(true).open(path)?,
            ),
            hound::WavSpec {
                channels: 1,
                sample_rate: self.rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for value in samples {
            writer.write_sample((value.clamp(-1., 1.) * 32767.) as i16)?;
        }
        writer.finalize()?;
        Ok(samples.len() as f64 / f64::from(self.rate))
    }
}

fn input_stream<T: Sample + cpal::SizedSample>(
    device: &cpal::Device,
    config: &StreamConfig,
    data: Arc<Mutex<Vec<f32>>>,
    channel: usize,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    if channel >= channels {
        bail!("This microphone has {channels} input channel(s).");
    }
    let limit = config.sample_rate.0 as usize * 300;
    Ok(device.build_input_stream(
        config,
        move |input: &[T], _| {
            let mut data = data.lock().unwrap();
            let remaining = limit.saturating_sub(data.len());
            data.extend(
                input
                    .chunks_exact(channels)
                    .take(remaining)
                    .map(|frame| f32::from_sample(frame[channel])),
            );
        },
        |error| eprintln!("Audio input: {error}"),
        None,
    )?)
}

pub fn plugin_paths() -> Vec<PathBuf> {
    fn walk(folder: &Path, depth: usize, paths: &mut Vec<PathBuf>) {
        if depth > 6 {
            return;
        }
        for entry in std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
        {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("vst3"))
            {
                paths.push(path);
            } else if entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
            {
                walk(&path, depth + 1, paths);
            }
        }
    }
    let mut found = Vec::new();
    if let Some(common) = std::env::var_os("CommonProgramFiles") {
        walk(&PathBuf::from(common).join("VST3"), 0, &mut found);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        walk(
            &PathBuf::from(local).join("Programs/Common/VST3"),
            0,
            &mut found,
        );
    }
    for home in ["OneDrive", "USERPROFILE"]
        .into_iter()
        .filter_map(std::env::var_os)
    {
        walk(
            &PathBuf::from(home).join("Desktop/VSTs/VST3"),
            0,
            &mut found,
        );
    }
    if cfg!(target_os = "macos") {
        walk(Path::new("/Library/Audio/Plug-Ins/VST3"), 0, &mut found);
        if let Some(home) = std::env::var_os("HOME") {
            walk(
                &PathBuf::from(home).join("Library/Audio/Plug-Ins/VST3"),
                0,
                &mut found,
            );
        }
    } else if cfg!(target_os = "linux") {
        for folder in ["/usr/lib/vst3", "/usr/local/lib/vst3"] {
            walk(Path::new(folder), 0, &mut found);
        }
        if let Some(home) = std::env::var_os("HOME") {
            walk(&PathBuf::from(home).join(".vst3"), 0, &mut found);
        }
    }
    found.sort();
    found.dedup();
    found
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
enum Event {
    On(u8, u8),
    Off(u8),
    Pedal(u8),
}

fn events(project: &Project, index: usize, rate: u32) -> Vec<(usize, Event)> {
    let mut result: Vec<_> = project
        .notes
        .iter()
        .filter(|n| n.track == index)
        .flat_map(|n| {
            [
                (seconds(n.start, rate), Event::On(n.pitch, n.velocity)),
                (seconds(n.end, rate), Event::Off(n.pitch)),
            ]
        })
        .chain(
            project
                .sustain
                .iter()
                .filter(|s| s.track == index)
                .map(|s| (seconds(s.time, rate), Event::Pedal(s.value))),
        )
        .collect();
    result.sort_by_key(|(time, event)| {
        (
            *time,
            match event {
                Event::Off(_) => 0,
                Event::Pedal(_) => 1,
                Event::On(..) => 2,
            },
        )
    });
    result
}

fn stem_path(plugin: &Plugin, rate: u32, events: &[(usize, Event)]) -> Option<PathBuf> {
    use sha2::{Digest, Sha256};
    let mut spec = plugin.clone();
    let canonical = std::fs::canonicalize(&plugin.path).ok()?;
    let modified = canonical
        .metadata()
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    spec.path = canonical.to_string_lossy().to_lowercase();
    let engine = if is_swam(plugin) {
        "swam-stem-v1"
    } else if uses_bridge(plugin) {
        "electra-stem-v1"
    } else {
        "vst-stem-v2"
    };
    let version = serde_json::to_vec(&(engine, &spec, rate, events, modified)).ok()?;
    let key = format!("{:x}", Sha256::digest(version));
    let mut cache = crate::runtime::cache_dir()?.join("instrument-cache");
    if engine == "electra-stem-v1" {
        cache.push("electra");
    }
    Some(cache.join(format!("{key}.wav")))
}

fn read_stem(path: &Path, rate: u32) -> Option<Vec<Stereo>> {
    let mut file = hound::WavReader::open(path).ok()?;
    let spec = file.spec();
    if spec.channels != 2
        || spec.sample_rate != rate
        || spec.sample_format != hound::SampleFormat::Float
        || file.duration() > rate * MAX_STEM_SECONDS
    {
        return None;
    }
    let mut frames = Vec::with_capacity(file.duration() as usize);
    let mut samples = file.samples::<f32>();
    while let Some(left) = samples.next() {
        frames.push([left.ok()?, samples.next()?.ok()?]);
    }
    Some(frames)
}

fn write_float_stem(file: &mut File, rate: u32, stem: &[Stereo]) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut output = hound::WavWriter::new(BufWriter::new(file), spec)?;
    for sample in stem.iter().flatten() {
        output.write_sample(*sample)?;
    }
    output.finalize()?;
    Ok(())
}

fn write_stem(path: &Path, rate: u32, stem: &[Stereo]) -> Result<()> {
    if std::env::var_os("PARTLANTERN_TRANSIENT_MIX").is_some() {
        return Ok(());
    }
    let folder = path.parent().context("VST3 cache folder")?;
    std::fs::create_dir_all(folder)?;
    static CACHE_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _write = CACHE_WRITE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let used = std::fs::read_dir(folder)?
        .filter_map(Result::ok)
        .filter_map(|entry| entry.metadata().ok())
        .map(|meta| meta.len())
        .sum::<u64>();
    let limit = if folder.ends_with("electra") {
        128
    } else {
        512
    };
    if used.saturating_add(stem.len() as u64 * 8) > limit * 1024 * 1024 {
        return Ok(());
    }
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    write_float_stem(temporary.as_file_mut(), rate, stem)?;
    if let Err(error) = temporary.persist_noclobber(path)
        && error.error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    Ok(())
}

fn mix_stem(stem: &[Stereo], out: &mut [Stereo], cached: Option<&Path>, rate: u32) {
    let count = out.len().min(stem.len());
    out[..count].copy_from_slice(&stem[..count]);
    if let Some(path) = cached
        && let Err(error) = write_stem(path, rate, stem)
    {
        eprintln!("Could not save the instrument cache: {error}");
    }
}

fn vst_instrument(
    root: &Path,
    plugin: &Plugin,
    rate: u32,
    schedule: &[(usize, Event)],
    out: &mut [Stereo],
) -> Result<()> {
    let cached = stem_path(plugin, rate, schedule);
    if let Some(samples) = cached.as_deref().and_then(|path| read_stem(path, rate)) {
        let count = out.len().min(samples.len());
        out[..count].copy_from_slice(&samples[..count]);
        return Ok(());
    }
    let end = stem_length(schedule, rate);
    let stem = if uses_bridge(plugin) {
        start_bridge(root, plugin, rate, schedule)?.finish()?
    } else {
        let mut stem = vec![[0.; 2]; end];
        vst(plugin, rate, &mut stem, Some(schedule))?;
        stem
    };
    mix_stem(&stem, out, cached.as_deref(), rate);
    Ok(())
}

pub(crate) fn is_swam(spec: &Plugin) -> bool {
    Path::new(&spec.path)
        .file_stem()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("SWAM "))
}

pub(crate) fn uses_bridge(spec: &Plugin) -> bool {
    is_swam(spec)
        || Path::new(&spec.path)
            .file_stem()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("Electra"))
}

pub(crate) fn is_electra_demo(spec: &Plugin) -> bool {
    Path::new(&spec.path)
        .file_stem()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("Electra Demo"))
}

struct BridgeRender {
    _scratch: tempfile::TempDir,
    child: std::process::Child,
    output: PathBuf,
    rate: u32,
    frames: usize,
}

fn start_bridge(
    root: &Path,
    spec: &Plugin,
    rate: u32,
    schedule: &[(usize, Event)],
) -> Result<BridgeRender> {
    let (python, source) = crate::runtime::analysis_setup(root)
        .context("Set up Partlantern's optional analysis dependencies for this instrument.")?;
    let scratch = tempfile::tempdir()?;
    let request = scratch.path().join("instrument.json");
    let output = scratch.path().join("stem.wav");
    let has_state = !spec.state.is_empty() || !spec.preset.is_empty();
    if has_state && is_electra_demo(spec) {
        bail!(
            "Electra Demo cannot restore a preset. Clear its saved state or use the full plug-in."
        );
    }
    let has_ids = spec
        .parameters
        .keys()
        .chain(spec.automation.keys())
        .any(|key| key.parse::<u32>().is_ok());
    let (names, preset) = if has_state || has_ids {
        let mut source = spec.clone();
        source.parameters.clear();
        let plugin = load_vst(&source, rate)?;
        let names = if has_ids {
            plugin
                .get_parameters()?
                .into_iter()
                .map(|param| (param.id.to_string(), param.name))
                .collect::<std::collections::BTreeMap<_, _>>()
        } else {
            Default::default()
        };
        let preset = if has_state {
            let path = scratch.path().join("state.vstpreset");
            plugin.save_vstpreset(&path)?;
            Some(path)
        } else {
            None
        };
        // Close the native instance before opening it in the compatibility host.
        (names, preset)
    } else {
        (Default::default(), None)
    };
    let name = |key: &String| names.get(key).unwrap_or(key).clone();
    let parameters = spec
        .parameters
        .iter()
        .map(|(key, value)| (name(key), value))
        .collect::<std::collections::BTreeMap<_, _>>();
    let automation = spec
        .automation
        .iter()
        .map(|(key, value)| (name(key), value))
        .collect::<std::collections::BTreeMap<_, _>>();
    let events: Vec<_> = schedule
        .iter()
        .map(|&(sample, event)| {
            let bytes = match event {
                Event::On(pitch, velocity) => [0x90, pitch, velocity],
                Event::Off(pitch) => [0x80, pitch, 0],
                Event::Pedal(value) => [0xb0, 64, value],
            };
            (sample, bytes)
        })
        .collect();
    let frames = stem_length(schedule, rate);
    serde_json::to_writer(
        File::create_new(&request)?,
        &serde_json::json!({
            "path": &spec.path, "preset": preset, "parameters": parameters, "automation": automation,
            "rate": rate, "frames": frames, "events": events, "swam": is_swam(spec),
        }),
    )?;
    let child = command(python)
        .current_dir(source)
        .arg("-m")
        .arg("music_tools.vst_render")
        .arg(request)
        .arg(&output)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    Ok(BridgeRender {
        _scratch: scratch,
        child,
        output,
        rate,
        frames,
    })
}

impl BridgeRender {
    fn finish(self) -> Result<Vec<Stereo>> {
        let run = self.child.wait_with_output()?;
        if !run.status.success() {
            bail!(
                "Instrument render failed. {}",
                String::from_utf8_lossy(&run.stderr).trim()
            );
        }
        read_stem(&self.output, self.rate)
            .filter(|stem| stem.len() == self.frames)
            .context("Instrument render returned audio with an unexpected format or length")
    }
}

pub fn warm_plugin(root: &Path, plugin: &Path, rate: u32) -> Result<()> {
    let projects = crate::project::library(&root.join(".local/projects"));
    let plugin = Plugin {
        path: plugin.to_string_lossy().into(),
        ..Plugin::default()
    };
    for entry in projects {
        let project = Project::load(&entry.file)?;
        for index in 0..project.tracks.len() {
            if !project.notes.iter().any(|n| n.track == index) {
                continue;
            }
            let schedule = events(&project, index, rate);
            let mut first = [[0.; 2]; 1];
            let now = std::time::Instant::now();
            vst_instrument(root, &plugin, rate, &schedule, &mut first)?;
            println!(
                "{} · Track {} · {:.2} s",
                entry.title,
                index + 1,
                now.elapsed().as_secs_f64()
            );
        }
    }
    Ok(())
}

fn sample_grand(
    project: &Project,
    index: usize,
    path: &Path,
    rate: u32,
    buffer: &mut [Stereo],
) -> Result<()> {
    let font = Arc::new(SoundFont::new(&mut BufReader::new(
        File::open(path).with_context(|| format!("open {}", path.display()))?,
    ))?);
    let mut settings = SynthesizerSettings::new(rate as i32);
    settings.enable_reverb_and_chorus = false;
    let mut synth = Synthesizer::new(&font, &settings)?;
    let schedule = events(project, index, rate);
    let mut left = [0.; 256];
    let mut right = [0.; 256];
    let mut next = 0;
    let mut frame = 0;
    while frame < buffer.len() {
        while let Some((position, event)) = schedule
            .get(next)
            .filter(|(position, _)| *position <= frame)
        {
            let _ = position;
            match *event {
                Event::On(p, v) => synth.note_on(0, i32::from(p), i32::from(v)),
                Event::Off(p) => synth.note_off(0, i32::from(p)),
                Event::Pedal(v) => synth.process_midi_message(0, 0xb0, 64, i32::from(v)),
            }
            next += 1;
        }
        let boundary = schedule
            .get(next)
            .map_or(buffer.len(), |entry| entry.0.min(buffer.len()));
        let count = (boundary - frame).min(left.len());
        synth.render(&mut left[..count], &mut right[..count]);
        for i in 0..count {
            buffer[frame + i] = [left[i], right[i]];
        }
        frame += count;
    }
    Ok(())
}

fn synthesize(project: &Project, index: usize, track: &Track, rate: u32, buffer: &mut [Stereo]) {
    let pedals: Vec<_> = project
        .sustain
        .iter()
        .filter(|event| event.track == index)
        .collect();
    for note in project.notes.iter().filter(|n| n.track == index) {
        let pedal = pedals
            .iter()
            .filter(|event| event.time <= note.end)
            .max_by(|a, b| a.time.total_cmp(&b.time));
        let release = if pedal.is_some_and(|event| event.value >= 64) {
            pedals
                .iter()
                .filter(|event| event.time > note.end && event.value < 64)
                .map(|event| event.time)
                .min_by(f64::total_cmp)
                .unwrap_or(project.performance_end())
        } else {
            note.end
        };
        let start = seconds(note.start, rate);
        let end = seconds(
            release
                + if track.voice.starts_with("strings") {
                    0.32
                } else {
                    0.19
                },
            rate,
        )
        .min(buffer.len());
        let gain = (f32::from(note.velocity) / 127.).powf(1.45) * 0.19;
        let pan = ((f32::from(note.pitch) - 62.) / 110.).clamp(-0.3, 0.3);
        let mut phase = 0.;
        for (i, out) in buffer[start..end].iter_mut().enumerate() {
            let t = i as f32 / rate as f32;
            let pitch = f32::from(note.pitch) + note.offset(note.start + f64::from(t));
            phase += TAU * 440. * 2_f32.powf((pitch - 69.) / 12.) / rate as f32;
            if phase >= TAU {
                phase %= TAU;
            }
            let s = phase.sin();
            let harmonic = |h: f32| (phase * h).sin();
            let piano = s * 0.68
                + harmonic(2.003) * 0.25 * (-t * 3.4).exp()
                + harmonic(3.014) * 0.10 * (-t * 8.).exp();
            let strings =
                s * 0.56 + harmonic(2.) * 0.26 + harmonic(3.) * 0.15 + harmonic(5.) * 0.06;
            let (voice, env) = match track.voice.as_str() {
                "strings" => (strings, (t * 10.).min(1.)),
                "strings_keys" => (
                    piano * 0.52 + strings * 0.48,
                    (t * 22.).min(1.) * (-t * 0.7).exp(),
                ),
                "strings_mallet" => (
                    s * 0.55 + strings * 0.43 + harmonic(4.) * 0.16 * (-t * 7.).exp(),
                    (t * 15.).min(1.),
                ),
                "bass" => (
                    s * 0.79 + harmonic(2.) * 0.21,
                    (t * 90.).min(1.) * (-t * 0.85).exp(),
                ),
                "sub" => (s, (t * 45.).min(1.)),
                "glide" => (
                    s * 0.76 + harmonic(2.) * 0.12 + harmonic(3.) * 0.12,
                    (t * 55.).min(1.),
                ),
                "mallet" => (
                    s * 0.76 + harmonic(3.98) * 0.22 * (-t * 11.).exp(),
                    (t * 200.).min(1.) * (-t * 2.5).exp(),
                ),
                _ => (piano, (t * 230.).min(1.) * (-t * 1.9).exp()),
            };
            let tail = (1. - ((note.start + f64::from(t) - release).max(0.) / 0.19) as f32)
                .max(0.)
                .powi(2);
            let value = voice * env * tail * gain;
            out[0] += value * (1. - pan);
            out[1] += value * (1. + pan);
        }
    }
}

fn vst(
    spec: &Plugin,
    rate: u32,
    buffer: &mut [Stereo],
    schedule: Option<&[(usize, Event)]>,
) -> Result<()> {
    let mut plugin = load_vst(spec, rate)?;
    process_vst(&mut plugin, spec, rate, buffer, schedule)
}

fn process_vst(
    plugin: &mut vst3_host::Plugin,
    spec: &Plugin,
    rate: u32,
    buffer: &mut [Stereo],
    schedule: Option<&[(usize, Event)]>,
) -> Result<()> {
    if schedule.is_some() && !plugin.info().has_midi_input {
        bail!(
            "{} is an audio effect. Choose an instrument.",
            plugin.info().name
        );
    }
    let mut curves = spec
        .automation
        .iter()
        .filter(|(_, points)| !points.is_empty())
        .map(|(key, points)| {
            if points
                .iter()
                .any(|(time, value)| !time.is_finite() || *time < 0. || !(0. ..=1.).contains(value))
                || points.windows(2).any(|pair| pair[0].0 >= pair[1].0)
            {
                bail!(
                    "VST3 automation for {key} must have increasing times and values from 0 to 1"
                );
            }
            let id = parameter_id(plugin, key)?;
            Ok((id, points, plugin.get_parameter(id)?, None))
        })
        .collect::<Result<Vec<_>>>()?;
    let input_channels = if schedule.is_some() { 0 } else { 2 };
    let mut blocks = AudioBuffers::new(input_channels, 2, VST_BLOCK, f64::from(rate));
    // This runs ahead of playback. Streaming samplers need time to read past their preload.
    plugin.set_process_mode(ProcessMode::Offline)?;
    plugin.start_processing()?;
    let mut next = 0;
    for (index, chunk) in buffer.chunks_mut(VST_BLOCK).enumerate() {
        let start = index * VST_BLOCK;
        let time = start as f64 / f64::from(rate);
        for (id, points, initial, previous) in &mut curves {
            let value = parameter_value(points, time, *initial);
            if *previous != Some(value) {
                plugin.set_parameter_at(*id, value, 0)?;
                *previous = Some(value);
            }
        }
        if let Some(events) = schedule {
            while let Some((position, event)) =
                events.get(next).filter(|(p, _)| *p < start + VST_BLOCK)
            {
                let channel = MidiChannel::Ch1;
                let message = match *event {
                    Event::On(note, velocity) => MidiEvent::NoteOn {
                        channel,
                        note,
                        velocity,
                    },
                    Event::Off(note) => MidiEvent::NoteOff {
                        channel,
                        note,
                        velocity: 0,
                    },
                    Event::Pedal(value) => MidiEvent::ControlChange {
                        channel,
                        controller: 64,
                        value,
                    },
                };
                plugin.send_midi_event_at(message, (*position - start) as i32)?;
                next += 1;
            }
        } else {
            for channel in 0..2 {
                blocks.inputs[channel].fill(0.);
                for (sample, frame) in blocks.inputs[channel].iter_mut().zip(chunk.iter()) {
                    *sample = frame[channel];
                }
            }
        }
        blocks.outputs.iter_mut().for_each(|out| out.fill(0.));
        plugin.process_audio(&mut blocks)?;
        for (i, frame) in chunk.iter_mut().enumerate() {
            *frame = [blocks.outputs[0][i], blocks.outputs[1][i]];
        }
    }
    plugin.stop_processing()?;
    Ok(())
}

pub(crate) const VST_BLOCK: usize = 512;

pub(crate) fn load_vst(spec: &Plugin, rate: u32) -> Result<vst3_host::Plugin> {
    let mut host = Vst3Host::builder()
        .sample_rate(f64::from(rate))
        .block_size(VST_BLOCK)
        .build()?;
    let mut plugin = host
        .load_plugin(&spec.path)
        .with_context(|| format!("Open {}", spec.path))?;
    configure_vst(&mut plugin, spec)?;
    Ok(plugin)
}

fn configure_vst(plugin: &mut vst3_host::Plugin, spec: &Plugin) -> Result<()> {
    if !spec.state.is_empty() {
        plugin.load_state(&spec.state)?;
    } else if !spec.preset.is_empty() {
        if spec.preset.to_lowercase().ends_with(".vstpreset") {
            plugin
                .load_vstpreset(&spec.preset)
                .with_context(|| format!("Open VST3 preset {}", spec.preset))?;
        } else {
            plugin.load_preset(&spec.preset)?;
        }
    }
    for (key, value) in &spec.parameters {
        plugin.set_parameter(parameter_id(plugin, key)?, *value)?;
    }
    Ok(())
}

fn parameter_id(plugin: &vst3_host::Plugin, key: &str) -> Result<u32> {
    if let Ok(id) = key.parse() {
        return Ok(id);
    }
    Ok(plugin.find_parameter(key)?.id)
}

fn parameter_value(points: &[(f64, f64)], time: f64, initial: f64) -> f64 {
    let right = points.partition_point(|point| point.0 <= time);
    let (t0, v0) = if right == 0 {
        (0., initial)
    } else {
        points[right - 1]
    };
    let Some(&(t1, v1)) = points.get(right) else {
        return v0;
    };
    v0 + (v1 - v0) * ((time - t0) / (t1 - t0))
}

pub fn render(root: &Path, project: &Project, rate: u32) -> Result<Vec<Stereo>> {
    project.validate()?;
    let jobs = scheduled_instruments(project, rate)
        .filter(|(_, plugin, _)| uses_bridge(plugin))
        .collect::<Vec<_>>();
    let mut prepared = Vec::with_capacity(jobs.len());
    // Resolve VST3 IDs on the host thread. The isolated audio helpers can run
    // concurrently once their requests are ready.
    for batch in jobs.chunks(3) {
        let mut tasks = Vec::with_capacity(batch.len());
        let mut first_error = None;
        for (index, plugin, schedule) in batch {
            let cache = stem_path(plugin, rate, schedule);
            if let Some(stem) = cache.as_deref().and_then(|path| read_stem(path, rate)) {
                prepared.push((*index, stem));
                continue;
            }
            match start_bridge(root, plugin, rate, schedule) {
                Ok(render) => tasks.push((*index, cache, render)),
                Err(error) => {
                    first_error = Some(error);
                    break;
                }
            }
        }
        for (index, cache, render) in tasks {
            match render.finish() {
                Ok(stem) => {
                    if let Some(path) = cache
                        && let Err(error) = write_stem(&path, rate, &stem)
                    {
                        eprintln!("Could not save the instrument cache: {error}");
                    }
                    prepared.push((index, stem));
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
    }
    let mut native = native_stems::Pool::start(project, rate);
    render_mix_with_native(root, project, rate, &prepared, native.as_mut())
}

fn scheduled_instruments(
    project: &Project,
    rate: u32,
) -> impl Iterator<Item = (usize, &Plugin, Vec<(usize, Event)>)> {
    let solo = project
        .tracks
        .iter()
        .map(|track| &track.mix)
        .chain(project.audio_tracks.iter().map(|track| &track.mix))
        .any(|mix| mix.solo && !mix.mute);
    project
        .tracks
        .iter()
        .enumerate()
        .filter_map(move |(index, track)| {
            if track.mix.mute
                || (solo && !track.mix.solo)
                || !project.notes.iter().any(|note| note.track == index)
            {
                return None;
            }
            Some((
                index,
                track.instrument.as_ref()?,
                events(project, index, rate),
            ))
        })
}

fn stem_length(schedule: &[(usize, Event)], rate: u32) -> usize {
    schedule.last().map_or(0, |event| event.0) + seconds(5.2, rate)
}

fn render_mix(
    root: &Path,
    project: &Project,
    rate: u32,
    prepared: &[(usize, Vec<Stereo>)],
) -> Result<Vec<Stereo>> {
    render_mix_with_native(root, project, rate, prepared, None)
}

fn render_mix_with_native(
    root: &Path,
    project: &Project,
    rate: u32,
    prepared: &[(usize, Vec<Stereo>)],
    mut native: Option<&mut native_stems::Pool<'_>>,
) -> Result<Vec<Stereo>> {
    project.validate()?;
    let has_reverb = project.master.reverb > 0.
        || project
            .tracks
            .iter()
            .map(|x| &x.mix)
            .chain(project.audio_tracks.iter().map(|x| &x.mix))
            .any(|m| m.reverb_send > 0. || m.automation.contains_key("reverb_send"));
    let decay = project
        .master
        .extra
        .get("decay_seconds")
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(0.9 + 3.6 * f64::from(project.master.room_size))
        .clamp(0.15, 8.);
    let time = project.length() + if has_reverb { decay.min(7.) } else { 0.65 };
    let mut output = vec![[0.; 2]; seconds(time.max(0.05), rate)];
    let mut send = if has_reverb {
        vec![[0.; 2]; output.len()]
    } else {
        Vec::new()
    };
    let solo = project
        .tracks
        .iter()
        .map(|t| &t.mix)
        .chain(project.audio_tracks.iter().map(|t| &t.mix))
        .any(|mix| mix.solo && !mix.mute);
    let mut buffer = vec![[0.; 2]; output.len()];
    for (index, track) in project.tracks.iter().enumerate() {
        let prepared = prepared.iter().find(|(track, _)| *track == index);
        if track.mix.mute
            || (solo && !track.mix.solo)
            || (prepared.is_none() && !project.notes.iter().any(|n| n.track == index))
        {
            continue;
        }
        buffer.fill([0.; 2]);
        if let Some((_, stem)) = prepared {
            let count = buffer.len().min(stem.len());
            buffer[..count].copy_from_slice(&stem[..count]);
        } else if let Some(stem) = native.as_deref_mut().and_then(|pool| pool.take(index)) {
            mix_stem(&stem.samples, &mut buffer, Some(&stem.cache), rate);
        } else if let Some(plugin) = &track.instrument {
            vst_instrument(
                root,
                plugin,
                rate,
                &events(project, index, rate),
                &mut buffer,
            )?;
        } else if let Some(soundfont) = track.soundfont(root) {
            sample_grand(project, index, &soundfont, rate, &mut buffer)?;
        } else {
            synthesize(project, index, track, rate, &mut buffer);
        }
        apply_effects(&track.mix.effects, rate, &mut buffer)?;
        sum(&mut output, &mut send, &buffer, &track.mix, rate);
    }
    for track in &project.audio_tracks {
        if track.mix.mute || (solo && !track.mix.solo) {
            continue;
        }
        buffer.fill([0.; 2]);
        for clip in track.active() {
            add_clip(root, clip, rate, &mut buffer)?;
        }
        apply_effects(&track.mix.effects, rate, &mut buffer)?;
        sum(&mut output, &mut send, &buffer, &track.mix, rate);
    }
    if has_reverb {
        let master = &project.master;
        if master.reverb > 0. {
            for (send, dry) in send.iter_mut().zip(&output) {
                send[0] += dry[0] * master.reverb;
                send[1] += dry[1] * master.reverb;
            }
        }
        room(
            &mut send,
            rate,
            decay as f32,
            master.room_size,
            master.damping,
            master.width,
        );
        let level = 10_f32.powf(master.reverb_return_db / 20.);
        for (out, wet) in output.iter_mut().zip(send) {
            for channel in 0..2 {
                out[channel] += wet[channel] * level;
            }
        }
    }
    if project.master.delay > 0. {
        delay(
            &mut output,
            rate,
            project.master.delay_ms * 0.001,
            project.master.feedback,
            project.master.delay,
        );
    }
    apply_effects(&project.master.effects, rate, &mut output)?;
    let peak = output
        .iter()
        .flatten()
        .map(|value| value.abs())
        .fold(0., f32::max);
    if !peak.is_finite() || !output.iter().flatten().all(|x| x.is_finite()) {
        bail!("The mix returned invalid audio samples.");
    }
    let level = 10_f32
        .powf(project.master.gain_db / 20.)
        .min(0.92 / peak.max(1e-8));
    for sample in output.iter_mut().flatten() {
        *sample *= level;
    }
    Ok(output)
}

pub fn render_isolated(root: &Path, project: &Project, rate: u32) -> Result<Vec<Stereo>> {
    render_isolated_mode(root, project, rate, false)
}

pub fn render_audition(root: &Path, project: &Project, rate: u32) -> Result<Vec<Stereo>> {
    render_isolated_mode(root, project, rate, true)
}

pub(crate) struct AuditionWorker {
    child: Child,
    input: ChildStdin,
    _settings: tempfile::NamedTempFile,
}

impl AuditionWorker {
    pub(crate) fn launch(root: &Path, spec: &Plugin, rate: u32, track: usize) -> Result<Self> {
        let mut settings = tempfile::NamedTempFile::new()?;
        serde_json::to_writer(settings.as_file_mut(), spec)?;
        let mut child = command(std::env::current_exe()?)
            .arg("--vst-audition-worker")
            .arg(root)
            .arg(settings.path())
            .arg(rate.to_string())
            .arg(track.to_string())
            .env("PARTLANTERN_TRANSIENT_MIX", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child
            .stdin
            .take()
            .context("Open plug-in preview worker input")?;
        Ok(Self {
            child,
            input,
            _settings: settings,
        })
    }

    pub(crate) fn render(&mut self, project: &Project) -> Result<Vec<Stereo>> {
        let folder = tempfile::tempdir()?;
        project.save(&folder.path().join("project.json"))?;
        serde_json::to_writer(&mut self.input, folder.path())?;
        self.input.write_all(b"\n")?;
        let deadline = Instant::now() + Duration::from_secs(12);
        let ready = folder.path().join("ready");
        while !ready.is_file() {
            if self.child.try_wait()?.is_some() || Instant::now() >= deadline {
                bail!("Plug-in preview worker did not complete the render");
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        read_mix(&folder.path().join("mix.wav"))
    }
}

impl Drop for AuditionWorker {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub(crate) fn audition_worker(root: &Path, settings: &Path, rate: u32, index: usize) -> Result<()> {
    let original: Plugin = serde_json::from_reader(File::open(settings)?)?;
    let mut plug_in = load_vst(&original, rate)?;
    for request in std::io::stdin().lock().lines() {
        let path: PathBuf = serde_json::from_str(&request?)?;
        let project = Project::load(&path.join("project.json"))?;
        let mut prepared = Vec::new();
        if let Some((_, spec, schedule)) =
            scheduled_instruments(&project, rate).find(|(track, _, _)| *track == index)
        {
            if spec.path != original.path {
                bail!("Plug-in changed during preview");
            }
            // Drafts carry complete state. Keep initialized sample data resident.
            configure_vst(&mut plug_in, spec)?;
            let mut stem = vec![[0.; 2]; stem_length(&schedule, rate)];
            process_vst(&mut plug_in, spec, rate, &mut stem, Some(&schedule))?;
            prepared.push((index, stem));
        }
        let mix = render_mix(root, &project, rate, &prepared)?;
        wav(&path.join("mix.wav"), &mix, rate, true)?;
        File::create_new(path.join("ready"))?;
    }
    Ok(())
}

fn render_isolated_mode(
    root: &Path,
    project: &Project,
    rate: u32,
    transient: bool,
) -> Result<Vec<Stereo>> {
    if let Some(mix) = project.extra.get("approved_mix")
        && let (Some(file), Some(signature)) = (
            mix.get("file").and_then(serde_json::Value::as_str),
            mix.get("signature").and_then(serde_json::Value::as_str),
        )
        && root.join(file).is_file()
        && signature == project.sound_signature()?
    {
        return decode(&root.join(file), rate, None);
    }
    if transient {
        render_uncached(root, project, rate, transient)
    } else {
        mix_cache::render(root, project, rate, || {
            render_uncached(root, project, rate, transient)
        })
    }
}

fn render_uncached(
    root: &Path,
    project: &Project,
    rate: u32,
    transient: bool,
) -> Result<Vec<Stereo>> {
    let mixes = project
        .tracks
        .iter()
        .map(|t| &t.mix)
        .chain(project.audio_tracks.iter().map(|t| &t.mix));
    let has_vst_effect = mixes
        .flat_map(|mix| &mix.effects)
        .chain(&project.master.effects)
        .any(|effect| !effect.bypass && effect.vst.is_some());
    // Cached stems can be mixed directly. Keep third-party code in the worker
    // whenever a cache miss or a VST3 insert requires a plug-in to be opened.
    if !has_vst_effect {
        let cached: Option<Vec<_>> = scheduled_instruments(project, rate)
            .map(|(index, plugin, schedule)| {
                let stem = read_stem(&stem_path(plugin, rate, &schedule)?, rate)?;
                (stem.len() == stem_length(&schedule, rate)).then_some((index, stem))
            })
            .collect();
        if let Some(stems) = cached {
            return render_mix(root, project, rate, &stems);
        }
    }
    let folder = tempfile::tempdir()?;
    let input = folder.path().join("project.json");
    let output = folder.path().join("mix.wav");
    project.save(&input)?;
    let mut child = command(std::env::current_exe()?);
    if transient {
        child.env("PARTLANTERN_TRANSIENT_MIX", "1");
    }
    child
        .arg("--audio-worker")
        .arg(root)
        .arg(&input)
        .arg(&output)
        .arg(rate.to_string());
    child.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = child.output()?;
    if !child.status.success() {
        bail!(
            "VST3 render failed: {}",
            String::from_utf8_lossy(&child.stderr).trim()
        );
    }
    read_mix(&output)
}

fn read_mix(path: &Path) -> Result<Vec<Stereo>> {
    let mut source = hound::WavReader::open(path)?;
    let pcm: Vec<_> = source.samples::<i16>().collect::<Result<_, _>>()?;
    Ok(pcm
        .chunks_exact(2)
        .map(|pair| [pair[0] as f32 / 32768., pair[1] as f32 / 32768.])
        .collect())
}

pub fn render_preview(
    root: &Path,
    project: &Project,
    rate: u32,
    start: f64,
    end: f64,
) -> Result<Vec<Stereo>> {
    let dynamic_effect = project
        .tracks
        .iter()
        .map(|t| &t.mix)
        .chain(project.audio_tracks.iter().map(|t| &t.mix))
        .flat_map(|mix| &mix.effects)
        .chain(&project.master.effects)
        .any(|effect| effect.vst.is_some() && !effect.bypass);
    if dynamic_effect {
        bail!("A VST3 effect must be rendered in the audio worker.");
    }
    let mut prepared = Vec::new();
    for (index, track) in project.tracks.iter().enumerate() {
        let Some(plugin) = &track.instrument else {
            continue;
        };
        if !project.notes.iter().any(|n| n.track == index) {
            continue;
        }
        let schedule = events(project, index, rate);
        let cache =
            stem_path(plugin, rate, &schedule).context("VST3 preview cache is unavailable")?;
        let mut file = hound::WavReader::open(cache)
            .context("The instrument is still preparing its first render")?;
        let begin = seconds(start, rate).min(file.duration() as usize);
        file.seek(begin as u32)?;
        let samples: Vec<_> = file
            .samples::<f32>()
            .take(seconds(end - start, rate) * 2)
            .collect::<Result<_, _>>()?;
        let stereo = samples
            .chunks_exact(2)
            .map(|pair| [pair[0], pair[1]])
            .collect();
        prepared.push((index, stereo));
    }
    let mut excerpt = project.clone();
    excerpt.source_seconds = end - start;
    excerpt.midi_clips.clear();
    excerpt.notes.retain_mut(|note| {
        if note.end <= start || note.start >= end {
            return false;
        }
        let elapsed = (start - note.start).max(0.);
        if elapsed > 0. && !note.bends.is_empty() {
            let boundary = note.offset(start);
            note.bends.retain(|(time, _)| *time > elapsed);
            note.bends.iter_mut().for_each(|(time, _)| *time -= elapsed);
            note.bends.insert(0, (0., boundary));
        }
        note.start = (note.start - start).max(0.);
        note.end = note.end.min(end) - start;
        note.end - note.start >= 0.002
    });
    excerpt.sustain.retain_mut(|event| {
        if !(start..end).contains(&event.time) {
            return false;
        }
        event.time -= start;
        true
    });
    for index in 0..project.tracks.len() {
        if let Some(event) = project
            .sustain
            .iter()
            .filter(|e| e.track == index && e.time < start)
            .max_by(|a, b| a.time.total_cmp(&b.time))
            && event.value >= 64
        {
            excerpt.sustain.push(crate::project::Sustain {
                time: 0.,
                value: event.value,
                track: index,
            });
        }
    }
    for track in &mut excerpt.audio_tracks {
        track.editable().retain_mut(|clip| {
            let a = clip.start.max(start);
            let b = clip.end().min(end);
            if b - a < 0.002 {
                return false;
            }
            clip.trim_start += a - clip.start;
            clip.start = a - start;
            clip.duration = b - a;
            true
        });
    }
    let mixer = excerpt
        .tracks
        .iter_mut()
        .map(|track| &mut track.mix)
        .chain(excerpt.audio_tracks.iter_mut().map(|track| &mut track.mix));
    for mix in mixer {
        let before = mix.clone();
        for (name, points) in &mut mix.automation {
            let default = match name.as_str() {
                "pan" => before.pan,
                "reverb_send" => before.reverb_send,
                _ => before.gain_db,
            };
            let at = before.value(name, start, default);
            let after = before.value(name, end, default);
            points.retain_mut(|(time, _)| {
                if *time > start && *time < end {
                    *time -= start;
                    true
                } else {
                    false
                }
            });
            points.insert(0, (0., at));
            points.push((end - start, after));
        }
    }
    excerpt.extra.remove("approved_mix");
    let mut output = render_mix(root, &excerpt, rate, &prepared)?;
    output.truncate(seconds(end - start, rate));
    Ok(output)
}

fn add_clip(root: &Path, clip: &AudioClip, rate: u32, buffer: &mut [Stereo]) -> Result<()> {
    let data = decode(
        &root.join(&clip.file),
        rate,
        Some((clip.trim_start, clip.duration)),
    )?;
    let start = seconds(clip.start, rate);
    let count = data.len().min(buffer.len().saturating_sub(start));
    let edge = seconds(0.004, rate).max(1);
    for i in 0..count {
        let scale = (i.min(count - 1 - i) as f32 / edge as f32).min(1.);
        for ch in 0..2 {
            buffer[start + i][ch] += data[i][ch] * scale;
        }
    }
    Ok(())
}

fn sum(output: &mut [Stereo], send: &mut [Stereo], input: &[Stereo], mix: &Mix, rate: u32) {
    for (i, (out, sample)) in output.iter_mut().zip(input).enumerate() {
        let time = i as f64 / f64::from(rate);
        let gain = 10_f32.powf(mix.value("gain_db", time, mix.gain_db) / 20.);
        let pan = mix.value("pan", time, mix.pan).clamp(-1., 1.);
        let pair = [
            sample[0] * gain * (1. - pan.max(0.)),
            sample[1] * gain * (1. + pan.min(0.)),
        ];
        if let Some(bus) = send.get_mut(i) {
            let value = mix.value("reverb_send", time, mix.reverb_send);
            for ch in 0..2 {
                bus[ch] += pair[ch] * value;
            }
        }
        for ch in 0..2 {
            out[ch] += pair[ch];
        }
    }
}

fn room(samples: &mut [Stereo], rate: u32, decay: f32, size: f32, damping: f32, width: f32) {
    let mut wet = vec![[0.; 2]; samples.len()];
    let delays = [0.0297, 0.0371, 0.0411, 0.0437, 0.0479, 0.0539];
    for ch in 0..2 {
        for time in delays {
            let shift = time * (0.65 + size * 0.72) + ch as f32 * 0.0014;
            let delay = seconds(f64::from(shift), rate).max(1);
            let feedback = 10_f32.powf(-3. * shift / decay.max(0.12));
            let mut comb = vec![0.; delay];
            let mut last = 0.;
            for (i, (input, output)) in samples.iter().zip(wet.iter_mut()).enumerate() {
                let slot = &mut comb[i % delay];
                let echo = *slot;
                last = echo * (1. - damping * 0.75) + last * damping * 0.75;
                *slot = input[ch] + last * feedback;
                output[ch] += echo * 0.225;
            }
        }
    }
    for (sample, output) in samples.iter_mut().zip(wet) {
        let middle = (output[0] + output[1]) * 0.5;
        for ch in 0..2 {
            sample[ch] = middle + (output[ch] - middle) * width;
        }
    }
}

fn delay(samples: &mut [Stereo], rate: u32, time: f32, feedback: f32, mix: f32) {
    let count = seconds(f64::from(time.clamp(0.01, 2.)), rate);
    let mut ring = vec![[0.; 2]; count.max(1)];
    for (index, sample) in samples.iter_mut().enumerate() {
        let tap = &mut ring[index % count.max(1)];
        for ch in 0..2 {
            let echo = tap[ch];
            tap[ch] = sample[ch] + echo * feedback.clamp(0., 0.92);
            sample[ch] += echo * mix;
        }
    }
}

fn apply_effects(effects: &[Effect], rate: u32, buffer: &mut [Stereo]) -> Result<()> {
    for effect in effects.iter().filter(|slot| !slot.bypass) {
        let value =
            |key: &str, fallback: f32| effect.settings.get(key).copied().unwrap_or(fallback);
        match effect.kind.as_str() {
            "vst3" => {
                if let Some(plugin) = &effect.vst {
                    vst(plugin, rate, buffer, None)?;
                }
            }
            "gain" => {
                let scale = 10_f32.powf(value("gain_db", 0.) / 20.);
                for s in buffer.iter_mut().flatten() {
                    *s *= scale;
                }
            }
            "delay" => delay(
                buffer,
                rate,
                value("delay_seconds", 0.32),
                value("feedback", 0.32),
                value("mix", 0.25),
            ),
            "reverb" => {
                let mut wet = buffer.to_vec();
                let size = value("room_size", 0.72);
                room(
                    &mut wet,
                    rate,
                    0.8 + size * 4.,
                    size,
                    value("damping", 0.55),
                    value("width", 1.),
                );
                let mix = value("wet_level", 0.24);
                for (sample, room) in buffer.iter_mut().zip(wet) {
                    for ch in 0..2 {
                        sample[ch] = sample[ch] * (1. - mix) + room[ch] * mix;
                    }
                }
            }
            "gate" | "compressor" | "limiter" => {
                let threshold = 10_f32.powf(value("threshold_db", -18.) / 20.);
                let ratio = if effect.kind == "limiter" {
                    30.
                } else {
                    value("ratio", 4.).max(1.)
                };
                for s in buffer.iter_mut().flatten() {
                    if effect.kind == "gate" && s.abs() < threshold {
                        *s *= 0.06;
                    } else if s.abs() > threshold && effect.kind != "gate" {
                        *s = s.signum() * (threshold + (s.abs() - threshold) / ratio);
                    }
                }
            }
            "highpass" | "lowpass" | "low_shelf" | "high_shelf" | "bell" => {
                let hz = value("cutoff_frequency_hz", 1200.).clamp(20., rate as f32 * 0.47);
                let a = 1. - (-TAU * hz / rate as f32).exp();
                let boost = 10_f32.powf(value("gain_db", 0.) / 20.) - 1.;
                let mut low = [0.; 2];
                let mut band = [0.; 2];
                for sample in buffer.iter_mut() {
                    for ch in 0..2 {
                        low[ch] += a * (sample[ch] - low[ch]);
                        let high = sample[ch] - low[ch];
                        band[ch] += a * (high - band[ch]);
                        sample[ch] = match effect.kind.as_str() {
                            "highpass" => high,
                            "lowpass" => low[ch],
                            "low_shelf" => sample[ch] + low[ch] * boost,
                            "high_shelf" => sample[ch] + high * boost,
                            _ => sample[ch] + band[ch] * boost,
                        };
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}
