#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod arranger;
mod audio;
mod export;
mod midi;
mod notation;
mod project;
mod runtime;
mod ui;
mod vst_editor;

use anyhow::{Context, Result, bail};
use std::path::PathBuf;

fn main() {
    if let Err(error) = run() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let first = args.first().and_then(|s| s.to_str()).unwrap_or("");
    let arg = |index| {
        args.get(index)
            .map(PathBuf::from)
            .context("missing command argument")
    };
    match first {
        "--vst-editor" => vst_editor::run(&arg(1)?, arg(2)?, args.get(3).map(PathBuf::from))?,
        "--vst-parameters" => vst_editor::describe(&arg(1)?, &arg(2)?)?,
        "--vst-sound" => vst_editor::select_sound(&arg(1)?, &arg(2)?)?,
        "--native-stem-worker" => audio::native_stem_worker(&arg(1)?, &arg(2)?)?,
        "--vst-audition-worker" => {
            let number = |index: usize| {
                args.get(index)
                    .and_then(|arg| arg.to_str())
                    .context("missing preview worker argument")
            };
            let rate = number(3)?.parse()?;
            if !(8000..=192000).contains(&rate) {
                bail!("Invalid sample rate");
            }
            audio::audition_worker(&arg(1)?, &arg(2)?, rate, number(4)?.parse()?)?;
        }
        "--audio-worker" | "--render" => {
            let root = arg(1)?;
            let project = project::Project::load(&arg(2)?)?;
            let rate: u32 = args
                .get(4)
                .and_then(|s| s.to_str())
                .unwrap_or("48000")
                .parse()?;
            if !(8000..=192000).contains(&rate) {
                bail!("Invalid sample rate");
            }
            let target = arg(3)?;
            if first == "--render"
                && target
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("mp3"))
            {
                return export::mp3(&root, &project, &target, rate);
            }
            let samples = if first == "--audio-worker" {
                audio::render(&root, &project, rate)?
            } else {
                audio::render_isolated(&root, &project, rate)?
            };
            audio::wav(&target, &samples, rate, true)?;
        }
        "--render-window" => {
            let project = project::Project::load(&arg(2)?)?;
            let number = |index: usize| {
                args.get(index)
                    .and_then(|arg| arg.to_str())
                    .context("missing window boundary")
            };
            let start: f64 = number(4)?.parse()?;
            let end: f64 = number(5)?.parse()?;
            let rate = audio::default_output_rate();
            if !(0. <= start && start < end && end <= 300.) {
                bail!("Invalid preview window");
            }
            let time = std::time::Instant::now();
            let mix = audio::render_preview(&arg(1)?, &project, rate, start, end)?;
            println!(
                "Prepared {} stereo frames in {:.3} s",
                mix.len(),
                time.elapsed().as_secs_f64()
            );
            audio::wav(&arg(3)?, &mix, rate, true)?;
        }
        "--video" => {
            let root = arg(1)?;
            let project = project::Project::load(&arg(2)?)?;
            let view = if args.get(4).is_some_and(|s| s == "sideways") {
                export::VideoView::Sideways
            } else {
                export::VideoView::Falling
            };
            let target = arg(3)?;
            let number = |index: usize| -> Result<Option<usize>> {
                args.get(index)
                    .map(|value| Ok(value.to_str().context("invalid video setting")?.parse()?))
                    .transpose()
            };
            let mut waveform = None;
            let mut colors = export::VideoColors::default();
            let mut style = export::VideoStyle::default();
            for option in args.iter().skip(7) {
                match option.to_str() {
                    Some("--colors=solid") => colors = export::VideoColors::Solid,
                    Some("--colors=gradient") => colors = export::VideoColors::Gradient,
                    Some(value) if value.starts_with("--colors=") => {
                        bail!("Choose gradient or solid note colors.");
                    }
                    Some("--style=stage") => style = export::VideoStyle::Stage,
                    Some("--style=monochrome") => style = export::VideoStyle::Monochrome,
                    Some("--style=sheet-music") => style = export::VideoStyle::SheetMusic,
                    Some(value) if value.starts_with("--style=") => {
                        bail!("Choose stage, monochrome, or sheet-music video style.");
                    }
                    _ if waveform.is_none() => waveform = Some(PathBuf::from(option)),
                    _ => bail!("Supply at most one rendered WAV."),
                }
            }
            let options = export::VideoOptions {
                width: number(5)?,
                fps: number(6)?.unwrap_or(30),
                waveform,
                colors,
                style,
                ..Default::default()
            };
            let fps = options.fps;
            let (width, height, length) =
                export::video_with(&root, &project, view, &target, options, |_| {})?;
            println!(
                "{}",
                serde_json::json!({"file": target, "length": length, "width": width, "height": height, "fps": fps, "style": style.id()})
            );
        }
        "--review-workspace" => {
            let surface = args
                .get(2)
                .and_then(|s| s.to_str())
                .unwrap_or("arrangement");
            let size = if args.get(3).is_some_and(|s| s == "compact") {
                [1080., 625.]
            } else {
                [1240., 740.]
            };
            ui::capture_review(arg(1)?, surface, size)?;
        }
        "--score" => {
            let project = project::Project::load(&arg(2)?)?;
            export::score(&arg(1)?, &project, &arg(3)?)?;
        }
        "--notation-model" => {
            let project = project::Project::load(&arg(1)?)?;
            let notes = project.notes.iter().collect::<Vec<_>>();
            serde_json::to_writer(
                std::fs::File::create_new(arg(2)?)?,
                &notation::Layout::new(&project, &notes),
            )?;
        }
        "--library-status" => {
            let root = runtime::workspace(args.get(1).map(PathBuf::from))?;
            let catalog = root.join(".local/projects");
            println!(
                "{}",
                serde_json::json!({"root": root, "catalog": catalog, "projects": project::library(&catalog).len()})
            );
        }
        "--devices" => {
            println!(
                "{}",
                serde_json::json!({"default_input":audio::default_input_name(),"inputs":audio::inputs(),"output_rate":audio::default_output_rate()})
            );
        }
        "--warm-plugin" => {
            let rate = args
                .get(3)
                .and_then(|s| s.to_str())
                .map(str::parse)
                .transpose()?
                .unwrap_or_else(audio::default_output_rate);
            if !(8000..=192000).contains(&rate) {
                bail!("Invalid sample rate");
            }
            audio::warm_plugin(&arg(1)?, &arg(2)?, rate)?;
        }
        _ => launch(args)?,
    }
    Ok(())
}

fn launch(args: Vec<std::ffi::OsString>) -> Result<()> {
    let option = |name: &str| {
        args.windows(2)
            .find(|pair| pair[0] == name)
            .map(|pair| PathBuf::from(&pair[1]))
    };
    let root = runtime::workspace(option("--root"))?;
    ui::launch(root, option("--catalog"), option("--project"))
}
