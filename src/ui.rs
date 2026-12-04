mod review;
pub use review::capture as capture_review;

use crate::{
    arranger, audio,
    export::{self, Scene, VideoView},
    midi,
    project::{self, AudioClip, AudioTrack, LibraryEntry, Mix, Plugin, Project, Track},
};
use anyhow::{Result, bail};
use eframe::egui::{
    self, Align, Button, Color32, FontId, Frame, Key, Layout, Modifiers, RichText, TextureHandle,
    ViewportBuilder, ViewportCommand, ViewportId, vec2,
};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const NAME: &str = "Partlantern";
pub const AMBER: Color32 = Color32::from_rgb(255, 203, 139);
pub const BASE: Color32 = Color32::from_rgb(20, 20, 33);
pub const SIDEBAR: Color32 = Color32::from_rgb(28, 27, 45);
pub const PANEL: Color32 = Color32::from_rgb(39, 36, 58);
pub const RULER: Color32 = Color32::from_rgb(46, 43, 64);
pub const LINE: Color32 = Color32::from_rgb(67, 59, 83);
pub const TEXT: Color32 = Color32::from_rgb(243, 235, 246);
pub const QUIET: Color32 = Color32::from_rgb(191, 181, 204);
pub const GREEN: Color32 = Color32::from_rgb(133, 222, 194);
pub const RED: Color32 = Color32::from_rgb(238, 138, 139);

pub fn color(track: usize) -> Color32 {
    let [r, g, b] = crate::export::COLORS[track % crate::export::COLORS.len()];
    Color32::from_rgb(r, g, b)
}

pub fn icon() -> egui::IconData {
    let decoded = image::load_from_memory(include_bytes!("../assets/music-tools.png"))
        .expect("application icon")
        .into_rgba8();
    let (width, height) = decoded.dimensions();
    egui::IconData {
        rgba: decoded.into_raw(),
        width,
        height,
    }
}

pub fn launch(root: PathBuf, catalog: Option<PathBuf>, initial: Option<PathBuf>) -> Result<()> {
    let title = std::env::var("MUSIC_TOOLS_WINDOW_TITLE").unwrap_or_else(|_| NAME.into());
    let native = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(&title)
            .with_inner_size([1240., 740.])
            .with_min_inner_size([1080., 625.])
            .with_position([82., 34.])
            .with_icon(icon()),
        ..Default::default()
    };
    eframe::run_native(
        &title,
        native,
        Box::new(move |context| {
            style(&context.egui_ctx);
            Ok(Box::new(Studio::new(
                context.egui_ctx.clone(),
                root,
                catalog,
                initial,
            )))
        }),
    )
    .map_err(|error| anyhow::anyhow!("Could not start the native editor: {error}"))
}

pub(crate) fn style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if cfg!(windows)
        && let Ok(bytes) = std::fs::read("C:/Windows/Fonts/segoeui.ttf")
    {
        fonts
            .font_data
            .insert("Segoe UI".into(), egui::FontData::from_owned(bytes).into());
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "Segoe UI".into());
    }
    if cfg!(windows)
        && let Ok(bytes) = std::fs::read("C:/Windows/Fonts/seguisym.ttf")
    {
        fonts.font_data.insert(
            "Segoe UI Symbol".into(),
            egui::FontData::from_owned(bytes).into(),
        );
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .push("Segoe UI Symbol".into());
    }
    ctx.set_fonts(fonts);
    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = vec2(8., 7.);
    style.spacing.button_padding = vec2(10., 6.);
    style.spacing.interact_size = vec2(36., 28.);
    style.visuals = egui::Visuals::dark();
    style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    style.interaction.selectable_labels = false;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.panel_fill = BASE;
    style.visuals.window_fill = SIDEBAR;
    style.visuals.extreme_bg_color = BASE;
    style.visuals.faint_bg_color = PANEL;
    style.visuals.selection.bg_fill = Color32::from_rgb(89, 63, 78);
    style.visuals.widgets.inactive.weak_bg_fill = PANEL;
    style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1., LINE);
    style.visuals.widgets.hovered.weak_bg_fill = RULER;
    style.visuals.widgets.active.weak_bg_fill = Color32::from_rgb(89, 63, 78);
    style.visuals.widgets.open.weak_bg_fill = RULER;
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(14.));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(13.));
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(12.));
    ctx.set_global_style(style);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipKey {
    Midi(usize),
    Audio(usize, usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ExportPanel {
    #[default]
    Video,
    Score,
    Audio,
}

#[derive(Clone, Copy)]
pub(crate) enum PluginSlot {
    Instrument(usize),
    TrackEffect {
        midi: bool,
        track: usize,
        effect: usize,
    },
    MasterEffect(usize),
}

impl PluginSlot {
    fn get(self, project: &mut Project) -> Option<&mut Plugin> {
        match self {
            Self::Instrument(track) => project.tracks.get_mut(track)?.instrument.as_mut(),
            Self::TrackEffect {
                midi,
                track,
                effect,
            } => {
                let mix = if midi {
                    &mut project.tracks.get_mut(track)?.mix
                } else {
                    &mut project.audio_tracks.get_mut(track)?.mix
                };
                mix.effects.get_mut(effect)?.vst.as_mut()
            }
            Self::MasterEffect(effect) => project.master.effects.get_mut(effect)?.vst.as_mut(),
        }
    }
}

struct PluginEdit {
    slot: PluginSlot,
    original: Plugin,
    child: std::process::Child,
    directory: tempfile::TempDir,
    draft: Option<Plugin>,
    modified: Option<std::time::SystemTime>,
    revision: u64,
    requested: Option<(u64, u64)>,
    ready: Option<(u64, u64)>,
    rendering: bool,
    worker: Option<std::sync::Arc<std::sync::Mutex<Option<audio::AuditionWorker>>>>,
}

impl Drop for PluginEdit {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

enum Update {
    Mix(u64, Result<Vec<audio::Stereo>>),
    Preview(u64, f64, Vec<audio::Stereo>),
    PluginAudition(PathBuf, (u64, u64), Result<Vec<audio::Stereo>>),
    Export(Result<String>),
    Wave(String, Result<Vec<audio::Stereo>>),
}

struct Recording {
    mic: audio::Recorder,
    offset: f64,
    count_in: f64,
    clock: Instant,
    backing: bool,
    started: bool,
    period: Option<f64>,
}

pub struct Studio {
    ctx: egui::Context,
    pub root: PathBuf,
    catalog: PathBuf,
    projects: Arc<Vec<LibraryEntry>>,
    selected_project: Option<PathBuf>,
    folder_edit: Option<(PathBuf, String)>,
    path: Option<PathBuf>,
    pub project: Project,
    dirty: bool,
    pending_open: Option<PathBuf>,
    close_pending: bool,
    allow_close: bool,
    pub clip: Option<ClipKey>,
    pub notes: Vec<usize>,
    pub piano: bool,
    pub detached: bool,
    pub take: usize,
    pub phrase: Option<(f64, f64)>,
    pub grid: f64,
    pub timeline_zoom: f32,
    pub piano_zoom: f32,
    pub piano_scroll: f32,
    pub scroll_pitch: i32,
    pub render_status: String,
    error: Option<String>,
    playing_after_render: bool,
    output: Option<audio::Output>,
    sequence: u64,
    render_version: Arc<AtomicU64>,
    render_worker: Arc<std::sync::Mutex<()>>,
    preview_switch: bool,
    mixing: bool,
    reference: bool,
    pub range: Option<(f64, f64)>,
    repeat: bool,
    pub undo: VecDeque<Project>,
    pub redo: VecDeque<Project>,
    pub plugins: Vec<PathBuf>,
    plugin_edit: Option<PluginEdit>,
    show_reverb: bool,
    reverb_draft: Option<project::Master>,
    show_input: bool,
    show_spectrum: bool,
    show_export: bool,
    export_panel: ExportPanel,
    library_query: String,
    view: VideoView,
    video_colors: export::VideoColors,
    video_style: export::VideoStyle,
    piano_video_style: export::VideoStyle,
    video_preview: Option<LiveVideoPreview>,
    pub record_choice: Option<String>,
    pub input_names: Vec<String>,
    default_input: String,
    channel: usize,
    count_in: u8,
    record_backing: bool,
    record_passes: usize,
    recording: Option<Recording>,
    export_active: bool,
    export_video_progress: Option<Arc<AtomicU64>>,
    pub waveform: Option<(String, Vec<audio::Stereo>)>,
    wave_pending: Option<String>,
    tx: mpsc::Sender<Update>,
    rx: mpsc::Receiver<Update>,
}

#[derive(PartialEq)]
struct VideoPreviewKey {
    view: VideoView,
    style: export::VideoStyle,
    colors: export::VideoColors,
    pixels: [usize; 2],
    duration: f64,
}

struct LiveVideoPreview {
    key: VideoPreviewKey,
    scene: Scene,
    pixels: Vec<u8>,
    signal: Vec<f32>,
    texture: Option<TextureHandle>,
    last_frame: u64,
    displayed_frame: Option<u64>,
}

impl LiveVideoPreview {
    const FPS: f64 = 30.;

    fn new(project: &Project, key: VideoPreviewKey) -> Self {
        let [w, h] = key.pixels;
        let last_frame = ((key.duration * Self::FPS).ceil() as u64).saturating_sub(1);
        Self {
            scene: Scene::new(
                project,
                key.view,
                (w, h),
                last_frame as f64 / Self::FPS,
                key.colors,
                key.style,
            ),
            pixels: vec![0; w * h * 3],
            signal: Vec::with_capacity(Scene::SIGNAL_SAMPLES),
            key,
            texture: None,
            last_frame,
            displayed_frame: None,
        }
    }

    fn paint(
        &mut self,
        ctx: &egui::Context,
        time: f64,
        audio: Option<(&[audio::Stereo], u32)>,
    ) -> egui::TextureId {
        let frame = ((time * Self::FPS).floor() as u64).min(self.last_frame);
        if self.displayed_frame != Some(frame) {
            let time = frame as f64 / Self::FPS;
            let signal = audio.map(|(samples, rate)| {
                let center = audio::seconds(time, rate);
                let first = center.saturating_sub(Scene::SIGNAL_SAMPLES / 2);
                self.signal.clear();
                self.signal.extend(
                    samples
                        .iter()
                        .skip(first)
                        .take(Scene::SIGNAL_SAMPLES)
                        .map(|s| (s[0] + s[1]) * 0.5),
                );
                (self.signal.as_slice(), rate)
            });
            self.scene.paint(&mut self.pixels, time, signal);
            let image = egui::ColorImage::from_rgb(self.key.pixels, &self.pixels);
            let options = egui::TextureOptions::LINEAR;
            if let Some(texture) = &mut self.texture {
                texture.set(image, options);
            } else {
                self.texture = Some(ctx.load_texture("video-preview", image, options));
            }
            self.displayed_frame = Some(frame);
        }
        self.texture.as_ref().unwrap().id()
    }
}

impl Studio {
    fn new(
        ctx: egui::Context,
        root: PathBuf,
        catalog: Option<PathBuf>,
        initial: Option<PathBuf>,
    ) -> Self {
        let catalog = catalog.unwrap_or_else(|| root.join(".local/projects"));
        let projects = project::library(&catalog).into();
        let (tx, rx) = mpsc::channel();
        let mut studio = Self {
            ctx,
            root,
            catalog,
            projects,
            selected_project: None,
            folder_edit: None,
            path: None,
            project: Project::default(),
            dirty: false,
            pending_open: None,
            close_pending: false,
            allow_close: false,
            clip: None,
            notes: Vec::new(),
            piano: false,
            detached: false,
            take: 0,
            phrase: None,
            grid: 4.,
            timeline_zoom: 1.,
            piano_zoom: 1.,
            piano_scroll: 0.,
            scroll_pitch: 0,
            render_status: "".into(),
            error: None,
            playing_after_render: false,
            output: None,
            sequence: 0,
            render_version: Arc::new(AtomicU64::new(0)),
            render_worker: Arc::new(std::sync::Mutex::new(())),
            preview_switch: false,
            mixing: false,
            reference: false,
            range: None,
            repeat: false,
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            plugins: audio::plugin_paths(),
            plugin_edit: None,
            show_reverb: false,
            reverb_draft: None,
            show_input: false,
            show_spectrum: false,
            show_export: false,
            export_panel: ExportPanel::Video,
            library_query: String::new(),
            view: VideoView::default(),
            video_colors: export::VideoColors::default(),
            video_style: export::VideoStyle::default(),
            piano_video_style: export::VideoStyle::default(),
            video_preview: None,
            record_choice: None,
            input_names: Vec::new(),
            default_input: audio::default_input_name(),
            channel: 0,
            count_in: 0,
            record_backing: true,
            record_passes: 4,
            recording: None,
            export_active: false,
            export_video_progress: None,
            waveform: None,
            wave_pending: None,
            tx,
            rx,
        };
        if let Some(path) = initial.or_else(|| studio.projects.first().map(|p| p.file.clone())) {
            studio.open(path);
        }
        #[cfg(debug_assertions)]
        studio.review_surface();
        studio
    }

    #[cfg(debug_assertions)]
    fn review_surface(&mut self) {
        let Ok(surface) = std::env::var("MUSIC_TOOLS_REVIEW_SURFACE") else {
            return;
        };
        match surface.as_str() {
            "piano" | "detached" => {
                if !self.project.regions().is_empty() {
                    self.select_clip(ClipKey::Midi(0), true);
                    self.detached = surface == "detached";
                    self.piano_zoom = 1.55;
                }
            }
            "reverb" => self.show_reverb = true,
            "input" => {
                self.show_input = true;
                self.input_names = audio::inputs();
            }
            "falling" | "sideways" => {
                self.show_export = true;
                self.view = if surface == "sideways" {
                    VideoView::Sideways
                } else {
                    VideoView::Falling
                };
            }
            _ => {}
        }
    }

    pub fn heading(&self) -> String {
        self.project.title.clone()
    }

    pub fn time(&self) -> f64 {
        self.output.as_ref().map_or(0., |audio| audio.time())
    }
    fn playing(&self) -> bool {
        self.output.as_ref().is_some_and(|audio| audio.playing())
    }
    pub fn seek(&mut self, time: f64) {
        if self.recording.is_some() {
            return;
        }
        if self.ensure_output().is_ok() {
            self.output.as_ref().unwrap().seek(time.clamp(0., 300.));
        }
    }

    fn ensure_output(&mut self) -> Result<()> {
        if self.output.is_none() {
            self.output = Some(audio::Output::open()?);
        }
        Ok(())
    }

    fn playback(&mut self) {
        if self.recording.is_some() {
            return;
        }
        if let Err(error) = self.ensure_output() {
            self.fail(error);
            return;
        }
        let output = self.output.as_ref().unwrap();
        if output.playing() {
            output.pause();
            self.playing_after_render = false;
        } else if output.has_audio() {
            output.play();
        } else if self.mixing {
            self.playing_after_render = !self.playing_after_render;
        } else {
            self.playing_after_render = true;
            self.render();
        }
    }

    fn stop(&mut self) {
        if self.recording.is_some() {
            self.end_recording();
        }
        self.playing_after_render = false;
        if let Some(output) = &self.output {
            output.pause();
            output.seek(self.range.filter(|_| self.repeat).map_or(0., |p| p.0));
        }
    }

    fn open_request(&mut self, path: PathBuf) {
        if self.recording.is_some() {
            self.render_status = "Stop recording before switching projects".into();
        } else if self.dirty {
            self.pending_open = Some(path);
        } else {
            self.open(path);
        }
    }

    fn open(&mut self, path: PathBuf) {
        let decoded = Project::load(&path);
        match decoded {
            Ok(mut project) => {
                self.plugin_edit = None;
                self.stop();
                self.selected_project = Some(path.clone());
                self.path = Some(path);
                let history = project.extra.remove("_history").unwrap_or_default();
                let load = |kind: &str| -> VecDeque<Project> {
                    history
                        .get(kind)
                        .and_then(|v| v.as_array())
                        .into_iter()
                        .flatten()
                        .filter_map(|v| serde_json::from_value(v.clone()).ok())
                        .collect()
                };
                self.undo = load("undo");
                self.redo = load("redo");
                self.project = project;
                self.dirty = false;
                self.reference = false;
                self.piano = false;
                self.detached = false;
                self.clip = None;
                self.take = 0;
                self.phrase = None;
                self.notes.clear();
                self.clear_loop();
                self.timeline_zoom = 1.;
                self.video_preview = None;
                if let Some(output) = &self.output {
                    output.clear_audition();
                    output.swap(Vec::new());
                    output.seek(0.);
                }
                self.render();
            }
            Err(error) => self.fail(error),
        }
    }

    fn file_open(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Music Tools project", &["json"])
            .pick_file()
        {
            self.open_request(path);
        }
    }

    fn new_project(&mut self) {
        if self.recording.is_some() {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("project.json")
            .add_filter("Music Tools project", &["json"])
            .save_file()
        else {
            return;
        };
        if path.exists() {
            self.render_status = "Choose a new file name for the project".into();
            return;
        }
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled");
        let title = if title == "project" {
            path.parent()
                .and_then(Path::file_name)
                .and_then(|s| s.to_str())
                .unwrap_or("Untitled")
        } else {
            title
        };
        match (Project {
            title: title.into(),
            ..Project::default()
        })
        .save(&path)
        {
            Ok(()) => {
                self.projects = project::library(&self.catalog).into();
                self.open_request(path);
            }
            Err(error) => self.fail(error),
        }
    }

    fn save(&mut self) -> bool {
        let path = if let Some(path) = &self.path {
            path.clone()
        } else {
            let Some(path) = rfd::FileDialog::new()
                .set_file_name("project.json")
                .add_filter("Music Tools project", &["json"])
                .save_file()
            else {
                return false;
            };
            path
        };
        if let Ok(on_disk) = Project::load(&path) {
            self.project.folder = on_disk.folder;
        }
        let mut saved = self.project.clone();
        if !self.undo.is_empty() || !self.redo.is_empty() {
            saved.extra.insert(
                "_history".into(),
                serde_json::json!({"undo":self.undo,"redo":self.redo}),
            );
        }
        match saved.save(&path) {
            Ok(()) => {
                self.path = Some(path);
                self.dirty = false;
                self.render_status = "Project saved".into();
                self.projects = project::library(&self.catalog).into();
                true
            }
            Err(error) => {
                self.fail(error);
                false
            }
        }
    }

    pub fn update(&mut self, action: impl FnOnce(&mut Project), message: &str) {
        if self.recording.is_some() {
            return;
        }
        let before = self.project.clone();
        action(&mut self.project);
        match self.project.validate() {
            Ok(()) => {
                self.undo.push_back(before);
                if self.undo.len() > 12 {
                    self.undo.pop_front();
                }
                self.redo.clear();
                self.dirty = true;
                self.video_preview = None;
                self.render_status = message.into();
                self.reference = false;
                self.render();
            }
            Err(error) => {
                self.project = before;
                self.render_status = error.to_string();
            }
        }
    }

    fn history(&mut self, redo: bool) {
        if self.recording.is_some() {
            return;
        }
        let (source, target) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(mut project) = source.pop_back() {
            if let Some(path) = &self.path {
                project.relocate_assets_for(path);
            }
            project.folder.clone_from(&self.project.folder);
            target.push_back(std::mem::replace(&mut self.project, project));
            self.dirty = true;
            self.clip = None;
            self.notes.clear();
            self.piano = false;
            self.video_preview = None;
            self.reference = false;
            self.render();
        }
    }

    fn render(&mut self) {
        self.sequence += 1;
        self.mixing = true;
        let seq = self.sequence;
        self.render_version.store(seq, Ordering::Release);
        let version = self.render_version.clone();
        let worker = self.render_worker.clone();
        let _ = self.ensure_output();
        if let Some(output) = &self.output {
            output.clear_audition();
        }
        let rate = self
            .output
            .as_ref()
            .map_or(audio::EXPORT_RATE, |out| out.rate);
        let project = self.project.clone();
        let root = self.root.clone();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let reference = self.reference;
        let preview = std::mem::take(&mut self.preview_switch) && self.playing() && !reference;
        let at = self.time();
        let window = if preview {
            let limit = project.length().max(at + 0.25);
            let (start, end) = self
                .range
                .filter(|(a, b)| self.repeat && b - a <= 9.)
                .unwrap_or((at, at + 7.));
            Some(((start - 0.6).max(0.), end.min(limit)))
        } else {
            None
        };
        std::thread::spawn(move || {
            if let Some((start, end)) = window
                && end - start >= 0.05
                && let Ok(samples) = audio::render_preview(&root, &project, rate, start, end)
                && version.load(Ordering::Acquire) == seq
            {
                let _ = tx.send(Update::Preview(seq, start, samples));
                ctx.request_repaint();
            }
            // Let the current render finish and reuse its stems. Queued edits
            // that have since been superseded never start a second render.
            let _current = worker.lock().unwrap_or_else(|error| error.into_inner());
            if version.load(Ordering::Acquire) != seq {
                return;
            }
            let result = if reference {
                audio::decode(&root.join(&project.source_file), rate, None)
            } else {
                audio::render_isolated(&root, &project, rate)
            };
            let _ = tx.send(Update::Mix(seq, result));
            ctx.request_repaint();
        });
    }

    pub fn fail(&mut self, error: impl std::fmt::Display) {
        self.error = Some(error.to_string());
    }

    pub fn select_clip(&mut self, key: ClipKey, open: bool) {
        if self.clip != Some(key) {
            self.notes.clear();
            self.take = 0;
            self.phrase = None;
            self.scroll_pitch = 0;
            self.piano_zoom = 1.;
            self.piano_scroll = 0.;
            self.clip = Some(key);
        }
        if open {
            self.piano = true;
        }
        if self.piano && matches!(key, ClipKey::Audio(..)) {
            self.load_wave();
        }
    }

    pub fn active_audio(&self) -> Option<AudioClip> {
        let Some(ClipKey::Audio(index, clip)) = self.clip else {
            return None;
        };
        let track = self.project.audio_tracks.get(index)?;
        if self.take > 0 {
            track.takes.get(self.take - 1).cloned()
        } else {
            track.active().get(clip).cloned()
        }
    }

    pub fn load_wave(&mut self) {
        let Some(clip) = self.active_audio() else {
            return;
        };
        let key = format!("{}:{}:{}", clip.file, clip.trim_start, clip.duration);
        if self.waveform.as_ref().is_some_and(|(have, _)| have == &key)
            || self.wave_pending.as_ref() == Some(&key)
        {
            return;
        }
        self.waveform = None;
        self.wave_pending = Some(key.clone());
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let path = self.root.join(clip.file);
        std::thread::spawn(move || {
            let decoded = audio::decode(&path, 8000, Some((clip.trim_start, clip.duration)));
            let _ = tx.send(Update::Wave(key, decoded));
            ctx.request_repaint();
        });
    }

    pub fn round(&self, t: f64) -> f64 {
        if self.grid == 0. {
            t.max(0.)
        } else {
            let spacing = self.project.beat() / self.grid;
            ((t / spacing).round() * spacing).max(0.)
        }
    }

    pub fn loop_range(&mut self, a: f64, b: f64) {
        if self.recording.is_some() {
            return;
        }
        let (a, b) = (a.min(b), a.max(b));
        if b - a >= 0.05 - 1e-9 {
            self.range = Some((a, b));
            self.repeat = true;
            if let Some(output) = &self.output {
                output.set_loop(self.range);
                if !(a..b).contains(&output.time()) {
                    output.seek(a);
                }
            }
        }
    }

    pub(crate) fn loop_enabled(&self) -> bool {
        self.repeat
    }

    pub fn clear_loop(&mut self) {
        self.range = None;
        self.repeat = false;
        if let Some(output) = &self.output {
            output.set_loop(None);
        }
    }

    pub fn loop_track(&mut self, midi: bool, track: usize) {
        let ranges: Vec<_> = if midi {
            self.project
                .regions()
                .iter()
                .filter(|clip| clip.track == track)
                .map(|c| (c.start, c.end))
                .collect()
        } else {
            self.project
                .audio_tracks
                .get(track)
                .into_iter()
                .flat_map(|track| track.active())
                .map(|c| (c.start, c.end()))
                .collect()
        };
        if !ranges.is_empty() {
            let (start, end) = ranges
                .into_iter()
                .fold((300_f64, 0_f64), |(a, b), (start, end)| {
                    (a.min(start), b.max(end))
                });
            self.loop_range(start, end);
        }
    }

    fn toggle_loop(&mut self) {
        if self.repeat {
            self.repeat = false;
            if let Some(output) = &self.output {
                output.set_loop(None);
            }
            return;
        }
        let selected = match self.clip {
            Some(ClipKey::Midi(index)) => self
                .project
                .regions()
                .get(index)
                .map(|clip| (clip.start, clip.end)),
            Some(ClipKey::Audio(track, index)) => self
                .project
                .audio_tracks
                .get(track)
                .and_then(|t| t.active().get(index))
                .map(|c| (c.start, c.end())),
            None => None,
        };
        let span = self
            .range
            .or(selected)
            .unwrap_or((0., self.project.length()));
        self.loop_range(span.0, span.1);
    }

    pub fn instrument_menu(&mut self, ui: &mut egui::Ui, index: usize) {
        if self.project.tracks[index].instrument.is_some() {
            if ui.button("Edit plug-in…").clicked() {
                self.open_plugin(PluginSlot::Instrument(index));
                ui.close();
            }
            ui.separator();
        }
        for &(voice, label) in project::VOICES {
            if ui.button(label).clicked() {
                self.preview_switch = true;
                self.update(
                    |p| {
                        let track = &mut p.tracks[index];
                        track.voice = voice.into();
                        track.instrument = None;
                        track.extra.remove("soundfont");
                    },
                    label,
                );
                ui.close();
            }
        }
        let grand = ".local/instruments/yamaha-grand-lite.sf2";
        if self.root.join(grand).is_file() && ui.button("Yamaha Grand").clicked() {
            self.preview_switch = true;
            self.update(
                |p| {
                    p.tracks[index].instrument = None;
                    p.tracks[index]
                        .extra
                        .insert("soundfont".into(), serde_json::json!(grand));
                },
                "Yamaha Grand",
            );
            ui.close();
        }
        ui.separator();
        egui::ScrollArea::vertical()
            .max_height(270.)
            .show(ui, |ui| {
                for path in self.plugins.clone() {
                    let name = project::plugin_label(&path);
                    if name == "NeuralNote" {
                        continue;
                    }
                    if ui.button(format!("{name}  ·  VST3")).clicked() {
                        self.select_instrument(index, &path);
                        ui.close();
                    }
                }
            });
        if ui.button("Browse VST3…").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("VST3", &["vst3"])
                .pick_file()
            {
                self.select_instrument(index, &path);
            }
            ui.close();
        }
    }

    fn select_instrument(&mut self, index: usize, path: &Path) {
        let label = project::plugin_label(path);
        self.preview_switch = true;
        self.update(
            |p| {
                p.tracks[index].instrument = Some(Plugin {
                    path: path.to_string_lossy().into(),
                    ..Plugin::default()
                });
                p.tracks[index].extra.remove("soundfont");
            },
            &label,
        );
    }

    pub(crate) fn open_plugin(&mut self, slot: PluginSlot) {
        if self.plugin_edit.is_some() {
            self.render_status = "Close the current plug-in settings window first".into();
            return;
        }
        let Some(original) = slot.get(&mut self.project).cloned() else {
            return;
        };
        let launch = || -> Result<PluginEdit> {
            let directory = tempfile::tempdir()?;
            let input = directory.path().join("plugin.json");
            serde_json::to_writer(std::fs::File::create_new(&input)?, &original)?;
            let log = std::fs::File::create_new(directory.path().join("error.txt"))?;
            let child = audio::command(std::env::current_exe()?)
                .current_dir(&self.root)
                .arg("--vst-editor")
                .arg(&input)
                .arg(directory.path().join("result.json"))
                .arg(directory.path().join("draft.json"))
                .stderr(log)
                .spawn()?;
            let worker = match (slot, &self.output) {
                (PluginSlot::Instrument(index), Some(output)) if !audio::uses_bridge(&original) => {
                    audio::AuditionWorker::launch(&self.root, &original, output.rate, index)
                        .ok()
                        .map(|worker| std::sync::Arc::new(std::sync::Mutex::new(Some(worker))))
                }
                _ => None,
            };
            Ok(PluginEdit {
                slot,
                original,
                child,
                directory,
                draft: None,
                modified: None,
                revision: 0,
                requested: None,
                ready: None,
                rendering: false,
                worker,
            })
        };
        match launch() {
            Ok(edit) => {
                self.plugin_edit = Some(edit);
                self.ctx.request_repaint();
            }
            Err(error) => self.fail(error),
        }
    }

    fn poll_plugin(&mut self, ctx: &egui::Context) -> Result<()> {
        let Some(edit) = &mut self.plugin_edit else {
            return Ok(());
        };
        let Some(status) = edit.child.try_wait()? else {
            ctx.request_repaint_after(std::time::Duration::from_millis(75));
            let path = edit.directory.path().join("draft.json");
            if let Ok(modified) = path.metadata().and_then(|meta| meta.modified())
                && edit.modified != Some(modified)
            {
                let draft: Plugin = serde_json::from_reader(std::fs::File::open(path)?)?;
                edit.modified = Some(modified);
                if draft.path == edit.original.path && edit.draft.as_ref() != Some(&draft) {
                    edit.draft = Some(draft);
                    edit.revision += 1;
                }
            }
            let request = (edit.revision, self.sequence);
            if !edit.rendering
                && edit.requested != Some(request)
                && !self.reference
                && self.output.as_ref().is_some_and(audio::Output::has_audio)
                && edit
                    .slot
                    .get(&mut self.project)
                    .is_some_and(|plugin| *plugin == edit.original)
                && let Some(settings) = edit.draft.clone()
            {
                let mut project = self.project.clone();
                *edit.slot.get(&mut project).expect("verified plug-in slot") = settings;
                edit.requested = Some(request);
                edit.rendering = true;
                let rate = self.output.as_ref().unwrap().rate;
                let token = edit.directory.path().to_owned();
                let root = self.root.clone();
                let tx = self.tx.clone();
                let ctx = ctx.clone();
                let worker = edit.worker.clone();
                std::thread::spawn(move || {
                    let preview = worker.and_then(|worker| {
                        let mut worker = worker.lock().ok()?;
                        match worker.as_mut()?.render(&project) {
                            Ok(samples) => Some(samples),
                            Err(_) => {
                                *worker = None;
                                None
                            }
                        }
                    });
                    let result =
                        preview.map_or_else(|| audio::render_audition(&root, &project, rate), Ok);
                    let _ = tx.send(Update::PluginAudition(token, request, result));
                    ctx.request_repaint();
                });
            }
            return Ok(());
        };
        let edit = self.plugin_edit.take().expect("finished plug-in editor");
        let result = edit.directory.path().join("result.json");
        let settings: Result<Option<Plugin>> = if status.success() && result.is_file() {
            (|| Ok(Some(serde_json::from_reader(std::fs::File::open(result)?)?)))()
        } else {
            Ok(None)
        };
        let saved = settings.as_ref().ok().and_then(Option::as_ref);
        let applies = saved.is_some_and(|settings| {
            self.recording.is_none()
                && settings.path == edit.original.path
                && edit
                    .slot
                    .get(&mut self.project)
                    .is_some_and(|plugin| *plugin == edit.original)
        });
        if let Some(output) = &self.output {
            if applies
                && edit.ready == Some((edit.revision, self.sequence))
                && saved == edit.draft.as_ref()
            {
                output.apply_audition();
            } else {
                output.clear_audition();
            }
        }
        if !status.success() {
            let log = std::fs::read_to_string(edit.directory.path().join("error.txt"))
                .unwrap_or_default();
            anyhow::bail!("Plug-in editor closed with {status}. {}", log.trim());
        }
        if let Some(settings) = settings? {
            if applies {
                self.preview_switch = true;
                self.update(
                    |project| {
                        if let Some(plugin) = edit.slot.get(project) {
                            *plugin = settings;
                        }
                    },
                    "Plug-in settings applied",
                );
            } else {
                self.render_status = "The plug-in changed while its editor was open".into();
            }
        }
        Ok(())
    }

    pub fn import_file(&mut self, new_project: bool) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter(
                "MIDI and audio",
                &["mid", "midi", "wav", "mp3", "flac", "ogg", "m4a", "mp4"],
            )
            .pick_file()
        else {
            return;
        };
        let is_midi = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mid") || e.eq_ignore_ascii_case("midi"));
        if is_midi {
            match midi::read(&path) {
                Ok(incoming) if new_project && !self.dirty => {
                    self.stop();
                    self.path = None;
                    self.reference = false;
                    self.clip = None;
                    self.update(|project| *project = incoming, "MIDI imported");
                }
                Ok(incoming) => {
                    let at = self.time();
                    if self.project.tracks.len() + incoming.tracks.len() > 16
                        || at + incoming.length() > 300.
                    {
                        self.render_status = "MIDI does not fit the current arrangement".into();
                        return;
                    }
                    self.update(
                        |p| {
                            let offset = p.tracks.len();
                            p.tracks.extend(incoming.tracks);
                            p.notes.extend(incoming.notes.into_iter().map(|mut n| {
                                n.track += offset;
                                n.start += at;
                                n.end += at;
                                n
                            }));
                            p.sustain.extend(incoming.sustain.into_iter().map(|mut s| {
                                s.track += offset;
                                s.time += at;
                                s
                            }));
                        },
                        "MIDI added",
                    );
                }
                Err(error) => self.fail(error),
            }
        } else {
            match audio::decode(&path, 8000, None) {
                Ok(data) if !data.is_empty() => {
                    let start = self.time().min(299.99);
                    let duration = data.len() as f64 / 8000.;
                    let filename = path.to_string_lossy().into_owned();
                    let name = path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let clip = AudioClip {
                        file: filename,
                        start,
                        duration: duration.min(300. - start),
                        source_duration: duration,
                        trim_start: 0.,
                    };
                    self.update(
                        |p| {
                            p.audio_tracks.push(AudioTrack {
                                name,
                                source: clip,
                                clips: None,
                                takes: Vec::new(),
                                mix: Mix::default(),
                            })
                        },
                        "Audio imported",
                    );
                }
                Ok(_) => self.render_status = "No audio found".into(),
                Err(error) => self.fail(error),
            }
        }
    }

    pub fn convert_phrase(&mut self) {
        let Some(clip) = self.active_audio() else {
            return;
        };
        let (start, end) = self.phrase.unwrap_or((clip.start, clip.end()));
        let Some((python, entry)) = crate::runtime::voice_midi(&self.root) else {
            self.render_status = "Set up Voice MIDI to convert a vocal phrase".into();
            return;
        };
        let range = format!(
            "{:.7}:{:.7}",
            clip.trim_start + start - clip.start,
            clip.trim_start + end - clip.start
        );
        let outcome = (|| -> Result<Project> {
            let temp = tempfile::tempdir()?;
            let midi_path = temp.path().join("Vocal melody.mid");
            let command = audio::command(python)
                .arg(entry)
                .arg("transcribe")
                .arg(self.root.join(&clip.file))
                .args(["--range", &range, "-o"])
                .arg(&midi_path)
                .output()?;
            if !command.status.success() {
                bail!("{}", String::from_utf8_lossy(&command.stderr));
            }
            midi::read(&midi_path)
        })();
        match outcome {
            Ok(mut incoming) => {
                let offset = self.project.tracks.len();
                for item in &mut incoming.tracks {
                    item.mix.mute = true;
                }
                self.update(
                    |p| {
                        p.tracks.extend(incoming.tracks);
                        p.notes.extend(incoming.notes.into_iter().map(|mut n| {
                            n.track += offset;
                            n.start += start;
                            n.end += start;
                            n
                        }));
                    },
                    "Vocal melody added",
                );
            }
            Err(error) => self.fail(error),
        }
    }

    fn start_recording(&mut self) {
        if self.recording.is_some() {
            self.end_recording();
            return;
        }
        if self.project.audio_tracks.len() >= 24 {
            self.render_status = "There are already 24 audio tracks".into();
            return;
        }
        let setup = audio::Recorder::open(self.record_choice.as_deref(), self.channel);
        match setup {
            Ok(mic) => {
                let offset = self
                    .range
                    .filter(|_| self.repeat)
                    .map_or(self.time(), |range| range.0);
                let period = self.range.filter(|_| self.repeat).map(|(a, b)| b - a);
                let count_in = f64::from(self.count_in) * self.project.bar();
                let backing =
                    self.record_backing && self.output.as_ref().is_some_and(|o| o.has_audio());
                if let Some(output) = &self.output {
                    output.pause();
                    output.seek(offset);
                }
                self.render_status = format!("Opening {}", mic.name);
                self.recording = Some(Recording {
                    mic,
                    offset,
                    count_in,
                    clock: Instant::now(),
                    backing,
                    started: false,
                    period,
                });
            }
            Err(error) => self.fail(error),
        }
    }

    fn end_recording(&mut self) {
        let Some(recording) = self.recording.take() else {
            return;
        };
        if let Some(output) = &self.output {
            output.pause();
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let file = self
            .root
            .join(".local/takes")
            .join(format!("take-{stamp}.wav"));
        let usable =
            recording.mic.count() as f64 / f64::from(recording.mic.rate) - recording.count_in;
        if usable < 0.002 {
            self.render_status = "No audio was recorded".into();
            return;
        }
        match recording.mic.finish(&file, recording.count_in) {
            Ok(duration) => {
                let period = recording.period.unwrap_or(duration);
                let mut takes = Vec::new();
                for pass in 0..self.record_passes.max(1) {
                    let trim = pass as f64 * period;
                    let size = (duration - trim).min(period).min(300. - recording.offset);
                    if size < 0.002 {
                        break;
                    }
                    takes.push(AudioClip {
                        file: file.to_string_lossy().into(),
                        start: recording.offset,
                        duration: size,
                        source_duration: duration,
                        trim_start: trim,
                    });
                }
                if let Some(source) = takes.first().cloned() {
                    let row = self.project.audio_tracks.len();
                    self.update(
                        |p| {
                            p.audio_tracks.push(AudioTrack {
                                name: format!("Vocal {}", row + 1),
                                source,
                                clips: None,
                                takes,
                                mix: Mix {
                                    gain_db: -6.,
                                    ..Mix::default()
                                },
                            })
                        },
                        "Recording saved",
                    );
                    self.select_clip(ClipKey::Audio(row, 0), true);
                }
            }
            Err(error) => self.fail(error),
        }
    }

    fn show_video(&mut self) {
        if self.reference {
            if let Some(output) = &self.output {
                output.pause();
                output.swap(Vec::new());
            }
            self.playing_after_render = false;
            self.reference = false;
            self.render();
        }
        self.show_export = true;
    }

    fn export_dialog(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let room = ctx.content_rect();
        let width = (room.width() - 64.).clamp(380., 548.);
        let height = (room.height() - 318.).clamp(92., 314.);
        let outer_width = width + 34.;
        let window_id = egui::Id::unique("partlantern-export");
        let position = room.center();
        egui::Window::new("Export")
            .id(window_id)
            .open(&mut open)
            .collapsible(false)
            .movable(true)
            .default_pos(egui::pos2(
                position.x - outer_width * 0.5,
                (position.y - 266.).max(room.top() + 10.),
            ))
            .constrain_to(room.shrink2(vec2(8., 14.)))
            .resizable(false)
            .min_width(outer_width)
            .default_width(outer_width)
            .max_width(outer_width)
            .title_frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(14, 8)),
            )
            .frame(Frame::window(&ctx.global_style()).inner_margin(16))
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    for (panel, label) in [
                        (ExportPanel::Video, "Video"),
                        (ExportPanel::Score, "Sheet music"),
                        (ExportPanel::Audio, "Audio & MIDI"),
                    ] {
                        ui.selectable_value(&mut self.export_panel, panel, label);
                    }
                });
                ui.separator();
                if self.export_panel != ExportPanel::Video {
                    self.export_formats(ui);
                    return;
                }
                let size = match self.view {
                    VideoView::Falling => vec2(height * 9. / 16., height),
                    VideoView::Sideways => {
                        let wide = (width - 24.).min(height * 16. / 9.);
                        vec2(wide, wide * 9. / 16.)
                    }
                };
                ui.horizontal(|ui| {
                    ui.label("Orientation");
                    for (view, name) in [
                        (VideoView::Falling, "Portrait"),
                        (VideoView::Sideways, "Landscape"),
                    ] {
                        ui.selectable_value(&mut self.view, view, name);
                    }
                });
                ui.horizontal(|ui| {
                    let sheet = self.video_style == export::VideoStyle::SheetMusic;
                    ui.label("Type");
                    egui::ComboBox::from_id_salt("video-type")
                        .selected_text(if sheet { "Sheet music" } else { "Piano" })
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(!sheet, "Piano").clicked() {
                                self.video_style = self.piano_video_style;
                            }
                            if ui.selectable_label(sheet, "Sheet music").clicked() {
                                self.video_style = export::VideoStyle::SheetMusic;
                            }
                        });
                    if self.video_style != export::VideoStyle::SheetMusic {
                        ui.label("Style");
                        egui::ComboBox::from_id_salt("video-style")
                            .selected_text(self.video_style.label())
                            .show_ui(ui, |ui| {
                                for style in
                                    [export::VideoStyle::Stage, export::VideoStyle::Monochrome]
                                {
                                    if ui
                                        .selectable_value(
                                            &mut self.video_style,
                                            style,
                                            style.label(),
                                        )
                                        .clicked()
                                    {
                                        self.piano_video_style = style;
                                    }
                                }
                            });
                    }
                    ui.label("Notes");
                    egui::ComboBox::from_id_salt("video-note-colors")
                        .selected_text(self.video_colors.label())
                        .show_ui(ui, |ui| {
                            for mode in [export::VideoColors::Gradient, export::VideoColors::Solid]
                            {
                                ui.selectable_value(&mut self.video_colors, mode, mode.label());
                            }
                        });
                });
                let mix = self
                    .output
                    .as_ref()
                    .filter(|_| !self.mixing && !self.reference)
                    .map(|output| (output.samples(), output.rate));
                let duration = mix
                    .as_ref()
                    .filter(|(samples, _)| !samples.is_empty())
                    .map_or(self.project.length(), |(samples, rate)| {
                        samples.len() as f64 / f64::from(*rate)
                    });
                let time = self.time().min(duration);
                let dpi = ctx.pixels_per_point().clamp(1., 1.5);
                let key = VideoPreviewKey {
                    view: self.view,
                    style: self.video_style,
                    colors: self.video_colors,
                    pixels: [
                        (size.x * dpi).round() as usize,
                        (size.y * dpi).round() as usize,
                    ],
                    duration,
                };
                if self
                    .video_preview
                    .as_ref()
                    .is_none_or(|preview| preview.key != key)
                {
                    self.video_preview = Some(LiveVideoPreview::new(&self.project, key));
                }
                let signal = mix
                    .as_ref()
                    .filter(|_| self.video_style == export::VideoStyle::Monochrome)
                    .map(|(samples, rate)| (samples.as_slice(), *rate));
                let texture = self
                    .video_preview
                    .as_mut()
                    .unwrap()
                    .paint(ctx, time, signal);
                let (stage, _) =
                    ui.allocate_exact_size(vec2(width, height + 14.), egui::Sense::hover());
                ui.painter().rect_filled(stage, 7., BASE);
                ui.painter().rect_stroke(
                    stage,
                    7.,
                    egui::Stroke::new(1., LINE),
                    egui::StrokeKind::Inside,
                );
                ui.painter().image(
                    texture,
                    egui::Rect::from_center_size(stage.center(), size),
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                    Color32::WHITE,
                );

                let playing = self.playing();
                ui.horizontal(|ui| {
                    let play = if playing {
                        "Pause"
                    } else if self.playing_after_render {
                        "Cancel"
                    } else {
                        "Play"
                    };
                    let enabled = self.recording.is_none() && duration > 0.;
                    if ui
                        .add_enabled(enabled, Button::new(play).min_size(vec2(58., 26.)))
                        .clicked()
                    {
                        if self.reference {
                            self.show_video();
                        }
                        self.playback();
                    }
                    let clock = |seconds: f64| {
                        let ticks = (seconds * 10.).round() as u64;
                        format!("{:02}:{:02}.{}", ticks / 600, ticks / 10 % 60, ticks % 10)
                    };
                    let time_readout = format!("{} / {}", clock(time), clock(duration));
                    let font = egui::TextStyle::Monospace.resolve(ui.style());
                    let clock_width = ui.fonts_mut(|fonts| {
                        fonts
                            .layout_no_wrap(time_readout.clone(), font, TEXT)
                            .size()
                            .x
                    });
                    ui.spacing_mut().slider_width =
                        (ui.available_width() - clock_width - ui.spacing().item_spacing.x - 4.)
                            .max(36.);
                    let mut position = time;
                    let scrub = egui::Slider::new(&mut position, 0. ..=duration).show_value(false);
                    if ui
                        .add_enabled(enabled, scrub)
                        .on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal)
                        .on_hover_text("Seek through the project")
                        .changed()
                    {
                        self.seek(position);
                    }
                    ui.add(egui::Label::new(RichText::new(time_readout).monospace()).extend());
                });
                if playing {
                    ctx.request_repaint_after(Duration::from_secs_f64(1. / LiveVideoPreview::FPS));
                }
                if self.playing_after_render && !playing {
                    ui.label("Preparing project audio…");
                }
                ui.separator();
                self.export_action(ui, "Save MP4…", "video", true);
            });
        if let Some(title) = ctx.read_response(window_id.with("__title_click")) {
            let cursor = if title.dragged() {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            };
            title.on_hover_and_drag_cursor(cursor);
        }
        if ctx.top_layer_id() == Some(egui::LayerId::new(egui::Order::Middle, window_id))
            && !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape))
        {
            open = false;
        }
        self.show_export &= open;
        if !self.show_export || self.export_panel != ExportPanel::Video {
            self.video_preview = None;
        }
    }

    fn export_action(&mut self, ui: &mut egui::Ui, label: &str, kind: &str, primary: bool) {
        let text = RichText::new(label).strong();
        let button = if primary {
            Button::new(text.color(BASE)).fill(AMBER)
        } else {
            Button::new(text)
        };
        let button = button.min_size(vec2(96., 34.));
        let has_notes = !self.project.notes.is_empty();
        let score = matches!(kind, "pdf" | "score");
        if ui
            .add_enabled(!self.export_active && (!score || has_notes), button)
            .on_disabled_hover_text(if score && !has_notes {
                "Add MIDI notes to export a score."
            } else {
                "An export is running."
            })
            .clicked()
        {
            self.run_export(kind);
        }
    }

    fn export_formats(&mut self, ui: &mut egui::Ui) {
        let score = self.export_panel == ExportPanel::Score;
        ui.label(
            RichText::new(if score {
                "Printable score"
            } else {
                "Audio and MIDI files"
            })
            .size(19.)
            .strong(),
        );
        if score {
            ui.label(
                RichText::new(
                    "PDF for printing and sharing. MusicXML for editing in a notation app.",
                )
                .color(QUIET),
            );
            let (beats, beat_type) = self.project.meter.unwrap_or((4, 4));
            let details = format!(
                "{} notes · {}/{} · {:.0} BPM",
                self.project.notes.len(),
                beats,
                beat_type,
                self.project.tempo
            );
            ui.label(RichText::new(details).monospace().color(AMBER));
            ui.add_space(5.);
            ui.horizontal(|ui| {
                self.export_action(ui, "Save PDF…", "pdf", true);
                self.export_action(ui, "Save MusicXML…", "score", false);
            });
        } else {
            ui.horizontal(|ui| {
                self.export_action(ui, "Save WAV…", "wave", true);
                self.export_action(ui, "Save MP3…", "mp3", false);
                self.export_action(ui, "Save MIDI…", "midi", false);
            });
        }
    }

    fn run_export(&mut self, kind: &str) {
        if self.export_active {
            return;
        }
        let extension = match kind {
            "video" => "mp4",
            "wave" => "wav",
            "mp3" => "mp3",
            "midi" => "mid",
            "pdf" => "pdf",
            _ => "musicxml",
        };
        let name = format!("{}.{}", self.project.title, extension);
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(&name)
            .add_filter(extension, &[extension])
            .save_file()
        else {
            return;
        };
        self.export_to(kind, path);
    }

    fn export_to(&mut self, kind: &str, path: PathBuf) {
        self.export_active = true;
        self.show_export = false;
        let progress = (kind == "video").then(|| Arc::new(AtomicU64::new(0)));
        self.export_video_progress = progress.clone();
        self.render_status = "Exporting…".into();
        let kind = kind.to_owned();
        let root = self.root.clone();
        let project = self.project.clone();
        let view = self.view;
        let colors = self.video_colors;
        let style = self.video_style;
        let prepared_mix = self
            .output
            .as_ref()
            .filter(|out| {
                !self.mixing
                    && !self.reference
                    && self.plugin_edit.is_none()
                    && out.rate == audio::EXPORT_RATE
            })
            .map(|out| out.samples())
            .filter(|samples| !samples.is_empty());
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<String> {
                match kind.as_str() {
                    "video" => {
                        export::video_with(
                            &root,
                            &project,
                            view,
                            &path,
                            export::VideoOptions {
                                colors,
                                style,
                                prepared_mix,
                                ..Default::default()
                            },
                            |fraction| {
                                if let Some(progress) = &progress {
                                    progress.store((fraction * 10_000.) as u64, Ordering::Relaxed);
                                    ctx.request_repaint();
                                }
                            },
                        )?;
                    }
                    "wave" => audio::wav(
                        &path,
                        &audio::render_isolated(&root, &project, audio::EXPORT_RATE)?,
                        audio::EXPORT_RATE,
                        true,
                    )?,
                    "mp3" => export::mp3(&root, &project, &path, audio::EXPORT_RATE)?,
                    "midi" => midi::write(&project, &path)?,
                    "pdf" | "score" => export::score(&root, &project, &path)?,
                    _ => bail!("Unknown export format"),
                }
                Ok(format!(
                    "Saved {}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ))
            })();
            let _ = tx.send(Update::Export(result));
            ctx.request_repaint();
        });
    }

    fn keyboard(&mut self, context: &egui::Context) {
        if context.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && (self.dirty || self.recording.is_some())
        {
            context.send_viewport_cmd(ViewportCommand::CancelClose);
            self.close_pending = true;
        }
        if self.pending_open.is_some() || self.close_pending || self.folder_edit.is_some() {
            return;
        }
        if !context.text_edit_focused()
            && context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space))
        {
            self.playback();
        }
        if !context.text_edit_focused()
            && context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::L))
        {
            self.toggle_loop();
        }
        if context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.save();
        }
        if context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::O)) {
            self.file_open();
        }
        if context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
            self.history(false);
        }
        if context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Y)) {
            self.history(true);
        }
        if context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R)) {
            self.start_recording();
        }
        if context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::E)) && self.clip.is_some() {
            self.piano = !self.piano;
        }
        if !context.text_edit_focused()
            && context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete))
        {
            if self.piano && !self.notes.is_empty() {
                let selected = self.notes.clone();
                self.update(
                    |p| {
                        let mut position = 0;
                        p.notes.retain(|_| {
                            let keep = !selected.contains(&position);
                            position += 1;
                            keep
                        });
                    },
                    "Notes removed",
                );
                self.notes.clear();
            } else if let Some(clip) = self.clip {
                arranger::delete_clip(self, clip);
            }
        }
        if context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if self.recording.is_some() {
                self.end_recording();
            } else if self.playing() {
                self.stop();
            }
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            let preparing = self.mixing && self.output.as_ref().is_none_or(|out| !out.has_audio());
            let play = if self.playing() {
                "Pause"
            } else if self.playing_after_render {
                "Cancel queue"
            } else if preparing {
                "Queue play"
            } else {
                "Play"
            };
            if ui
                .add_sized(
                    [92., 32.],
                    Button::new(RichText::new(play).color(BASE).strong()).fill(GREEN),
                )
                .on_hover_text("Space")
                .clicked()
            {
                self.playback();
            }
            if ui
                .add_sized([60., 32.], Button::new("Stop"))
                .on_hover_text("Esc")
                .clicked()
            {
                self.stop();
            }
            let record_label = if self.recording.is_some() {
                "Finish take"
            } else {
                "Record"
            };
            if ui
                .add_sized(
                    [104., 32.],
                    Button::new(RichText::new(record_label).color(RED)),
                )
                .on_hover_text("Ctrl+R")
                .clicked()
            {
                self.start_recording();
            }
            if ui.add_sized([58., 32.], Button::new("Input")).clicked() {
                self.show_input = !self.show_input;
                if self.show_input {
                    self.input_names = audio::inputs();
                    self.default_input = audio::default_input_name();
                }
            }
            if ui.add_sized([60.,32.],Button::new("Loop").selected(self.repeat))
                .on_hover_text("L · Loop the selected clip or project. Shift-drag the ruler to choose a range.")
                .clicked() {self.toggle_loop();}
            ui.separator();
            let time = self.time();
            let clock = format!("{:02}:{:05.2}", time as u32 / 60, time % 60.);
            ui.label(RichText::new(clock).monospace().color(GREEN).size(16.));
            if preparing {
                ui.spinner();
                ui.label(if self.playing_after_render { "Playback queued" } else { "Preparing mix…" });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_sized([92., 32.], Button::new(RichText::new("Export…").strong().color(BASE)).fill(AMBER)).clicked() {
                    self.show_video();
                }
                if ui.add_sized([77., 32.], Button::new("Reverb")).clicked() {
                    self.show_reverb = !self.show_reverb;
                }
                if ui
                    .add_enabled(
                        !self.project.source_file.is_empty(),
                        Button::new(if self.reference {
                            "Project mix"
                        } else {
                            "Reference"
                        })
                        .min_size(vec2(79., 32.)),
                    )
                    .clicked()
                {
                    self.reference = !self.reference;
                    self.render();
                }
            });
        });
    }

    fn main_menu(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New project…").clicked() {
                    self.new_project();
                    ui.close();
                }
                if ui.button("Open project…     Ctrl+O").clicked() {
                    self.file_open();
                    ui.close();
                }
                if ui.button("Save project          Ctrl+S").clicked() {
                    self.save();
                    ui.close();
                }
                if ui.button("Import MIDI or audio…").clicked() {
                    self.import_file(true);
                    ui.close();
                }
                ui.separator();
                if ui.button("Export video…").clicked() {
                    self.show_video();
                    ui.close();
                }
                if ui.button("Export WAV…").clicked() {
                    self.run_export("wave");
                    ui.close();
                }
                if ui.button("Export MP3…").clicked() {
                    self.run_export("mp3");
                    ui.close();
                }
                if ui.button("Export MIDI…").clicked() {
                    self.run_export("midi");
                    ui.close();
                }
                if ui.button("Export sheet music PDF…").clicked() {
                    self.export_panel = ExportPanel::Score;
                    self.show_export = true;
                    ui.close();
                }
                if ui.button("Export MusicXML…").clicked() {
                    self.run_export("score");
                    ui.close();
                }
            });
            ui.menu_button("Edit", |ui| {
                if ui
                    .add_enabled(!self.undo.is_empty(), Button::new("Undo    Ctrl+Z"))
                    .clicked()
                {
                    self.history(false);
                    ui.close();
                }
                if ui
                    .add_enabled(!self.redo.is_empty(), Button::new("Redo    Ctrl+Y"))
                    .clicked()
                {
                    self.history(true);
                    ui.close();
                }
                if ui.button("Add MIDI track").clicked() {
                    let count = self.project.tracks.len() + 1;
                    self.update(
                        |p| {
                            p.tracks.push(Track {
                                name: format!("MIDI {count}"),
                                ..Track::default()
                            })
                        },
                        "MIDI track added",
                    );
                    ui.close();
                }
                if ui.button("Add MIDI or audio to track…").clicked() {
                    self.import_file(false);
                    ui.close();
                }
            });
            ui.menu_button("View", |ui| {
                if ui
                    .add_enabled(
                        self.clip.is_some(),
                        Button::new("Piano roll or waveform    Ctrl+E"),
                    )
                    .clicked()
                {
                    self.piano = !self.piano;
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.clip.is_some(),
                        Button::new("Open editor in separate window"),
                    )
                    .clicked()
                {
                    self.piano = true;
                    self.detached = true;
                    ui.close();
                }
                if ui.button("Spectrum").clicked() {
                    self.show_spectrum = !self.show_spectrum;
                    ui.close();
                }
                if ui.button("Recording input").clicked() {
                    self.show_input = true;
                    self.input_names = audio::inputs();
                    ui.close();
                }
            });
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let image_id = egui::Id::unique("brand-icon");
            let cached = ui
                .ctx()
                .data_mut(|cache| cache.get_temp::<TextureHandle>(image_id));
            let texture = cached.unwrap_or_else(|| {
                let icon = icon();
                let texture = ui.ctx().load_texture(
                    NAME,
                    egui::ColorImage::from_rgba_unmultiplied(
                        [icon.width as usize, icon.height as usize],
                        &icon.rgba,
                    ),
                    Default::default(),
                );
                ui.ctx()
                    .data_mut(|cache| cache.insert_temp(image_id, texture.clone()));
                texture
            });
            ui.image((texture.id(), vec2(40., 40.)));
            ui.label(RichText::new(NAME).color(AMBER).size(22.).strong());
        });
        ui.add_space(15.);
        ui.separator();
        ui.add_space(8.);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Projects").size(14.).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("+").on_hover_text("New project").clicked() {
                    self.new_project();
                }
                if ui
                    .add_enabled(
                        self.selected_project.is_some(),
                        Button::new("Move…").small(),
                    )
                    .on_hover_text("Move selected project to a folder")
                    .clicked()
                    && let Some(path) = self.selected_project.clone()
                    && let Some(entry) = self.projects.iter().find(|entry| entry.file == path)
                {
                    self.folder_edit = Some((path, entry.folder.clone()));
                }
            });
        });
        ui.add_space(5.);
        ui.add(
            egui::TextEdit::singleline(&mut self.library_query)
                .hint_text("Find a project")
                .desired_width(ui.available_width()),
        );
        let query = self.library_query.trim().to_lowercase();
        let entries = Arc::clone(&self.projects);
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - 23.).max(0.))
            .show(ui, |ui| {
                let mut grouped = std::collections::BTreeMap::<&str, Vec<&LibraryEntry>>::new();
                for entry in entries.iter().filter(|entry| {
                    query.is_empty()
                        || entry.title.to_lowercase().contains(&query)
                        || entry.folder.to_lowercase().contains(&query)
                }) {
                    if entry.folder.is_empty() {
                        self.project_row(ui, entry);
                    } else {
                        grouped.entry(&entry.folder).or_default().push(entry);
                    }
                }
                for (folder, entries) in grouped {
                    egui::CollapsingHeader::new(folder)
                        .id_salt(("project-folder", folder))
                        .default_open(true)
                        .show(ui, |ui| {
                            for entry in entries {
                                self.project_row(ui, entry);
                            }
                        });
                }
            });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    self.projects.len(),
                    if self.projects.len() == 1 {
                        "project"
                    } else {
                        "projects"
                    }
                ))
                .color(QUIET)
                .small(),
            );
        });
    }

    fn project_row(&mut self, ui: &mut egui::Ui, entry: &LibraryEntry) {
        let selected = self.selected_project.as_ref() == Some(&entry.file);
        let opened = self.path.as_ref() == Some(&entry.file);
        let response = ui.add_sized(
            [ui.available_width(), 36.],
            Button::new(RichText::new(&entry.title).size(13.).color(if opened {
                AMBER
            } else {
                TEXT
            }))
            .selected(selected)
            .frame(selected),
        );
        if selected {
            let stripe = egui::Rect::from_center_size(
                egui::pos2(response.rect.left() + 2., response.rect.center().y),
                vec2(3., 20.),
            );
            ui.painter().rect_filled(stripe, 2., AMBER);
        }
        if response.clicked() {
            self.selected_project = Some(entry.file.clone());
        }
        if response.double_clicked() {
            self.open_request(entry.file.clone());
        }
        response.context_menu(|ui| {
            if ui.button("Open project").clicked() {
                self.open_request(entry.file.clone());
                ui.close();
            }
            if ui.button("Move to folder…").clicked() {
                self.folder_edit = Some((entry.file.clone(), entry.folder.clone()));
                ui.close();
            }
        });
    }

    fn folder_dialog(&mut self, ctx: &egui::Context) {
        let Some((path, mut folder)) = self.folder_edit.take() else {
            return;
        };
        let choices: std::collections::BTreeSet<_> = self
            .projects
            .iter()
            .filter(|entry| !entry.folder.is_empty())
            .map(|entry| entry.folder.as_str())
            .collect();
        let response = egui::Modal::new(egui::Id::unique("move-project-folder"))
            .backdrop_color(Color32::from_black_alpha(156))
            .show(ctx, |ui| {
                ui.set_width(315.);
                ui.heading("Move to folder");
                ui.label("Folder name");
                ui.add(egui::TextEdit::singleline(&mut folder).char_limit(64));
                if !choices.is_empty() {
                    ui.menu_button("Existing folders", |ui| {
                        for name in choices {
                            if ui.button(name).clicked() {
                                folder = name.into();
                                ui.close();
                            }
                        }
                    });
                }
                ui.add_space(10.);
                ui.horizontal(|ui| {
                    let save = ui
                        .add_enabled(!folder.trim().is_empty(), Button::new("Move"))
                        .clicked();
                    let unfile = ui.button("Unfile").clicked();
                    let cancel = ui.button("Cancel").clicked();
                    (save, unfile, cancel)
                })
                .inner
            });
        let (save, unfile, cancel) = response.inner;
        if cancel || response.should_close() {
            return;
        }
        if !save && !unfile {
            self.folder_edit = Some((path, folder));
            return;
        }
        let folder = if unfile {
            String::new()
        } else {
            folder.trim().to_owned()
        };
        let result = Project::load(&path).and_then(|mut project| {
            project.folder.clone_from(&folder);
            project.save(&path)
        });
        match result {
            Ok(()) => {
                if self.path.as_ref() == Some(&path) {
                    self.project.folder = folder;
                }
                self.projects = project::library(&self.catalog).into();
            }
            Err(error) => self.fail(error),
        }
    }

    fn settings(&mut self, ctx: &egui::Context) {
        if self.show_reverb {
            let mut open = true;
            egui::Window::new("Studio Reverb")
                .open(&mut open)
                .default_width(375.)
                .anchor(egui::Align2::RIGHT_TOP, [-20., 132.])
                .resizable(false)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(RichText::new("Master effects").color(QUIET).small());
                    let mut master = self
                        .reverb_draft
                        .clone()
                        .unwrap_or_else(|| self.project.master.clone());
                    let mut decay = master
                        .extra
                        .get("decay_seconds")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(0.9 + 3.6 * f64::from(master.room_size))
                        as f32;
                    let mut changed = false;
                    let mut released = false;
                    for response in [
                        ui.add(
                            egui::Slider::new(&mut master.reverb, 0. ..=1.)
                                .text("Wet level")
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.)),
                        ),
                        ui.add(
                            egui::Slider::new(&mut decay, 0.15..=8.)
                                .text("Decay")
                                .suffix(" s"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut master.room_size, 0. ..=1.)
                                .text("Room size")
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.)),
                        ),
                        ui.add(
                            egui::Slider::new(&mut master.damping, 0. ..=1.)
                                .text("Damping")
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.)),
                        ),
                        ui.add(
                            egui::Slider::new(&mut master.width, 0. ..=1.)
                                .text("Width")
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.)),
                        ),
                        ui.add(
                            egui::Slider::new(&mut master.reverb_return_db, -30. ..=6.)
                                .text("Return")
                                .suffix(" dB"),
                        ),
                    ] {
                        changed |= response.changed();
                        released |= response.drag_stopped();
                    }
                    let (preset, bypass) = ui
                        .horizontal(|ui| {
                            (
                                ui.button("Room preset").clicked(),
                                ui.button("Bypass").clicked(),
                            )
                        })
                        .inner;
                    changed |= arranger::effect_menu(ui, &mut master.effects, |effect| {
                        self.open_plugin(PluginSlot::MasterEffect(effect));
                    });
                    if preset {
                        master.reverb = 0.24;
                        master.room_size = 0.77;
                        master.damping = 0.56;
                        master.width = 0.95;
                        decay = 4.6;
                        changed = true;
                    }
                    if bypass {
                        master.reverb = 0.;
                        changed = true;
                    }
                    if changed || released {
                        master
                            .extra
                            .insert("decay_seconds".into(), serde_json::json!(decay));
                        if released || !ui.input(|i| i.pointer.primary_down()) {
                            self.reverb_draft = None;
                            self.preview_switch = true;
                            self.update(|p| p.master = master, "Studio Reverb");
                        } else {
                            self.reverb_draft = Some(master);
                        }
                    }
                });
            self.show_reverb = open;
            if !open {
                self.reverb_draft = None;
            }
        }
        if self.show_input {
            let mut open = true;
            egui::Window::new("Recording input")
                .open(&mut open)
                .collapsible(false)
                .anchor(egui::Align2::LEFT_TOP, [265., 132.])
                .resizable(false)
                .default_width(385.)
                .show(ctx, |ui| {
                    let selected = self
                        .record_choice
                        .clone()
                        .unwrap_or_else(|| format!("Default · {}", self.default_input));
                    egui::ComboBox::from_id_salt("record-device")
                        .width(330.)
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.record_choice,
                                None,
                                format!("System default · {}", self.default_input),
                            );
                            for name in &self.input_names {
                                if name != &self.default_input {
                                    ui.selectable_value(
                                        &mut self.record_choice,
                                        Some(name.clone()),
                                        name,
                                    );
                                }
                            }
                        });
                    let mut channel = self.channel + 1;
                    if ui
                        .add(
                            egui::DragValue::new(&mut channel)
                                .range(1..=32)
                                .prefix("Input channel  "),
                        )
                        .changed()
                    {
                        self.channel = channel - 1;
                    }
                    ui.checkbox(&mut self.record_backing, "Play the mix while recording");
                    ui.add(
                        egui::DragValue::new(&mut self.count_in)
                            .range(0..=2)
                            .prefix("Count-in bars  "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut self.record_passes)
                            .range(1..=16)
                            .prefix("Passes if Loop is on  "),
                    );
                    ui.separator();
                    if let Some(take) = &self.recording {
                        ui.add(egui::ProgressBar::new(take.mic.level()).text("Microphone level"));
                    } else {
                        ui.label(RichText::new("Microphone off").color(QUIET));
                    }
                    if ui
                        .button(if self.recording.is_some() {
                            "Finish take"
                        } else {
                            "Record"
                        })
                        .clicked()
                    {
                        self.start_recording();
                    }
                });
            self.show_input = open;
        }
        if self.show_export {
            self.export_dialog(ctx);
        }
        if self.show_spectrum {
            let mut open = true;
            egui::Window::new("Spectrum")
                .open(&mut open)
                .default_width(460.)
                .collapsible(false)
                .show(ctx, |ui| arranger::spectrum(ui, self.output.as_ref()));
            self.show_spectrum = open;
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.pending_open.is_some() || self.close_pending {
            let dialog = egui::Modal::new(egui::Id::unique("save-before-leaving"))
                .backdrop_color(Color32::from_black_alpha(156))
                .frame(
                    Frame::popup(&ctx.style_of(ctx.theme()))
                        .fill(SIDEBAR)
                        .stroke(egui::Stroke::new(1., LINE))
                        .corner_radius(10.)
                        .inner_margin(24),
                )
                .show(ctx, |ui| {
                    ui.set_width(360.);
                    ui.heading("Save changes?");
                    ui.add_space(4.);
                    ui.label(format!(
                        "Save changes to {} before leaving.",
                        self.heading()
                    ));
                    if let Some(error) = &self.error {
                        ui.add_space(8.);
                        ui.colored_label(RED, error);
                    }
                    ui.add_space(18.);
                    ui.horizontal(|ui| {
                        let save = ui.add_sized(
                            [72., 32.],
                            Button::new(RichText::new("Save").color(BASE).strong()).fill(GREEN),
                        );
                        let discard = ui.add_sized([132., 32.], Button::new("Discard changes"));
                        let cancel = ui.add_sized([74., 32.], Button::new("Cancel"));
                        (save.clicked(), discard.clicked(), cancel.clicked())
                    })
                    .inner
                });
            let (save, discard, cancel) = dialog.inner;
            if discard || save && self.save() {
                self.dirty = false;
                if let Some(path) = self.pending_open.take() {
                    self.open(path);
                }
                if std::mem::take(&mut self.close_pending) {
                    if self.recording.is_some() {
                        self.end_recording();
                    }
                    self.allow_close = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            } else if cancel
                || dialog.is_top_modal
                    && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
            {
                self.pending_open = None;
                self.close_pending = false;
            }
        } else if let Some(error) = self.error.clone() {
            egui::Window::new(NAME)
                .collapsible(false)
                .resizable(false)
                .default_width(360.)
                .show(ctx, |ui| {
                    ui.label(&error);
                    if ui.button("OK").clicked() {
                        self.error = None;
                    }
                });
        }
    }
}

impl eframe::App for Studio {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if let Err(error) = self.poll_plugin(ctx) {
            self.fail(error);
        }
        while let Ok(update) = self.rx.try_recv() {
            match update {
                Update::Preview(seq, start, samples) if seq == self.sequence => {
                    if let Some(output) = &self.output {
                        output.preview(samples, start);
                    }
                }
                Update::PluginAudition(token, request, result) => {
                    if let Some(edit) = &mut self.plugin_edit
                        && edit.directory.path() == token
                    {
                        edit.rendering = false;
                        if !self.reference && request == (edit.revision, self.sequence) {
                            match result {
                                Ok(samples) => {
                                    if let Some(output) = &self.output {
                                        output.set_audition(samples);
                                        edit.ready = Some(request);
                                    }
                                }
                                Err(error) => {
                                    self.render_status = format!("Plug-in preview: {error}")
                                }
                            }
                        }
                    }
                }
                Update::Mix(seq, result) if seq == self.sequence => {
                    self.mixing = false;
                    if self.video_style == export::VideoStyle::Monochrome {
                        self.video_preview = None;
                    }
                    match result {
                        Ok(samples) => {
                            if let Some(output) = &self.output {
                                output.swap(samples);
                                if std::mem::take(&mut self.playing_after_render) {
                                    output.play();
                                }
                            }
                        }
                        Err(error) => {
                            self.playing_after_render = false;
                            self.fail(error);
                        }
                    }
                }
                Update::Export(result) => {
                    self.export_active = false;
                    self.export_video_progress = None;
                    match result {
                        Ok(status) => self.render_status = status,
                        Err(error) => self.fail(error),
                    }
                }
                Update::Wave(key, result) if self.wave_pending.as_ref() == Some(&key) => {
                    self.wave_pending = None;
                    match result {
                        Ok(wave) => self.waveform = Some((key, wave)),
                        Err(error) => self.fail(error),
                    }
                }
                _ => {}
            }
        }
        if let Some(rec) = &mut self.recording {
            let elapsed = rec.clock.elapsed().as_secs_f64();
            if elapsed >= rec.count_in && !rec.started {
                rec.started = true;
                if rec.backing {
                    if let Some(output) = &self.output {
                        output.play();
                    }
                }
            }
            if let Some(period) = rec.period {
                if rec.mic.count() as f64 / f64::from(rec.mic.rate)
                    >= rec.count_in + period * self.record_passes as f64
                {
                    self.end_recording();
                }
            }
        }
        if self
            .recording
            .as_ref()
            .is_some_and(|r| r.clock.elapsed() > Duration::from_secs(3) && r.mic.count() == 0)
        {
            self.recording = None;
            if let Some(output) = &self.output {
                output.pause();
            }
            self.fail("The microphone opened but sent no samples. Check the system input or choose another device in Input.");
        }
        self.keyboard(ctx);
        if self.playing() || self.recording.is_some() || self.mixing {
            ctx.request_repaint_after(Duration::from_millis(20));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::Panel::top("menu")
            .exact_size(32.)
            .frame(
                Frame::new()
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(10, 0)),
            )
            .show(ui, |ui| self.main_menu(ui));
        egui::Panel::left("projects")
            .exact_size(235.)
            .frame(Frame::new().fill(SIDEBAR).inner_margin(17))
            .show(ui, |ui| self.sidebar(ui));
        egui::Panel::bottom("status")
            .exact_size(30.)
            .frame(
                Frame::new()
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(16, 3)),
            )
            .show(ui, |ui| {
                let status =
                    if let Some(rec) = &self.recording {
                        if rec.clock.elapsed().as_secs_f64() < rec.count_in {
                            format!(
                                "Count-in  {:.1} s",
                                rec.count_in - rec.clock.elapsed().as_secs_f64()
                            )
                        } else {
                            format!(
                                "Recording · {} · {:.1} s",
                                rec.mic.name,
                                (rec.mic.count() as f64 / f64::from(rec.mic.rate) - rec.count_in)
                                    .max(0.)
                            )
                        }
                    } else if let Some(progress) = &self.export_video_progress {
                        let progress = progress.load(Ordering::Relaxed);
                        if progress == 0 {
                            "Video export · preparing audio…".into()
                        } else if progress < 10_000 {
                            format!("Video export · encoding {}%", progress / 100)
                        } else {
                            "Video export · finishing file…".into()
                        }
                    } else if self.export_active {
                        self.render_status.clone()
                    } else if self.mixing {
                        "Preparing mix…".into()
                    } else if self.playing() {
                        if self.reference {
                            "Playing reference".into()
                        } else if self.plugin_edit.as_ref().is_some_and(|edit| edit.rendering) {
                            "Updating plug-in preview…".into()
                        } else if self.plugin_edit.as_ref().is_some_and(|edit| {
                            edit.ready.is_some_and(|(_, seq)| seq == self.sequence)
                        }) {
                            "Playing plug-in preview".into()
                        } else {
                            "Playing mix".into()
                        }
                    } else {
                        self.render_status.clone()
                    };
                ui.horizontal(|ui| {
                    if self.recording.is_some() {
                        ui.label(RichText::new("●").color(RED));
                    }
                    ui.label(RichText::new(status).color(QUIET).small());
                });
            });
        egui::Panel::top("transport")
            .exact_size(108.)
            .frame(
                Frame::new()
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(20, 10)),
            )
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{}{}",
                        self.heading(),
                        if self.dirty { "  •" } else { "" }
                    ))
                    .size(28.)
                    .strong(),
                );
                ui.add_space(3.);
                self.transport(ui);
            });
        if self.piano && !self.detached {
            egui::Panel::bottom("clip-editor")
                .resizable(true)
                .default_size(365.)
                .min_size(305.)
                .frame(Frame::new().fill(SIDEBAR).inner_margin(12))
                .show(ui, |ui| arranger::editor(self, ui, false));
        }
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(BASE)
                    .inner_margin(egui::Margin::symmetric(18, 10)),
            )
            .show(ui, |ui| arranger::timeline(self, ui));
        let ctx = ui.ctx().clone();
        self.settings(&ctx);
        self.folder_dialog(&ctx);
        self.dialogs(&ctx);
        if self.detached && self.piano {
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of("music-tools-piano-window"),
                ViewportBuilder::default()
                    .with_title("Partlantern · Piano roll")
                    .with_inner_size([1080., 570.])
                    .with_min_inner_size([640., 350.])
                    .with_icon(icon()),
                |ui, _| {
                    let view = ui.ctx().clone();
                    if view.input(|i| i.viewport().close_requested()) {
                        self.detached = false;
                    }
                    let modal_open = self.pending_open.is_some()
                        || self.close_pending
                        || self.folder_edit.is_some();
                    if !modal_open
                        && !view.text_edit_focused()
                        && view.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space))
                    {
                        self.playback();
                    }
                    egui::CentralPanel::default()
                        .frame(Frame::new().fill(SIDEBAR).inner_margin(18))
                        .show(ui, |ui| {
                            ui.add_enabled_ui(!modal_open, |ui| arranger::editor(self, ui, true));
                        });
                },
            );
        }
    }
}

#[cfg(test)]
mod checks {
    use super::*;
    use eframe::egui::{Event, PointerButton, Pos2, Rect, Shape, pos2};

    #[test]
    fn choosing_an_export_file_closes_the_dialog_and_starts_the_job() {
        let ctx = egui::Context::default();
        let (folder, mut app) = studio(&ctx);
        app.show_export = true;
        let file = folder.path().join("score.mid");
        app.export_to("midi", file.clone());
        assert!(!app.show_export);
        assert!(app.export_active);
        assert!(matches!(
            app.rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            Update::Export(Ok(_))
        ));
        assert!(file.is_file());
    }

    fn studio(ctx: &egui::Context) -> (tempfile::TempDir, Studio) {
        let folder = tempfile::tempdir().unwrap();
        let mut app = Studio::new(ctx.clone(), folder.path().to_path_buf(), None, None);
        app.output = Some(audio::test_output(8.));
        app.project.notes = vec![
            crate::project::Note {
                start: 0.,
                end: 0.5,
                pitch: 55,
                velocity: 90,
                track: 0,
                bends: vec![],
            },
            crate::project::Note {
                start: 1.,
                end: 2.,
                pitch: 60,
                velocity: 90,
                track: 0,
                bends: vec![],
            },
            crate::project::Note {
                start: 3.,
                end: 5.,
                pitch: 64,
                velocity: 90,
                track: 0,
                bends: vec![],
            },
        ];
        (folder, app)
    }

    fn frame(
        ctx: &egui::Context,
        app: &mut Studio,
        clock: f64,
        events: Vec<Event>,
        surface: fn(&mut Studio, &mut egui::Ui),
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 450.))),
                time: Some(clock),
                focused: true,
                events,
                ..Default::default()
            },
            |ui| surface(app, ui),
        );
        output.textures_delta.clear();
        output
    }

    fn button(p: Pos2, pressed: bool) -> Vec<Event> {
        vec![
            Event::PointerMoved(p),
            Event::PointerButton {
                pos: p,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    fn painted(view: &egui::FullOutput, color: Color32, filter: impl Fn(Rect) -> bool) -> Rect {
        fn by_fill(shape: &Shape, color: Color32, filter: &impl Fn(Rect) -> bool) -> Option<Rect> {
            match shape {
                Shape::Rect(r) if r.fill == color && filter(r.rect) => Some(r.rect),
                Shape::Vec(shapes) => shapes
                    .iter()
                    .find_map(|shape| by_fill(shape, color, filter)),
                _ => None,
            }
        }
        view.shapes
            .iter()
            .find_map(|item| by_fill(&item.shape, color, &filter))
            .expect("find the painted control")
    }

    #[test]
    fn space_plays_with_a_non_text_control_focused() {
        let ctx = egui::Context::default();
        let (_folder, mut app) = studio(&ctx);
        let action = Event::Key {
            key: Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut output = ctx.run_ui(
            egui::RawInput {
                focused: true,
                events: vec![action],
                ..Default::default()
            },
            |ui| {
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("selected-project")));
                app.keyboard(ui.ctx());
            },
        );
        output.textures_delta.clear();
        assert!(app.playing());
    }

    #[test]
    fn export_title_bar_moves_and_escape_closes() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (_folder, mut app) = studio(&ctx);
        app.show_export = true;
        app.export_panel = ExportPanel::Score;
        let dialog = |app: &mut Studio, ui: &mut egui::Ui| app.export_dialog(ui.ctx());
        let title_id = egui::Id::unique("partlantern-export").with("__title_click");
        let _ = frame(&ctx, &mut app, 0., vec![], dialog);
        let _ = frame(&ctx, &mut app, 0.1, vec![], dialog);
        let before = ctx.read_response(title_id).expect("draggable title").rect;
        let mid = before.center();
        let hovered = frame(&ctx, &mut app, 0.2, vec![Event::PointerMoved(mid)], dialog);
        assert_eq!(hovered.platform_output.cursor_icon, egui::CursorIcon::Grab);
        let _ = frame(&ctx, &mut app, 0.3, button(mid, true), dialog);
        let moved = mid + vec2(120., 30.);
        let _ = frame(
            &ctx,
            &mut app,
            0.4,
            vec![Event::PointerMoved(moved)],
            dialog,
        );
        let _ = frame(
            &ctx,
            &mut app,
            0.5,
            vec![Event::PointerMoved(moved + vec2(10., 0.))],
            dialog,
        );
        let _ = frame(
            &ctx,
            &mut app,
            0.6,
            button(moved + vec2(10., 0.), false),
            dialog,
        );
        let after = ctx.read_response(title_id).expect("moved title").rect;
        assert!(after.left() > before.left() + 30., "{before:?} → {after:?}");
        let _ = frame(
            &ctx,
            &mut app,
            0.7,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            dialog,
        );
        assert!(!app.show_export);
    }

    #[test]
    fn live_export_stays_on_the_transport_playhead_across_styles() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (_folder, mut app) = studio(&ctx);
        app.show_video();
        let dialog = |app: &mut Studio, ui: &mut egui::Ui| app.export_dialog(ui.ctx());
        let _ = frame(&ctx, &mut app, 0., vec![], dialog);
        let view = frame(&ctx, &mut app, 0.1, vec![], dialog);
        let play = view
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == "Play" => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .expect("preview has a Play button");
        let pointer = play.center();
        let _ = frame(&ctx, &mut app, 0.2, button(pointer, true), dialog);
        let view = frame(&ctx, &mut app, 0.3, button(pointer, false), dialog);
        assert!(app.playing());
        let rail = view
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Rect(rect)
                    if rect.rect.width() > 100.
                        && rect.rect.height() < 12.
                        && rect.rect.left() > play.right()
                        && (rect.rect.center().y - pointer.y).abs() < 7. =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("preview has a scrub slider");
        let _ = frame(&ctx, &mut app, 0.4, button(rail.center(), true), dialog);
        let _ = frame(&ctx, &mut app, 0.5, button(rail.center(), false), dialog);
        let position = app.time();
        assert!((3. ..5.).contains(&position));
        for (index, style) in [
            export::VideoStyle::Stage,
            export::VideoStyle::Monochrome,
            export::VideoStyle::SheetMusic,
        ]
        .into_iter()
        .enumerate()
        {
            app.video_style = style;
            app.view = if index == 1 {
                VideoView::Sideways
            } else {
                VideoView::Falling
            };
            let _ = frame(&ctx, &mut app, 0.6 + index as f64 * 0.1, vec![], dialog);
            let preview = app.video_preview.as_ref().unwrap();
            assert_eq!(preview.key.style, style);
            assert_eq!(preview.key.view, app.view);
            assert_eq!(
                preview.displayed_frame,
                Some((position * LiveVideoPreview::FPS).floor() as u64)
            );
            assert!(app.playing());
        }
    }

    #[test]
    fn the_ruler_scrubs_and_the_lanes_do_not() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (_folder, mut app) = studio(&ctx);
        let view = frame(&ctx, &mut app, 0., vec![], arranger::timeline);
        let ruler = painted(&view, RULER, |rect| rect.width() > 350.);
        let blank = pos2(ruler.center().x, ruler.bottom() + 125.);
        let _ = frame(&ctx, &mut app, 0.1, button(blank, true), arranger::timeline);
        let _ = frame(
            &ctx,
            &mut app,
            0.2,
            button(blank, false),
            arranger::timeline,
        );
        assert_eq!(app.time(), 0.);
        let at = pos2(ruler.left() + 25., ruler.center().y);
        let far = pos2(ruler.center().x, ruler.center().y);
        let _ = frame(&ctx, &mut app, 0.35, button(at, true), arranger::timeline);
        let _ = frame(
            &ctx,
            &mut app,
            0.4,
            vec![Event::PointerMoved(far)],
            arranger::timeline,
        );
        let moving = app.time();
        assert!(moving > 1., "scrub while the button is down");
        let _ = frame(&ctx, &mut app, 0.5, button(far, false), arranger::timeline);
        assert!((app.time() - moving).abs() < 0.001);
    }

    #[test]
    fn the_loop_strip_selects_and_resizes_a_range() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (_folder, mut app) = studio(&ctx);
        let view = frame(&ctx, &mut app, 0., vec![], arranger::timeline);
        let ruler = painted(&view, RULER, |r| r.width() > 350.);
        let point = |seconds: f32| {
            pos2(
                ruler.left() + ruler.width() * seconds / 8.,
                ruler.top() + 8.,
            )
        };
        let _ = frame(
            &ctx,
            &mut app,
            0.10,
            button(point(1.), true),
            arranger::timeline,
        );
        let _ = frame(
            &ctx,
            &mut app,
            0.15,
            vec![Event::PointerMoved(point(3.))],
            arranger::timeline,
        );
        assert!(
            app.range.is_none(),
            "drag previews the range before committing it"
        );
        let _ = frame(
            &ctx,
            &mut app,
            0.20,
            button(point(3.), false),
            arranger::timeline,
        );
        assert_eq!(app.range, Some((1., 3.)));
        assert!(app.loop_enabled());
        let _ = frame(
            &ctx,
            &mut app,
            0.35,
            button(point(3.), true),
            arranger::timeline,
        );
        let _ = frame(
            &ctx,
            &mut app,
            0.40,
            vec![Event::PointerMoved(point(4.))],
            arranger::timeline,
        );
        let _ = frame(
            &ctx,
            &mut app,
            0.50,
            button(point(4.), false),
            arranger::timeline,
        );
        assert_eq!(
            app.range,
            Some((1., 4.)),
            "the right handle holds the start in place"
        );
    }

    #[test]
    fn save_dialog_blocks_transport_shortcuts_until_canceled() {
        let ctx = egui::Context::default();
        style(&ctx);
        ctx.global_style_mut(|style| style.animation_time = 0.);
        let (_folder, mut app) = studio(&ctx);
        app.dirty = true;
        app.close_pending = true;
        let render = |app: &mut Studio, ui: &mut egui::Ui| {
            app.keyboard(ui.ctx());
            app.dialogs(ui.ctx());
        };
        let event = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let _ = frame(&ctx, &mut app, 0., vec![], render);
        let view = frame(&ctx, &mut app, 0.10, vec![event(Key::Space)], render);
        let scrim = painted(&view, Color32::from_black_alpha(156), |r| r.width() > 1000.);
        let popup = painted(&view, SIDEBAR, |r| r.width() > 360. && r.width() < 450.);
        assert!((scrim.center() - popup.center()).length() < 2.);
        assert!(!app.playing());
        assert!(app.close_pending);
        let _ = frame(&ctx, &mut app, 0.20, vec![event(Key::Escape)], render);
        assert!(!app.close_pending);
        assert!(app.dirty);
    }

    #[test]
    fn double_click_opens_roll_and_drag_moves_the_note() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (_folder, mut app) = studio(&ctx);
        let view = frame(&ctx, &mut app, 0., vec![], arranger::timeline);
        let clip = painted(&view, color(0).gamma_multiply(0.82), |r| r.width() > 100.);
        let mut notes = view
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Rect(r) if r.fill == BASE && clip.contains_rect(r.rect) => Some(r.rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        notes.sort_by(|a, b| a.left().total_cmp(&b.left()));
        assert_eq!(
            notes.len(),
            3,
            "paint one bar for each MIDI note in the clip"
        );
        assert!(notes.windows(2).all(|pair| {
            pair[0].center().y > pair[1].center().y && pair[0].width() < pair[1].width()
        }));
        let p = clip.center();
        let _ = frame(&ctx, &mut app, 0.05, button(p, true), arranger::timeline);
        let _ = frame(&ctx, &mut app, 0.10, button(p, false), arranger::timeline);
        assert!(!app.piano);
        let _ = frame(&ctx, &mut app, 0.16, button(p, true), arranger::timeline);
        let _ = frame(&ctx, &mut app, 0.2, button(p, false), arranger::timeline);
        assert!(app.piano);
        let roll = |app: &mut Studio, ui: &mut egui::Ui| arranger::editor(app, ui, false);
        let view = frame(&ctx, &mut app, 0.3, vec![], roll);
        let note = painted(&view, color(0), |r| r.width() > 150. && r.height() < 14.);
        let n = note.center();
        let t = pos2(n.x + 32., n.y - 11.);
        let _ = frame(&ctx, &mut app, 0.5, button(n, true), roll);
        let _ = frame(
            &ctx,
            &mut app,
            0.56,
            vec![Event::PointerMoved(pos2(n.x + 13., n.y))],
            roll,
        );
        let _ = frame(&ctx, &mut app, 0.67, vec![Event::PointerMoved(t)], roll);
        let _ = frame(&ctx, &mut app, 0.7, button(t, false), roll);
        assert!(
            app.project
                .notes
                .iter()
                .any(|note| ![0., 1., 3.].contains(&note.start)),
            "drag release should apply the accumulated change"
        );
    }

    #[test]
    fn vst_tracks_expose_an_editor_button() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (_folder, mut app) = studio(&ctx);
        let has_button = |view: &egui::FullOutput| {
            view.shapes.iter().any(|shape| match &shape.shape {
                Shape::Text(label) => label.galley.text() == "Open VST",
                _ => false,
            })
        };
        let plain = frame(&ctx, &mut app, 0., vec![], arranger::timeline);
        assert!(!has_button(&plain));
        app.project.tracks[0].instrument = Some(Plugin {
            path: "Example Instrument.vst3".into(),
            ..Plugin::default()
        });
        let plugin = frame(&ctx, &mut app, 0.1, vec![], arranger::timeline);
        assert!(has_button(&plugin));
    }
}
