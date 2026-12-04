#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(super) use windows::NativeEditor;

#[cfg(not(windows))]
pub(super) use floating::NativeEditor;

#[cfg(not(windows))]
mod floating {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    use anyhow::Result;
    use eframe::egui;
    use vst3_host::{Plugin, PluginWindow};

    pub(crate) struct NativeEditor(PluginWindow);

    impl NativeEditor {
        pub(crate) fn new(plugin: Arc<Mutex<Plugin>>, _: Option<(i32, i32)>) -> Self {
            Self(PluginWindow::new(plugin))
        }

        pub(crate) fn initial_size(&self, _: bool) -> egui::Vec2 {
            egui::vec2(620., 540.)
        }

        pub(crate) fn show(&mut self, ui: &mut egui::Ui, _: &eframe::Frame) -> Result<()> {
            if self.0.closed_by_user() {
                self.0.close();
            }
            if self.0.is_open() {
                self.0.service_platform_events()?;
                ui.ctx().request_repaint_after(Duration::from_millis(33));
            } else if ui.button("Open plug-in window").clicked() {
                self.0.open()?;
            }
            Ok(())
        }

        pub(crate) fn place(&mut self, _: &eframe::Frame) {}

        pub(crate) fn close(&mut self) {
            self.0.close();
        }

        pub(crate) fn native_piano_keys(&self, _: &eframe::Frame) -> Option<u32> {
            None
        }

        pub(crate) fn focus_keyboard(&self, _: &eframe::Frame) {}
    }
}
