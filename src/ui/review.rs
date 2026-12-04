//! Isolated, fictional workspace capture for visual and UI-thread timing checks.
use super::*;
use crate::project::{MidiClip, Note};
use anyhow::Context;

pub fn capture(folder: PathBuf, surface: &str, size: [f32; 2]) -> Result<()> {
    std::fs::create_dir(&folder).context("Choose a new review folder")?;
    let surface = surface.to_owned();
    let target = folder.clone();
    let setup = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size(size)
            .with_visible(false)
            .with_active(false),
        renderer: eframe::Renderer::Glow,
        run_and_return: false,
        ..Default::default()
    };
    eframe::run_native(
        "Partlantern review",
        setup,
        Box::new(move |context| {
            style(&context.egui_ctx);
            let mut studio = Studio::new(context.egui_ctx.clone(), folder.clone(), None, None);
            fixture(&mut studio);
            match surface.as_str() {
                "arrangement" => {}
                "score" => {
                    studio.show_export = true;
                    studio.export_panel = ExportPanel::Score;
                }
                "piano" => studio.select_clip(ClipKey::Midi(0), true),
                "falling"
                | "sideways"
                | "video-style"
                | "video-score-wide"
                | "video-monochrome"
                | "video-monochrome-wide" => {
                    studio.show_export = true;
                    if matches!(surface.as_str(), "video-style" | "video-score-wide") {
                        studio.video_style = export::VideoStyle::SheetMusic;
                    } else if matches!(
                        surface.as_str(),
                        "video-monochrome" | "video-monochrome-wide"
                    ) {
                        studio.video_style = export::VideoStyle::Monochrome;
                        studio.piano_video_style = export::VideoStyle::Monochrome;
                    }
                    studio.view = if matches!(
                        surface.as_str(),
                        "sideways" | "video-score-wide" | "video-monochrome-wide"
                    ) {
                        VideoView::Sideways
                    } else {
                        VideoView::Falling
                    };
                }
                _ => return Err("Unknown review surface".into()),
            }
            Ok(Box::new(Capture {
                studio,
                folder,
                began: Instant::now(),
                waiting: false,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    anyhow::ensure!(
        target.join("studio.png").is_file(),
        "The hidden renderer did not return a screenshot"
    );
    Ok(())
}

fn fixture(studio: &mut Studio) {
    let title = "Harbor Sketch";
    let labels = [
        "Harbor Sketch",
        "Amber Lines",
        "Breakwater",
        "Glass Study",
        "Tidal Loop",
        "Night Signal",
    ];
    studio.projects = labels
        .iter()
        .map(|name| LibraryEntry {
            title: name.to_string(),
            file: studio.root.join(format!("{name}.json")),
            folder: if matches!(*name, "Breakwater" | "Glass Study") {
                "Studies".into()
            } else {
                String::new()
            },
        })
        .collect::<Vec<_>>()
        .into();
    studio.path = Some(studio.projects[0].file.clone());
    studio.selected_project.clone_from(&studio.path);
    let track_names = [
        "Felt Piano",
        "Electric Keys",
        "Glass Bell",
        "Bass",
        "Distant Keys",
        "Overtones",
    ];
    studio.project = Project {
        title: title.into(),
        tracks: track_names
            .iter()
            .map(|name| Track {
                name: name.to_string(),
                ..Track::default()
            })
            .collect(),
        notes: (0..track_names.len())
            .flat_map(|track| {
                (0..192).map(move |i| {
                    let start = (i as f64) * 0.28 + track as f64 * 0.05;
                    Note {
                        start,
                        end: start + 0.75,
                        pitch: 48 + (i % 28) as u8,
                        velocity: 66 + (i % 34) as u8,
                        track,
                        bends: vec![],
                    }
                })
            })
            .collect(),
        midi_clips: (0..track_names.len())
            .flat_map(|track| {
                (0..4).map(move |i| MidiClip {
                    track,
                    start: f64::from(i) * 14.,
                    end: f64::from(i + 1) * 14.,
                    name: ["Theme", "Variation", "Lift", "Outro"][i as usize].into(),
                })
            })
            .collect(),
        tempo: 108.,
        ..Project::default()
    };
    studio.render_status = "Ready".into();
}

struct Capture {
    studio: Studio,
    folder: PathBuf,
    began: Instant,
    waiting: bool,
}

impl eframe::App for Capture {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.studio.logic(ctx, frame);
        if self.began.elapsed() > Duration::from_secs(8) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.studio.ui(ui, frame);
        if !self.waiting && self.began.elapsed() > Duration::from_millis(180) {
            self.waiting = true;
            let close = ctx.clone();
            let path = self.folder.join("studio.png");
            let callback = egui::ScreenshotCallback::new(move |image| {
                let rgba: Vec<_> = image
                    .pixels
                    .iter()
                    .flat_map(|color| color.to_array())
                    .collect();
                let [w, h] = image.size;
                let _ =
                    image::save_buffer(&path, &rgba, w as u32, h as u32, image::ColorType::Rgba8);
                close.send_viewport_cmd(ViewportCommand::Close);
            });
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(callback));
        }
    }
}
