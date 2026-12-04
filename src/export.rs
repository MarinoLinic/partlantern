use crate::{audio, project::Project};
use anyhow::{Context, Result, bail};
use std::{
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::mpsc::sync_channel,
    thread,
};

mod visualizer;

pub use visualizer::Scene;

fn staged_output(target: &Path, suffix: &str) -> Result<tempfile::NamedTempFile> {
    if target.exists() {
        bail!("An export named {} already exists.", target.display());
    }
    let parent = target
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok(tempfile::Builder::new()
        .suffix(suffix)
        .tempfile_in(parent)?)
}

fn encoder() -> std::process::Command {
    audio::command(std::env::var_os("MT_FFMPEG").unwrap_or_else(|| "ffmpeg".into()))
}

pub fn mp3(root: &Path, project: &Project, target: &Path, rate: u32) -> Result<()> {
    let staged = staged_output(target, ".mp3")?;
    let work = tempfile::tempdir()?;
    let source = work.path().join("mix.wav");
    let samples = audio::render_isolated(root, project, rate)?;
    audio::wav(&source, &samples, rate, true)?;
    let result = encoder()
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(source)
        .args(["-c:a", "libmp3lame", "-q:a", "2"])
        .arg(staged.path())
        .output()
        .context("Start MP3 encoder")?;
    if !result.status.success() {
        bail!(
            "MP3 encoding failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        );
    }
    staged
        .persist_noclobber(target)
        .context("Save MP3 export")?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoStyle {
    #[default]
    Stage,
    Monochrome,
    SheetMusic,
}

impl VideoStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stage => "Piano stage",
            Self::Monochrome => "Monochrome",
            Self::SheetMusic => "Sheet music",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Stage => "stage",
            Self::Monochrome => "monochrome",
            Self::SheetMusic => "sheet-music",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoView {
    #[default]
    Falling,
    Sideways,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoColors {
    #[default]
    Gradient,
    Solid,
}

impl VideoColors {
    pub fn label(self) -> &'static str {
        match self {
            Self::Gradient => "Gradient",
            Self::Solid => "Solid",
        }
    }
}

impl VideoView {
    pub fn dimensions(self) -> (usize, usize) {
        match self {
            Self::Falling => (1080, 1920),
            Self::Sideways => (1920, 1080),
        }
    }
}

pub const COLORS: [[u8; 3]; 8] = [
    [116, 209, 188],
    [234, 161, 114],
    [156, 168, 233],
    [232, 199, 122],
    [224, 145, 165],
    [123, 190, 225],
    [162, 209, 124],
    [215, 162, 221],
];

pub struct VideoOptions {
    pub width: Option<usize>,
    pub fps: usize,
    pub waveform: Option<PathBuf>,
    pub prepared_mix: Option<std::sync::Arc<Vec<audio::Stereo>>>,
    pub colors: VideoColors,
    pub style: VideoStyle,
}

impl Default for VideoOptions {
    fn default() -> Self {
        Self {
            width: None,
            fps: 30,
            waveform: None,
            prepared_mix: None,
            colors: VideoColors::default(),
            style: VideoStyle::default(),
        }
    }
}

pub fn video_with(
    root: &Path,
    project: &Project,
    view: VideoView,
    target: &Path,
    options: VideoOptions,
    progress: impl Fn(f32),
) -> Result<(usize, usize, f64)> {
    if project.notes.is_empty() && project.audio_tracks.is_empty() {
        bail!("Add notes or audio layers before exporting a piano video.");
    }
    let (w, h) = match options.width {
        Some(width @ (360 | 540 | 720 | 1080)) => match view {
            VideoView::Falling => (width, width * 16 / 9),
            VideoView::Sideways => (width * 16 / 9, width),
        },
        Some(_) => bail!("Choose 360, 540, 720, or 1080 pixels on the short side."),
        None => view.dimensions(),
    };
    let fps = options.fps;
    if !matches!(fps, 15 | 24 | 30) {
        bail!("Choose 15, 24, or 30 frames per second.");
    }
    let staged = staged_output(target, ".mp4")?;
    let temporary = tempfile::tempdir()?;
    let (audiofile, samples, rate) = if let Some(path) = options.waveform {
        let wave = hound::WavReader::open(&path).context("open the rendered WAV")?;
        (path, wave.duration() as usize, wave.spec().sample_rate)
    } else {
        let path = temporary.path().join("mix.wav");
        let rate = audio::EXPORT_RATE;
        let prepared;
        let mix = if let Some(samples) = options.prepared_mix.as_deref() {
            samples
        } else {
            prepared = audio::render_isolated(root, project, rate)?;
            &prepared
        };
        audio::wav(&path, mix, rate, true)?;
        (path, mix.len(), rate)
    };
    if samples == 0 || rate == 0 {
        bail!("The WAV has no audio frames.");
    }
    let frames = (samples * fps).div_ceil(rate as usize);
    let mut process = encoder()
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-s",
            &format!("{w}x{h}"),
            "-r",
            &fps.to_string(),
            "-i",
            "pipe:0",
            "-i",
        ])
        .arg(&audiofile)
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "17",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-movflags",
            "+faststart",
        ])
        .arg(staged.path())
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("start video encoder")?;
    let scene = Scene::new(
        project,
        view,
        (w, h),
        frames.saturating_sub(1) as f64 / fps as f64,
        options.colors,
        options.style,
    );
    let mut pipe = BufWriter::new(process.stdin.take().context("open video stream")?);
    let signal = (options.style == VideoStyle::Monochrome).then_some(audiofile.as_path());
    let result = stream_frames(
        &scene,
        (w, h),
        frames,
        fps,
        signal,
        rate,
        &mut pipe,
        progress,
    );
    drop(pipe);
    let encoded = process.wait_with_output()?;
    if !encoded.status.success() {
        bail!(
            "Video encoding failed: {}",
            String::from_utf8_lossy(&encoded.stderr).trim()
        );
    }
    result?;
    staged
        .persist_noclobber(target)
        .context("Save video export")?;
    Ok((w, h, samples as f64 / f64::from(rate)))
}

fn stream_frames(
    scene: &Scene,
    (width, height): (usize, usize),
    frames: usize,
    fps: usize,
    signal: Option<&Path>,
    rate: u32,
    pipe: &mut impl Write,
    progress: impl Fn(f32),
) -> Result<()> {
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4)
        .min(frames);
    thread::scope(|scope| {
        let queues = (0..workers)
            .map(|first| {
                let (ready, rendered) = sync_channel(1);
                let (reuse, returned) = sync_channel(1);
                scope.spawn(move || {
                    let run = || -> Result<()> {
                        let mut monitor = signal.map(ScopeReader::open).transpose()?;
                        let mut samples = Vec::with_capacity(Scene::SIGNAL_SAMPLES);
                        let mut pixels = vec![0; width * height * 3];
                        for frame in (first..frames).step_by(workers) {
                            let time = frame as f64 / fps as f64;
                            let signal = if let Some(reader) = &mut monitor {
                                reader.read(time, &mut samples)?;
                                Some((samples.as_slice(), rate))
                            } else {
                                None
                            };
                            scene.paint(&mut pixels, time, signal);
                            if ready.send(Ok(pixels)).is_err() {
                                return Ok(());
                            }
                            let Ok(buffer) = returned.recv() else {
                                return Ok(());
                            };
                            pixels = buffer;
                        }
                        Ok(())
                    };
                    if let Err(error) = run() {
                        let _ = ready.send(Err(error));
                    }
                });
                (rendered, reuse)
            })
            .collect::<Vec<_>>();
        // Each worker reuses its frame buffer. The encoder always receives frames in order.
        for frame in 0..frames {
            let (rendered, reuse) = &queues[frame % workers];
            let pixels = rendered.recv().context("Render video frame")??;
            pipe.write_all(&pixels)?;
            let _ = reuse.send(pixels);
            if frame % 15 == 0 || frame + 1 == frames {
                progress((frame + 1) as f32 / frames as f32);
            }
        }
        pipe.flush()?;
        Ok(())
    })
}

struct ScopeReader {
    wave: hound::WavReader<std::io::BufReader<std::fs::File>>,
}

impl ScopeReader {
    fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            wave: hound::WavReader::open(path).context("Open WAV for the audio meters")?,
        })
    }

    fn read(&mut self, time: f64, mono: &mut Vec<f32>) -> Result<()> {
        let spec = self.wave.spec();
        let center = (time * f64::from(spec.sample_rate)).round() as u32;
        let first = center.saturating_sub(Scene::SIGNAL_SAMPLES as u32 / 2);
        self.wave.seek(first)?;
        let channels = usize::from(spec.channels);
        mono.clear();
        match spec.sample_format {
            hound::SampleFormat::Float => downmix(self.wave.samples::<f32>(), channels, mono),
            hound::SampleFormat::Int => {
                let divisor = 2_f32.powi(i32::from(spec.bits_per_sample) - 1);
                downmix(
                    self.wave
                        .samples::<i32>()
                        .map(|value| value.map(|v| v as f32 / divisor)),
                    channels,
                    mono,
                )
            }
        }
    }
}

fn downmix(
    mut samples: impl Iterator<Item = hound::Result<f32>>,
    channels: usize,
    mono: &mut Vec<f32>,
) -> Result<()> {
    for _ in 0..Scene::SIGNAL_SAMPLES {
        let mut sum = 0.;
        for _ in 0..channels {
            let Some(sample) = samples.next() else {
                return Ok(());
            };
            sum += sample?;
        }
        mono.push(sum / channels as f32);
    }
    Ok(())
}

pub fn score(root: &Path, project: &crate::project::Project, target: &Path) -> Result<()> {
    if project.notes.is_empty() {
        bail!("Add MIDI notes before exporting sheet music.");
    }
    let (python, source_checkout) = crate::runtime::analysis_setup(root)
        .context("Set up Partlantern's notation dependencies to export PDF or MusicXML.")?;
    let stage = tempfile::tempdir()?;
    let source = stage.path().join("project.json");
    let layout = stage.path().join("notation.json");
    project.save(&source)?;
    let notes = project.notes.iter().collect::<Vec<_>>();
    serde_json::to_writer(
        std::fs::File::create_new(&layout)?,
        &crate::notation::Layout::new(project, &notes),
    )?;
    let process = crate::audio::command(&python)
        .arg(source_checkout.join("music_tools_entry.py"))
        .arg("score")
        .arg(&source)
        .arg("--layout")
        .arg(&layout)
        .arg("-o")
        .arg(target)
        .output()
        .context("Start the sheet music exporter")?;
    if !process.status.success() {
        let stderr = String::from_utf8_lossy(&process.stderr);
        let stdout = String::from_utf8_lossy(&process.stdout);
        bail!(
            "{}",
            if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                stderr.trim()
            }
        );
    }
    Ok(())
}
