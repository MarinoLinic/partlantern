use super::{
    Event, MAX_STEM_SECONDS, Plugin, Project, Stereo, command, read_stem, scheduled_instruments,
    seconds, stem_path, vst, write_float_stem,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs::File,
    path::{Path, PathBuf},
    process::{Child, Stdio},
};

const WORKERS: usize = 2;

#[derive(Serialize)]
struct Request<'a> {
    plugin: &'a Plugin,
    rate: u32,
    events: &'a [(usize, Event)],
}

#[derive(Deserialize)]
struct WorkerRequest {
    plugin: Plugin,
    rate: u32,
    events: Vec<(usize, Event)>,
}

pub(crate) fn render_worker(request: &Path, output: &Path) -> Result<()> {
    let WorkerRequest {
        plugin,
        rate,
        events,
    } = serde_json::from_reader(File::open(request)?)?;
    validate_request(&plugin, rate, &events)?;
    let mut stem = vec![[0.; 2]; super::stem_length(&events, rate)];
    vst(&plugin, rate, &mut stem, Some(&events))?;
    write_float_stem(&mut File::create_new(output)?, rate, &stem)
}

fn validate_request(plugin: &Plugin, rate: u32, events: &[(usize, Event)]) -> Result<()> {
    if !is_sfizz(plugin)
        || !(8_000..=192_000).contains(&rate)
        || !eligible_length(events, rate)
        || events.windows(2).any(|pair| pair[0].0 > pair[1].0)
    {
        bail!("Invalid native instrument render request");
    }
    Ok(())
}

fn is_sfizz(plugin: &Plugin) -> bool {
    Path::new(&plugin.path)
        .file_stem()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("sfizz"))
}

fn eligible_length(events: &[(usize, Event)], rate: u32) -> bool {
    events
        .last()
        .is_some_and(|event| event.0 <= (MAX_STEM_SECONDS * rate) as usize - seconds(5.2, rate))
}

struct Job<'a> {
    track: usize,
    plugin: &'a Plugin,
    events: Vec<(usize, Event)>,
    cache: PathBuf,
}

struct Running {
    child: Option<Child>,
    _scratch: tempfile::TempDir,
    output: PathBuf,
    cache: PathBuf,
    track: usize,
}

pub(super) struct Stem {
    pub(super) samples: Vec<Stereo>,
    pub(super) cache: PathBuf,
}

impl Running {
    fn start(job: Job<'_>, rate: u32, exe: &Path) -> Result<Self> {
        let scratch = tempfile::tempdir()?;
        let request = scratch.path().join("request.json");
        let output = scratch.path().join("stem.wav");
        serde_json::to_writer(
            File::create_new(&request)?,
            &Request {
                plugin: job.plugin,
                rate,
                events: &job.events,
            },
        )?;
        let child = command(exe)
            .arg("--native-stem-worker")
            .arg(request)
            .arg(&output)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        Ok(Self {
            child: Some(child),
            _scratch: scratch,
            output,
            cache: job.cache,
            track: job.track,
        })
    }

    fn finish(mut self, rate: u32) -> Result<Stem> {
        let process = self
            .child
            .take()
            .context("missing native instrument worker")?
            .wait_with_output()?;
        if !process.status.success() {
            bail!(
                "Native instrument worker exited with {}: {}",
                process.status,
                String::from_utf8_lossy(&process.stderr).trim()
            );
        }
        Ok(Stem {
            samples: read_stem(&self.output, rate).context("invalid native instrument output")?,
            cache: std::mem::take(&mut self.cache),
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(super) struct Pool<'a> {
    pending: VecDeque<Job<'a>>,
    running: VecDeque<Running>,
    exe: PathBuf,
    rate: u32,
}

impl<'a> Pool<'a> {
    pub(super) fn start(project: &'a Project, rate: u32) -> Option<Self> {
        // Each sfizz instance still renders on its own host process's main thread.
        // Other plug-ins retain the established serial or compatibility-host paths.
        if !(8_000..=192_000).contains(&rate) {
            return None;
        }
        let pending = scheduled_instruments(project, rate)
            .filter_map(|(track, plugin, events)| {
                if !is_sfizz(plugin) || !eligible_length(&events, rate) {
                    return None;
                }
                let cache = stem_path(plugin, rate, &events)?;
                if cache.is_file() {
                    return None;
                }
                Some(Job {
                    track,
                    plugin,
                    events,
                    cache,
                })
            })
            .collect::<VecDeque<_>>();
        if pending.len() < WORKERS {
            return None;
        }
        let mut pool = Self {
            pending,
            running: VecDeque::with_capacity(WORKERS),
            exe: std::env::current_exe().ok()?,
            rate,
        };
        pool.refill();
        Some(pool)
    }

    fn refill(&mut self) {
        while self.running.len() < WORKERS {
            let Some(job) = self.pending.pop_front() else {
                break;
            };
            match Running::start(job, self.rate, &self.exe) {
                Ok(task) => self.running.push_back(task),
                Err(error) => eprintln!("Could not start a native instrument worker: {error:#}"),
            }
        }
    }

    pub(super) fn take(&mut self, track: usize) -> Option<Stem> {
        if self.running.front()?.track != track {
            return None;
        }
        let running = self.running.pop_front()?.finish(self.rate);
        self.refill();
        match running {
            Ok(stem) => Some(stem),
            Err(error) => {
                eprintln!("Preparing instrument on the host thread: {error:#}");
                None
            }
        }
    }
}
