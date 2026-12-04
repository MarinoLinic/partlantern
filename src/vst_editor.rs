use crate::{audio, project, ui};
use anyhow::{Context, Result};
use eframe::egui;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use vst3_host::{Parameter, Plugin, audio::AudioBuffers};

mod audition;
mod bridge;
mod native;
mod piano;

use {audition::Audition, bridge::Bridge, native::NativeEditor, piano::Piano};

pub fn describe(input: &Path, output: &Path) -> Result<()> {
    let spec = serde_json::from_reader(File::open(input)?)?;
    let plugin = audio::load_vst(&spec, audio::EXPORT_RATE)?;
    serde_json::to_writer_pretty(
        File::create_new(output)?,
        &serde_json::json!({
            "name": plugin.info().name,
            "instrument": plugin.info().has_midi_input,
            "editor": plugin.has_editor(),
            "audio_buses": plugin.audio_bus_layout()?,
            "units": plugin.get_units()?,
            "parameters": plugin.get_parameters()?,
        }),
    )?;
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Sound {
    Program { unit: i32, index: i32 },
    Preset { path: PathBuf },
}

#[derive(serde::Deserialize)]
struct SoundRequest {
    plugin: project::Plugin,
    sound: Sound,
}

pub fn select_sound(input: &Path, output: &Path) -> Result<()> {
    use anyhow::anyhow;
    let SoundRequest {
        plugin: mut settings,
        sound,
    } = serde_json::from_reader(File::open(input)?)?;
    anyhow::ensure!(
        !audio::is_electra_demo(&settings),
        "Electra Demo cannot save presets."
    );
    let rate = audio::EXPORT_RATE;
    let mut plugin = audio::load_vst(&settings, rate)?;
    let name = match sound {
        Sound::Program { unit, index } => {
            let programs = plugin.get_units()?;
            let name = programs.iter().find(|entry| entry.id == unit)
                .and_then(|entry| usize::try_from(index).ok().and_then(|n| entry.programs.get(n)))
                .ok_or_else(|| anyhow!("The plug-in does not list program {index} in unit {unit}. Use plugin-info --native to list programs."))?;
            plugin.select_program(unit, index)?;
            name.clone()
        }
        Sound::Preset { path } => {
            anyhow::ensure!(
                path.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("vstpreset")),
                "Choose an existing .vstpreset file."
            );
            plugin.load_vstpreset(&path)?;
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        }
    };
    flush_editor_settings(&mut plugin, rate)?;
    settings.state = plugin.save_state()?;
    settings.preset.clear();
    settings.parameters.clear();
    serde_json::to_writer(
        File::create_new(output)?,
        &serde_json::json!({"name": name, "plugin": settings}),
    )?;
    Ok(())
}

pub fn run(input: &Path, result: PathBuf, draft_path: Option<PathBuf>) -> Result<()> {
    let spec: project::Plugin = serde_json::from_reader(File::open(input)?)?;
    let demo = audio::is_electra_demo(&spec);
    if demo && (!spec.state.is_empty() || !spec.preset.is_empty()) {
        anyhow::bail!(
            "Electra Demo cannot restore saved presets. Select a fresh Electra Demo assignment to audition sounds."
        );
    }
    let rate = audio::default_output_rate();
    let plugin = audio::load_vst(&spec, rate)?;
    let title = format!("{} · Plug-in settings", plugin.info().name);
    let initial = plugin.get_parameters().unwrap_or_default();
    let draft = draft_path.filter(|_| !demo).and_then(|path| {
        snapshot(&spec, &plugin, &initial)
            .ok()
            .map(|last| LiveDraft {
                path,
                last,
                next: Instant::now(),
            })
    });
    let has_editor = plugin.has_editor();
    let instrument = plugin.info().has_midi_input;
    let compatible = instrument && audio::uses_bridge(&spec);
    let preferred = has_editor.then(|| plugin.get_editor_size().ok()).flatten();
    let plugin = Arc::new(Mutex::new(plugin));
    let window = NativeEditor::new(plugin.clone(), preferred);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(window.initial_size(instrument))
            .with_min_inner_size([440., 320.])
            .with_icon(ui::icon()),
        ..Default::default()
    };

    eframe::run_native(
        &title,
        options,
        Box::new(move |context| {
            ui::style(&context.egui_ctx);
            Ok(Box::new(Editor {
                spec,
                result,
                draft,
                plugin,
                window,
                initial,
                has_editor,
                show_editor: has_editor,
                filter: String::new(),
                error: None,
                instrument,
                rate,
                piano: Piano::default(),
                audition: None,
                bridge: None,
                compatible,
                prepare_bridge: compatible,
                demo,
                notes: 0,
            }))
        }),
    )
    .map_err(|error| anyhow::anyhow!("Could not open plug-in settings: {error}"))
}

struct Editor {
    spec: project::Plugin,
    result: PathBuf,
    draft: Option<LiveDraft>,
    plugin: Arc<Mutex<Plugin>>,
    window: NativeEditor,
    initial: Vec<Parameter>,
    has_editor: bool,
    show_editor: bool,
    filter: String,
    error: Option<String>,
    instrument: bool,
    rate: u32,
    piano: Piano,
    audition: Option<Audition>,
    bridge: Option<Bridge>,
    compatible: bool,
    prepare_bridge: bool,
    demo: bool,
    notes: u128,
}

struct LiveDraft {
    path: PathBuf,
    last: project::Plugin,
    next: Instant,
}

fn snapshot(
    spec: &project::Plugin,
    plugin: &Plugin,
    initial: &[Parameter],
) -> Result<project::Plugin> {
    let mut settings = spec.clone();
    settings.state = plugin.save_state()?;
    settings.preset.clear();
    let params: std::collections::BTreeMap<_, _> = plugin
        .get_parameters()
        .unwrap_or_default()
        .into_iter()
        .map(|p| (p.id, p))
        .collect();
    for original in initial {
        if let Some(param) = params
            .get(&original.id)
            .filter(|p| !p.is_read_only && p.value != original.value)
        {
            settings
                .parameters
                .retain(|key, _| !key.eq_ignore_ascii_case(&param.name));
            settings
                .parameters
                .insert(param.id.to_string(), param.value);
        }
    }
    Ok(settings)
}

impl Editor {
    fn apply(&mut self) -> Result<()> {
        self.audition = None;
        self.notes = 0;
        let mut plug = self.plugin.lock().unwrap_or_else(|e| e.into_inner());

        flush_editor_settings(&mut plug, self.rate)?;

        let result = snapshot(&self.spec, &plug, &self.initial)?;
        let pending = self.result.with_extension("pending");
        serde_json::to_writer(File::create(&pending)?, &result).context("Save plug-in settings")?;
        fs::rename(&pending, &self.result)?;
        Ok(())
    }

    fn publish_draft(&mut self) -> Result<()> {
        let Some(draft) = &mut self.draft else {
            return Ok(());
        };
        let now = Instant::now();
        if now < draft.next {
            return Ok(());
        }
        draft.next = now + Duration::from_millis(180);
        let Ok(mut plug) = self.plugin.try_lock() else {
            return Ok(());
        };
        let mut next = snapshot(&self.spec, &plug, &self.initial)?;
        if next != draft.last {
            if self.audition.is_none() && !self.compatible {
                flush_editor_settings(&mut plug, self.rate)?;
                next = snapshot(&self.spec, &plug, &self.initial)?;
            }
            let mut file =
                tempfile::NamedTempFile::new_in(draft.path.parent().context("Preview folder")?)?;
            serde_json::to_writer(&mut file, &next)?;
            file.persist(&draft.path)?;
            draft.last = next;
        }
        Ok(())
    }

    fn audition_notes(&mut self, notes: u128) {
        if self.notes == notes {
            return;
        }
        self.notes = notes;
        if self.compatible {
            let result = if let Some(bridge) = &mut self.bridge {
                bridge.notes(notes)
            } else if notes != 0 {
                self.start_bridge()
            } else {
                Ok(())
            };
            if let Err(error) = result {
                self.bridge = None;
                self.error = Some(format!("Piano audio: {error:#}"));
            }
            return;
        }
        if notes != 0 && self.audition.is_none() {
            match Audition::start(self.plugin.clone(), self.rate) {
                Ok(audition) => self.audition = Some(audition),
                Err(error) => self.error = Some(format!("Piano audio: {error:#}")),
            }
        }
        if let Some(audition) = &self.audition {
            audition.set_notes(notes);
        }
    }

    fn start_bridge(&mut self) -> Result<()> {
        let mut plugin = self
            .plugin
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        flush_editor_settings(&mut plugin, self.rate)?;
        let _ = plugin.get_parameter_changes();
        let _ = plugin.take_restart_flags();
        let _ = plugin.take_host_notifications();
        let mut bridge = Bridge::start(&self.spec, &mut plugin, &self.initial)?;
        bridge.notes(self.notes)?;
        self.bridge = Some(bridge);
        Ok(())
    }
}

fn flush_editor_settings(plugin: &mut Plugin, rate: u32) -> Result<()> {
    // Give the processor the controller's queued values before asking it for its state.
    let channels = if plugin.info().has_midi_input { 0 } else { 2 };
    let mut block = AudioBuffers::new(channels, 2, audio::VST_BLOCK, f64::from(rate));
    plugin.start_processing()?;
    let flushed = plugin.process_audio(&mut block);
    let stopped = plugin.stop_processing();
    flushed?;
    stopped?;
    Ok(())
}

impl eframe::App for Editor {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.window.place(frame);
        if let Some(bridge) = &mut self.bridge {
            let result = bridge.check().and_then(|()| {
                if bridge.ready() {
                    let mut plugin = self
                        .plugin
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    bridge.synchronize(&mut plugin, &self.initial, self.rate)?;
                }
                Ok(())
            });
            if let Err(error) = result {
                self.bridge = None;
                self.error = Some(format!("Piano audio: {error:#}"));
            }
        }
        if self.audition.as_ref().is_some_and(Audition::failed) {
            self.audition = None;
            self.error = Some(
                "Piano audio stopped. Check your output device and play a key to retry.".into(),
            );
            ctx.request_repaint();
        }
        if let Err(error) = self.publish_draft() {
            self.draft = None;
            self.error = Some(format!("Playback preview: {error:#}"));
        }
        if self.draft.is_some() {
            ctx.request_repaint_after(Duration::from_millis(90));
        }
        if self.bridge.is_some() || self.audition.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let mut search_focused = false;
        let mut close = false;
        egui::Panel::top("plugin-header").show(ui, |ui| {
            ui.horizontal(|ui| {
                if self.has_editor {
                    ui.selectable_value(&mut self.show_editor, true, "Plug-in");
                    if ui
                        .selectable_value(&mut self.show_editor, false, "Parameters")
                        .clicked()
                    {
                        self.window.close();
                    }
                    if self.show_editor {
                        #[cfg(windows)]
                        if ui.button("Fit window").clicked() {
                            self.window.fit_window(ui.ctx(), frame);
                        }
                    }
                } else {
                    ui.strong("Parameters");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!self.demo, egui::Button::new("Apply to project"))
                        .clicked()
                    {
                        match self.apply() {
                            Ok(()) => close = true,
                            Err(error) => self.error = Some(format!("{error:#}")),
                        }
                    }
                    close |= ui.button("Cancel").clicked();
                });
            });
            if !self.show_editor {
                search_focused = ui
                    .add(egui::TextEdit::singleline(&mut self.filter).hint_text("Find a parameter"))
                    .has_focus();
            }
        });
        if self.demo || self.error.is_some() {
            egui::Panel::bottom("plugin-status").show(ui, |ui| {
                if let Some(error) = &self.error {
                    ui.small(error);
                }
                if self.demo {
                    ui.small("Electra Demo settings are available for audition only.");
                }
            });
        }
        if close {
            self.audition = None;
            self.bridge = None;
            self.window.close();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.instrument {
            egui::Panel::bottom("plugin-piano").show(ui, |ui| {
                let connecting = self.bridge.as_ref().is_some_and(|bridge| !bridge.ready());
                let native_keys = self.window.native_piano_keys(frame);
                if native_keys.is_some() {
                    ui.ctx().request_repaint_after(Duration::from_millis(16));
                }
                let (notes, click) = self
                    .piano
                    .show(ui, !search_focused, connecting, native_keys);
                if click {
                    self.window.focus_keyboard(frame);
                }
                self.audition_notes(notes);
            });
        }
        egui::CentralPanel::default().show(ui, |ui| {
            if self.show_editor {
                if let Err(error) = self.window.show(ui, frame) {
                    self.window.close();
                    self.show_editor = false;
                    self.error = Some(format!("Could not open the plug-in view: {error:#}"));
                    ui.ctx().request_repaint();
                }
                return;
            }
            let mut plug = self.plugin.lock().unwrap_or_else(|e| e.into_inner());
            let filter = self.filter.trim().to_lowercase();
            let visible = self
                .initial
                .iter()
                .filter(|param| {
                    // Hidden VST3 parameters include MIDI proxy parameters.
                    !param.is_read_only
                        && param.flags & (1 << 4) == 0
                        && (!param.name.starts_with("MIDI CC ") || !filter.is_empty())
                        && (param.name.to_lowercase().contains(&filter)
                            || param.id.to_string() == filter)
                })
                .collect::<Vec<_>>();
            if visible.is_empty() {
                ui.label(if filter.is_empty() {
                    "This plug-in exposes no editable parameters."
                } else {
                    "No matching parameters."
                });
            }
            egui::ScrollArea::vertical().show_rows(
                ui,
                ui.spacing().interact_size.y,
                visible.len(),
                |ui, range| {
                    for &param in &visible[range] {
                        ui.push_id(param.id, |ui| {
                            ui.horizontal(|ui| {
                                let mut value = plug.get_parameter(param.id).unwrap_or(param.value);
                                let mut slider =
                                    egui::Slider::new(&mut value, 0. ..=1.).show_value(false);
                                if param.step_count > 0 {
                                    slider = slider.step_by(1. / f64::from(param.step_count));
                                }
                                if ui.add(slider).on_hover_text(&param.name).changed() {
                                    let result = plug
                                        .set_parameter(param.id, value)
                                        .map_err(anyhow::Error::from)
                                        .and_then(|()| {
                                            self.bridge.as_mut().map_or(Ok(()), |bridge| {
                                                bridge.parameter(&param.name, value)
                                            })
                                        });
                                    if let Err(error) = result {
                                        self.error = Some(error.to_string());
                                    }
                                }
                                let formatted = plug
                                    .format_parameter(param.id, value)
                                    .unwrap_or_else(|_| format!("{value:.3}"));
                                ui.label(format!("{}   {}", param.name, formatted));
                                if self.spec.automation.contains_key(&param.id.to_string())
                                    || self.spec.automation.contains_key(&param.name)
                                {
                                    ui.small("Automated").on_hover_text(
                                        "The project curve controls this value during playback.",
                                    );
                                }
                            });
                        });
                    }
                },
            );
        });
        if std::mem::take(&mut self.prepare_bridge) && self.bridge.is_none() {
            if let Err(error) = self.start_bridge() {
                self.error = Some(format!("Piano audio: {error:#}"));
            }
            ui.ctx().request_repaint();
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.audition = None;
        self.bridge = None;
        self.window.close();
    }
}
