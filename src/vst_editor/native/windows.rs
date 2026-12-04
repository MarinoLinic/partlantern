use crate::ui;
use anyhow::{Context, Result, bail};
use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    mem::size_of,
    ptr::null_mut,
    sync::{Arc, Mutex},
    time::Duration,
};
use vst3_host::{Plugin, plugin::WindowHandle};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetFocus, SetFocus, VK_CONTROL, VK_LWIN, VK_MENU, VK_OEM_1, VK_RWIN,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GWL_STYLE, GetClassNameW, GetForegroundWindow,
            GetWindowLongW, GetWindowRect, IsChild, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowLongW,
            SetWindowPos, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_VISIBLE,
        },
    },
};

pub(crate) struct NativeEditor {
    plugin: Arc<Mutex<Plugin>>,
    preferred: Option<(i32, i32)>,
    work_area: Option<RECT>,
    initial_scale: f32,
    placed: bool,
    windows: Option<Windows>,
    size: (i32, i32),
    scale: f32,
    pan: [i32; 2],
    fit_on_attach: bool,
    chrome_height: f32,
}

impl NativeEditor {
    pub(crate) fn new(plugin: Arc<Mutex<Plugin>>, preferred: Option<(i32, i32)>) -> Self {
        let foreground = unsafe { GetForegroundWindow() };
        let initial_scale = window_scale(foreground);
        Self {
            plugin,
            preferred,
            work_area: work_area(foreground),
            initial_scale,
            placed: false,
            windows: None,
            size: preferred.unwrap_or((720, 450)),
            scale: 1.,
            pan: [0, 0],
            fit_on_attach: true,
            chrome_height: 170.,
        }
    }

    pub(crate) fn initial_size(&self, instrument: bool) -> egui::Vec2 {
        let mut size = self.preferred.map_or(egui::vec2(620., 525.), |(w, h)| {
            egui::vec2(
                (w as f32 / self.initial_scale + 20.).max(470.),
                h as f32 / self.initial_scale + if instrument { 163. } else { 95. },
            )
        });
        if let Some(area) = self.work_area {
            size.x = size
                .x
                .min((area.right - area.left) as f32 / self.initial_scale - 24.);
            size.y = size
                .y
                .min((area.bottom - area.top) as f32 / self.initial_scale - 51.);
        }
        size
    }

    pub(crate) fn place(&mut self, frame: &eframe::Frame) {
        if self.placed {
            return;
        }
        let Some(window) = hwnd(frame) else { return };
        self.placed = true;
        let Some(area) = self.work_area.or_else(|| work_area(window)) else {
            return;
        };
        let mut bounds = RECT::default();
        if unsafe { GetWindowRect(window, &mut bounds) } != 0 {
            let width = (bounds.right - bounds.left).min(area.right - area.left - 12);
            let margin = (22. * self.initial_scale).round() as i32;
            let height = (bounds.bottom - bounds.top).min(area.bottom - area.top - margin - 12);
            let x = area.left + (area.right - area.left - width) / 2;
            unsafe {
                SetWindowPos(
                    window,
                    null_mut(),
                    x,
                    area.top + margin,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
        }
    }

    pub(crate) fn show(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) -> Result<()> {
        let parent = hwnd(frame).context("The plug-in host window is unavailable")?;
        let style = unsafe { GetWindowLongW(parent, GWL_STYLE) };
        if style & WS_CLIPCHILDREN as i32 == 0 {
            // Prevent egui's OpenGL surface from painting over the plug-in's child window.
            unsafe { SetWindowLongW(parent, GWL_STYLE, style | WS_CLIPCHILDREN as i32) };
        }
        let area = ui.available_rect_before_wrap();
        self.chrome_height = (ui.ctx().content_rect().height() - area.height()).max(0.);
        let pixels = ui.ctx().pixels_per_point();
        let x = (area.min.x * pixels).round() as i32;
        let y = (area.min.y * pixels).round() as i32;
        let width = ((area.max.x * pixels).round() as i32 - x).max(1);
        let height = ((area.max.y * pixels).round() as i32 - y).max(1);
        let scale = window_scale(parent);
        if self.windows.is_none() {
            let clip = Child::new(parent)?;
            let content = Child::new(clip.0)?;
            move_child(content.0, 0, 0, self.size.0, self.size.1);
            let mut plugin = self
                .plugin
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let _ = plugin.set_editor_scale_factor(scale);
            // The owned child stays alive until after the editor is detached.
            plugin.open_editor(unsafe { WindowHandle::from_hwnd(content.0) })?;
            self.scale = scale;
            self.windows = Some(Windows {
                content,
                clip,
                previous: None,
            });
        }
        let previous_size = self.size;
        {
            let mut plugin = self
                .plugin
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if self.scale != scale {
                let _ = plugin.set_editor_scale_factor(scale);
                self.scale = scale;
            }
            let resized = self
                .windows
                .as_ref()
                .and_then(|windows| windows.previous)
                .is_some_and(|previous| previous[2] != width || previous[3] != height);
            let constrained = (self.size.0.min(width), self.size.1.min(height));
            let fit = (constrained != self.size
                && resized
                && plugin.attached_editor_can_resize() == Some(true))
            .then_some(constrained);
            if let Some((w, h)) = plugin.take_editor_resize_request().or(fit) {
                let windows = self.windows.as_ref().unwrap();
                move_child(windows.content.0, 0, 0, w.max(1), h.max(1));
                self.size = plugin.resize_editor(w, h).unwrap_or((w, h));
            } else if let Ok(Some(size)) = plugin.attached_editor_size() {
                self.size = size;
            }
        }

        if (std::mem::take(&mut self.fit_on_attach)
            || self.size.0 > previous_size.0
            || self.size.1 > previous_size.1)
            && (self.size.0 > width || self.size.1 > height)
        {
            self.fit_window(ui.ctx(), frame);
        }

        let mut clip_height = height;
        let clip_width = width;
        let row_height = (26. * pixels).ceil() as i32;
        let scroll_x = self.size.0 > clip_width;
        clip_height -= row_height * i32::from(scroll_x);
        let scroll_y = self.size.1 > clip_height;
        clip_height -= row_height * i32::from(scroll_y);
        clip_height = clip_height.max(1);
        let view = egui::Rect::from_min_size(
            area.min,
            egui::vec2(clip_width as f32 / pixels, clip_height as f32 / pixels),
        );
        ui.painter().rect_filled(view, 4., ui::BASE);
        ui.allocate_rect(view, egui::Sense::hover());
        for (axis, label, overflow) in [
            (0, "Horizontal", self.size.0 - clip_width),
            (1, "Vertical", self.size.1 - clip_height),
        ] {
            self.pan[axis] = self.pan[axis].clamp(0, overflow.max(0));
            if overflow > 0 {
                ui.add(
                    egui::Slider::new(&mut self.pan[axis], 0..=overflow)
                        .text(label)
                        .show_value(false),
                );
            }
        }
        let native_width = clip_width.min(self.size.0);
        let native_height = clip_height.min(self.size.1);
        let clip_x = x + (clip_width - native_width) / 2;
        let clip_y = y + (clip_height - native_height) / 2;
        let windows = self.windows.as_mut().unwrap();
        let geometry = [
            clip_x,
            clip_y,
            native_width,
            native_height,
            -self.pan[0],
            -self.pan[1],
            self.size.0,
            self.size.1,
        ];
        if windows.previous != Some(geometry) {
            move_child(windows.clip.0, clip_x, clip_y, native_width, native_height);
            move_child(
                windows.content.0,
                -self.pan[0],
                -self.pan[1],
                self.size.0,
                self.size.1,
            );
            windows.previous = Some(geometry);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(50));
        Ok(())
    }

    pub(crate) fn close(&mut self) {
        if let Some(windows) = self.windows.take() {
            let _ = self
                .plugin
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .close_editor();
            drop(windows);
        }
    }

    pub(crate) fn fit_window(&self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(parent) = hwnd(frame) else { return };
        let Some(area) = work_area(parent) else {
            return;
        };
        let scale = window_scale(parent);
        let available = egui::vec2(
            (area.right - area.left) as f32 / scale - 16.,
            (area.bottom - area.top) as f32 / scale - 42.,
        );
        let desired = egui::vec2(
            (self.size.0 as f32 / scale + 22.).max(470.),
            (self.size.1 as f32 / scale + self.chrome_height + 8.).max(320.),
        );
        if desired.x > available.x || desired.y > available.y {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(desired));
        }
    }

    pub(crate) fn native_piano_keys(&self, frame: &eframe::Frame) -> Option<u32> {
        let windows = self.windows.as_ref()?;
        let parent = hwnd(frame)?;
        if unsafe { GetForegroundWindow() } != parent {
            return Some(0);
        }
        let focus = unsafe { GetFocus() };
        if focus != windows.content.0 && unsafe { IsChild(windows.content.0, focus) } == 0 {
            return None;
        }
        let mut name = [0u16; 128];
        let count = unsafe { GetClassNameW(focus, name.as_mut_ptr(), name.len() as i32) }.max(0);
        let class = String::from_utf16_lossy(&name[..count as usize]).to_ascii_lowercase();
        let down = |key: i32| unsafe { GetAsyncKeyState(key) < 0 };
        if class == "edit"
            || class.starts_with("richedit")
            || [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
                .into_iter()
                .any(|key| down(i32::from(key)))
        {
            return Some(0);
        }
        let keys = b"AWSEDFTGYHUJKOLP"
            .iter()
            .copied()
            .map(i32::from)
            .chain([i32::from(VK_OEM_1)]);
        Some(keys.enumerate().fold(0, |mask, (index, key)| {
            mask | (u32::from(down(key)) << index)
        }))
    }

    pub(crate) fn focus_keyboard(&self, frame: &eframe::Frame) {
        if let Some(window) = hwnd(frame) {
            unsafe { SetFocus(window) };
        }
    }
}

impl Drop for NativeEditor {
    fn drop(&mut self) {
        self.close();
    }
}

struct Windows {
    content: Child,
    clip: Child,
    previous: Option<[i32; 8]>,
}

struct Child(HWND);

impl Child {
    fn new(parent: HWND) -> Result<Self> {
        let class = [83_u16, 84, 65, 84, 73, 67, 0]; // STATIC
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                parent,
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        if window.is_null() {
            bail!(
                "Could not create plug-in view: {}",
                std::io::Error::last_os_error()
            );
        }
        Ok(Self(window))
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

fn hwnd(frame: &eframe::Frame) -> Option<HWND> {
    match frame.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
        _ => None,
    }
}

fn work_area(window: HWND) -> Option<RECT> {
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info.rcWork)
}

fn window_scale(window: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(window) };
    if dpi > 0 { dpi as f32 / 96. } else { 1. }
}

fn move_child(window: HWND, x: i32, y: i32, width: i32, height: i32) {
    unsafe {
        SetWindowPos(
            window,
            null_mut(),
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}
