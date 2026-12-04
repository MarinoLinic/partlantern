use crate::{
    audio,
    project::{MidiClip, Note, Project, pitch_name},
    ui::{
        BASE, ClipKey, GREEN, LINE, PANEL, PluginSlot, QUIET, RULER, SIDEBAR, Studio, TEXT, color,
    },
};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2,
    vec2,
};

const HEADER: f32 = 194.;
const ROW: f32 = 58.;
const RULER_HEIGHT: f32 = 49.;
const LOOP_HEIGHT: f32 = 17.;
const LOOP_HANDLE: f32 = 6.;
const LOOP_TRACK: Color32 = Color32::from_rgb(34, 44, 51);

#[derive(Clone, Copy)]
enum LoopDrag {
    New(f64),
    Start(f64),
    End(f64),
}

impl LoopDrag {
    fn at(rect: Rect, span: f64, origin_x: f32, range: Option<(f64, f64)>, target: f64) -> Self {
        if let Some((a, b)) = range {
            let left = (origin_x - pos(rect, a, span)).abs();
            let right = (origin_x - pos(rect, b, span)).abs();
            if left.min(right) <= LOOP_HANDLE + 3. {
                return if left <= right {
                    Self::Start(b)
                } else {
                    Self::End(a)
                };
            }
        }
        Self::New(target)
    }

    fn bounds(self, target: f64, limit: f64) -> Option<(f64, f64)> {
        let target = target.clamp(0., limit);
        let (start, end) = match self {
            Self::New(anchor) => (anchor.min(target), anchor.max(target)),
            Self::Start(end) => (target.min((end - 0.05).max(0.)), end),
            Self::End(start) => (start, target.max((start + 0.05).min(limit))),
        };
        (end - start >= 0.05 - 1e-9).then_some((start, end))
    }
}

fn loop_menu(studio: &mut Studio, ui: &mut Ui) {
    if ui
        .add_enabled(studio.range.is_some(), egui::Button::new("Clear loop"))
        .clicked()
    {
        studio.clear_loop();
        ui.close();
    }
}

fn loop_strip(studio: &mut Studio, ui: &mut Ui, rect: Rect, span: f64, id: egui::Id) {
    let limit = studio.project.length().clamp(0., span);
    let hit = ui.interact(rect, id, Sense::click_and_drag());
    let mut range = studio.range;
    let mut drawing = false;
    if limit >= 0.05
        && let Some((origin, delta, finished)) = gesture(&hit)
    {
        let key = id.with("loop-drag");
        let drag = ui.ctx().data_mut(|data| {
            let drag = if hit.drag_started() {
                None
            } else {
                data.get_temp::<LoopDrag>(key)
            };
            let drag = drag.unwrap_or_else(|| {
                LoopDrag::at(
                    rect,
                    span,
                    origin.x,
                    studio.range,
                    studio.round(time(rect, origin.x, span)).min(limit),
                )
            });
            if finished {
                data.remove::<LoopDrag>(key);
            } else {
                data.insert_temp(key, drag);
            }
            drag
        });
        if let Some(bounds) = drag.bounds(studio.round(time(rect, origin.x + delta.x, span)), limit)
        {
            range = Some(bounds);
            drawing = true;
            if finished {
                studio.loop_range(bounds.0, bounds.1);
            }
        }
    }
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0., LOOP_TRACK);
    painter.hline(rect.x_range(), rect.bottom(), Stroke::new(1., LINE));
    if let Some((start, end)) = range {
        let tint = if drawing || studio.loop_enabled() {
            GREEN
        } else {
            QUIET
        };
        let left = pos(rect, start, span);
        let right = pos(rect, end, span);
        let fill = Rect::from_min_max(pos2(left, rect.top() + 1.), pos2(right, rect.bottom() - 1.));
        painter.rect_filled(fill, 3., tint.gamma_multiply(0.27));
        for x in [left, right] {
            let grip =
                Rect::from_center_size(pos2(x, rect.center().y), vec2(6., rect.height() - 4.));
            painter.rect_filled(grip, 2., tint);
        }
    } else if limit >= 0.05 {
        label(
            &painter,
            pos2(rect.left() + 9., rect.center().y),
            "Drag to set loop",
            10.,
            QUIET,
        );
    }
    if hit.hovered() && limit >= 0.05 {
        let on_handle = ui.input(|i| {
            i.pointer.hover_pos().is_some_and(|p| {
                range.is_some_and(|(a, b)| {
                    (p.x - pos(rect, a, span))
                        .abs()
                        .min((p.x - pos(rect, b, span)).abs())
                        <= LOOP_HANDLE + 3.
                })
            })
        });
        ui.ctx().set_cursor_icon(if on_handle {
            egui::CursorIcon::ResizeHorizontal
        } else {
            egui::CursorIcon::Crosshair
        });
    }
    hit.on_hover_text("Drag to select a loop. Drag either handle to adjust it.")
        .context_menu(|ui| loop_menu(studio, ui));
}

#[derive(Clone, Copy)]
struct PreviewNote {
    start: f64,
    end: f64,
    pitch: u8,
}

fn clip_previews(project: &Project, clips: &[MidiClip]) -> (Vec<Vec<PreviewNote>>, Vec<(u8, u8)>) {
    let mut groups = vec![Vec::new(); clips.len()];
    let mut pitches = vec![(127_u8, 0_u8); project.tracks.len()];
    for n in &project.notes {
        let Some(pitch_range) = pitches.get_mut(n.track) else {
            continue;
        };
        pitch_range.0 = pitch_range.0.min(n.pitch);
        pitch_range.1 = pitch_range.1.max(n.pitch);
        let boundary = clips
            .partition_point(|c| c.track < n.track || c.track == n.track && c.start <= n.start);
        if let Some(index) = boundary.checked_sub(1) {
            let c = &clips[index];
            if c.track == n.track && n.start < c.end {
                groups[index].push(PreviewNote {
                    start: n.start,
                    end: n.end.min(c.end),
                    pitch: n.pitch,
                });
            }
        }
    }
    (groups, pitches)
}

fn wheel_delta(input: &egui::InputState) -> f32 {
    input
        .raw
        .events
        .iter()
        .filter_map(|event| match event {
            egui::Event::MouseWheel { delta, .. } => Some(delta.y),
            _ => None,
        })
        .sum()
}

fn zoom_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add_sized([34., 28.], egui::Button::new(text))
}

fn gesture(hit: &egui::Response) -> Option<(Pos2, egui::Vec2, bool)> {
    let key = hit.id.with("mouse-press");
    if hit.drag_started()
        && let Some(origin) = hit.ctx.input(|input| input.pointer.press_origin())
    {
        hit.ctx.data_mut(|data| data.insert_temp(key, origin));
    }
    if !hit.dragged() && !hit.drag_stopped() {
        return None;
    }
    let origin = hit.ctx.data_mut(|data| {
        let saved = data.get_temp::<Pos2>(key);
        if hit.drag_stopped() {
            data.remove::<Pos2>(key);
        }
        saved
    })?;
    let current = hit
        .interact_pointer_pos()
        .or_else(|| hit.ctx.input(|input| input.pointer.latest_pos()))?;
    Some((origin, current - origin, hit.drag_stopped()))
}

fn pos(rect: Rect, time: f64, span: f64) -> f32 {
    rect.left() + rect.width() * (time / span) as f32
}
fn time(rect: Rect, x: f32, span: f64) -> f64 {
    (f64::from(((x - rect.left()) / rect.width()).clamp(0., 1.)) * span).max(0.)
}
fn label(painter: &egui::Painter, point: Pos2, text: impl AsRef<str>, size: f32, fg: Color32) {
    painter.text(
        point,
        Align2::LEFT_CENTER,
        text.as_ref(),
        FontId::proportional(size),
        fg,
    );
}

pub fn timeline(studio: &mut Studio, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Arrangement").strong().size(16.));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if zoom_button(ui, "+").on_hover_text("Zoom in").clicked() {
                studio.timeline_zoom = (studio.timeline_zoom * 1.35).min(14.);
            }
            if zoom_button(ui, "−").on_hover_text("Zoom out").clicked() {
                studio.timeline_zoom = (studio.timeline_zoom / 1.35).max(1.);
            }
            if zoom_button(ui, "Fit").clicked() {
                studio.timeline_zoom = 1.;
            }
            egui::ComboBox::from_id_salt("arrangement-grid")
                .width(54.)
                .selected_text(match studio.grid as i32 {
                    0 => "Off",
                    1 => "1/4",
                    2 => "1/8",
                    8 => "1/32",
                    _ => "1/16",
                })
                .show_ui(ui, |ui| {
                    for (division, label) in [
                        (0., "Off"),
                        (1., "1/4"),
                        (2., "1/8"),
                        (4., "1/16"),
                        (8., "1/32"),
                    ] {
                        ui.selectable_value(&mut studio.grid, division, label);
                    }
                });
            ui.label(egui::RichText::new("Snap").color(QUIET).small());
        });
    });
    ui.add_space(4.);
    let screen_width = ui.available_width().max(370.);
    let span = (studio.project.length() + studio.project.bar()).clamp(8., 300.);
    let lane_width = (screen_width - HEADER) * studio.timeline_zoom;
    let regions = studio.project.regions();
    let (previews, pitch_ranges) = clip_previews(&studio.project, &regions);
    let tracks = studio.project.tracks.len() + studio.project.audio_tracks.len();
    let bg = ui
        .available_height()
        .max(ROW * tracks as f32 + RULER_HEIGHT);
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .id_salt("arrangement-scroll")
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(HEADER, RULER_HEIGHT), Sense::hover());
                ui.painter().rect_filled(
                    rect,
                    egui::CornerRadius {
                        nw: 7,
                        ne: 0,
                        sw: 0,
                        se: 0,
                    },
                    RULER,
                );
                label(
                    ui.painter(),
                    pos2(rect.left() + 12., rect.top() + LOOP_HEIGHT / 2.),
                    "Loop",
                    10.,
                    if studio.loop_enabled() { GREEN } else { QUIET },
                );
                let (num, den) = studio.project.meter.unwrap_or((4, 4));
                label(
                    ui.painter(),
                    pos2(rect.left() + 12., rect.center().y + LOOP_HEIGHT / 2.),
                    format!("{:.0} BPM    {num}/{den}", studio.project.tempo),
                    12.,
                    QUIET,
                );
                let (ruler_rect, allocated) =
                    ui.allocate_exact_size(vec2(lane_width, RULER_HEIGHT), Sense::hover());
                ui.painter().rect_filled(
                    ruler_rect,
                    egui::CornerRadius {
                        nw: 0,
                        ne: 7,
                        sw: 0,
                        se: 0,
                    },
                    RULER,
                );
                let loop_rect = Rect::from_min_max(
                    ruler_rect.min,
                    pos2(ruler_rect.right(), ruler_rect.top() + LOOP_HEIGHT),
                );
                loop_strip(studio, ui, loop_rect, span, allocated.id.with("loop-strip"));
                let rect =
                    Rect::from_min_max(pos2(ruler_rect.left(), loop_rect.bottom()), ruler_rect.max);
                let response = ui.interact(
                    rect,
                    allocated.id.with("ruler-scrub"),
                    Sense::click_and_drag(),
                );
                ruler(ui.painter(), rect, &studio.project, span, 0., false);
                if let Some((a, b)) = studio.range {
                    let color = if studio.loop_enabled() { GREEN } else { QUIET };
                    let highlight = Rect::from_min_max(
                        pos2(pos(rect, a, span), rect.top()),
                        pos2(pos(rect, b, span), rect.bottom()),
                    );
                    ui.painter()
                        .rect_filled(highlight, 0., color.linear_multiply(0.13));
                }
                playhead(ui.painter(), rect, studio.time(), span, 0., true);
                if let Some(pointer) = response.interact_pointer_pos() {
                    let target = time(rect, pointer.x, span);
                    let shift = ui.input(|i| i.modifiers.shift);
                    let drag = gesture(&response);
                    if shift {
                        if let Some((anchor, _, _)) = drag {
                            studio.loop_range(
                                studio
                                    .round(time(rect, anchor.x, span))
                                    .min(studio.project.length()),
                                studio.round(target).min(studio.project.length()),
                            );
                        }
                    } else if response.clicked() || drag.is_some() {
                        studio.seek(target);
                    }
                }
                response.context_menu(|ui| loop_menu(studio, ui));
            });
            for track in 0..tracks {
                let midi = track < studio.project.tracks.len();
                let index = if midi {
                    track
                } else {
                    track - studio.project.tracks.len()
                };
                let name = if midi {
                    studio.project.tracks[index].name.clone()
                } else {
                    studio.project.audio_tracks[index].name.clone()
                };
                let row_color = color(track);
                let has_vst = midi && studio.project.tracks[index].instrument.is_some();
                ui.horizontal(|ui| {
                    let (head, _) = ui.allocate_exact_size(vec2(HEADER, ROW), Sense::hover());
                    ui.painter().rect_filled(head, 0., SIDEBAR);
                    ui.painter().rect_filled(
                        Rect::from_min_size(head.left_top(), vec2(3., ROW - 1.)),
                        0.,
                        row_color.gamma_multiply(0.8),
                    );
                    let title = Rect::from_min_max(
                        head.min + vec2(10., 4.),
                        pos2(
                            head.right() - if has_vst { 80. } else { 8. },
                            head.top() + 27.,
                        ),
                    );
                    let title_hit = ui
                        .interact(title, ui.scope_id().with(("track", track)), Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let short = if name.chars().count() > 23 {
                        name.chars().take(22).collect::<String>() + "…"
                    } else {
                        name
                    };
                    label(
                        &ui.painter().with_clip_rect(title),
                        title.left_center(),
                        &short,
                        14.,
                        TEXT,
                    );
                    title_hit
                        .on_hover_text(if midi {
                            "Right-click to change the instrument or track mix"
                        } else {
                            "Right-click for track mix"
                        })
                        .context_menu(|ui| {
                            if ui.button("Loop track").clicked() {
                                studio.loop_track(midi, index);
                                ui.close();
                            }
                            if midi {
                                ui.menu_button("Instrument", |ui| {
                                    studio.instrument_menu(ui, index)
                                });
                            }
                            mix_menu(studio, ui, midi, index);
                        });
                    if has_vst {
                        let button_rect = Rect::from_min_max(
                            pos2(head.right() - 75., head.top() + 4.),
                            pos2(head.right() - 9., head.top() + 27.),
                        );
                        let mut editor = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt(("track-editor", index))
                                .max_rect(button_rect)
                                .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
                        );
                        if editor
                            .add(
                                egui::Button::new(egui::RichText::new("Open VST").size(11.))
                                    .small()
                                    .wrap_mode(egui::TextWrapMode::Extend),
                            )
                            .on_hover_text("Open the plug-in editor and audition keyboard")
                            .clicked()
                        {
                            studio.open_plugin(PluginSlot::Instrument(index));
                        }
                    }
                    if midi {
                        let instrument = studio.project.tracks[index].instrument_name();
                        let area = Rect::from_min_max(
                            head.min + vec2(10., 29.),
                            pos2(head.right() - 9., head.bottom() - 5.),
                        );
                        let mut controls = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt(("track-instrument", index))
                                .max_rect(area)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        let choose = egui::Button::new(
                            egui::RichText::new(format!("{instrument}   ▾"))
                                .color(row_color)
                                .size(12.),
                        )
                        .truncate();
                        egui::containers::menu::MenuButton::from_button(choose)
                            .ui(&mut controls, |ui| studio.instrument_menu(ui, index))
                            .0
                            .on_hover_text(instrument);
                    } else {
                        label(
                            ui.painter(),
                            pos2(head.left() + 10., head.top() + 41.),
                            "Audio",
                            12.,
                            QUIET,
                        );
                    }
                    ui.painter().line_segment(
                        [head.left_bottom(), head.right_bottom()],
                        Stroke::new(1., LINE),
                    );
                    let (row, response) =
                        ui.allocate_exact_size(vec2(lane_width, ROW), Sense::click());
                    ui.painter()
                        .rect_filled(row, 0., if track % 2 == 0 { PANEL } else { SIDEBAR });
                    grid(ui.painter(), row, &studio.project, span, 0.);
                    ui.painter().line_segment(
                        [row.left_bottom(), row.right_bottom()],
                        Stroke::new(1., LINE),
                    );
                    if midi {
                        for (id, region) in
                            regions.iter().enumerate().filter(|(_, r)| r.track == index)
                        {
                            let key = ClipKey::Midi(id);
                            let name = if region.name.is_empty() {
                                short.as_str()
                            } else {
                                region.name.as_str()
                            };
                            clip_control(
                                studio,
                                ui,
                                row,
                                key,
                                (region.start, region.end),
                                name,
                                span,
                                row_color,
                                Some((&previews[id], pitch_ranges[index])),
                            );
                        }
                        if response.double_clicked()
                            && let Some(cursor) = response.interact_pointer_pos()
                            && !regions.iter().any(|r| {
                                r.track == index
                                    && r.start <= time(row, cursor.x, span)
                                    && r.end > time(row, cursor.x, span)
                            })
                        {
                            let start = studio.round(time(row, cursor.x, span)).min(299.98);
                            let upper = regions
                                .iter()
                                .filter(|r| r.track == index && r.start > start)
                                .map(|r| r.start)
                                .fold(300., f64::min);
                            let end = (start + studio.project.bar()).min(upper);
                            if end > start + 0.002 {
                                studio.update(
                                    |project| {
                                        project.midi_clips.push(MidiClip {
                                            track: index,
                                            start,
                                            end,
                                            name: short.clone(),
                                        })
                                    },
                                    "MIDI clip created",
                                );
                                if let Some(id) = studio
                                    .project
                                    .regions()
                                    .iter()
                                    .position(|r| r.track == index && r.start == start)
                                {
                                    studio.select_clip(ClipKey::Midi(id), true);
                                }
                            }
                        }
                    } else {
                        let clips = studio.project.audio_tracks[index].active().to_vec();
                        for (id, clip) in clips.iter().enumerate() {
                            clip_control(
                                studio,
                                ui,
                                row,
                                ClipKey::Audio(index, id),
                                (clip.start, clip.end()),
                                &short,
                                span,
                                row_color,
                                None,
                            );
                        }
                    }
                    playhead(ui.painter(), row, studio.time(), span, 0., false);
                });
            }
            let empty = bg - tracks as f32 * ROW - RULER_HEIGHT;
            if empty > 0. {
                ui.horizontal(|ui| {
                    let (gutter, _) = ui.allocate_exact_size(vec2(HEADER, empty), Sense::hover());
                    ui.painter().rect_filled(gutter, 0., SIDEBAR);
                    let (body, _) = ui.allocate_exact_size(vec2(lane_width, empty), Sense::hover());
                    ui.painter().rect_filled(body, 0., BASE);
                    grid(ui.painter(), body, &studio.project, span, 0.);
                    playhead(ui.painter(), body, studio.time(), span, 0., false);
                });
            }
        });
}

fn ruler(
    painter: &egui::Painter,
    rect: Rect,
    project: &Project,
    span: f64,
    origin: f64,
    small: bool,
) {
    let bar = project.bar().max(0.025);
    let stride = (span / bar / (f64::from(rect.width()) / 68.))
        .ceil()
        .max(1.) as usize;
    let first = (origin / bar).floor() as usize;
    let end = ((origin + span) / bar).ceil() as usize + 1;
    for index in first..end {
        if index % stride != 0 {
            continue;
        }
        let x = pos(rect, index as f64 * bar - origin, span);
        if x >= rect.left() && x <= rect.right() - 16. {
            painter.line_segment(
                [pos2(x, rect.top() + 3.), pos2(x, rect.bottom())],
                Stroke::new(1., LINE),
            );
            label(
                painter,
                pos2(x + 5., rect.center().y),
                format!("{}", index + 1),
                if small { 11. } else { 12. },
                QUIET,
            );
        }
    }
}

fn grid(painter: &egui::Painter, rect: Rect, project: &Project, span: f64, origin: f64) {
    let beat = project.beat();
    let bar = project.bar().max(0.025);
    for (step, line) in [(beat, LINE.gamma_multiply(0.65)), (bar, LINE)] {
        if rect.width() * ((step / span) as f32) < 13. {
            continue;
        }
        let first = (origin / step).ceil() as usize;
        let end = ((origin + span) / step).floor() as usize;
        for index in first..=end {
            let x = pos(rect, index as f64 * step - origin, span);
            painter.line_segment(
                [pos2(x, rect.top()), pos2(x, rect.bottom())],
                Stroke::new(1., line),
            );
        }
    }
}

fn playhead(painter: &egui::Painter, rect: Rect, at: f64, span: f64, origin: f64, cap: bool) {
    if at < origin || at > origin + span {
        return;
    }
    let x = pos(rect, at - origin, span);
    painter.line_segment(
        [pos2(x, rect.top()), pos2(x, rect.bottom())],
        Stroke::new(1.6, GREEN),
    );
    if cap {
        painter.add(egui::Shape::convex_polygon(
            vec![
                pos2(x - 5., rect.top()),
                pos2(x + 5., rect.top()),
                pos2(x, rect.top() + 7.),
            ],
            GREEN,
            Stroke::NONE,
        ));
    }
}

fn clip_control(
    studio: &mut Studio,
    ui: &mut Ui,
    row: Rect,
    key: ClipKey,
    bounds: (f64, f64),
    title: &str,
    span: f64,
    color: Color32,
    notes: Option<(&[PreviewNote], (u8, u8))>,
) {
    let (start, end) = bounds;
    let rect = Rect::from_min_max(
        pos2(pos(row, start, span), row.top() + 7.),
        pos2(
            pos(row, end, span).max(pos(row, start, span) + 5.),
            row.bottom() - 7.,
        ),
    );
    let hit = ui
        .interact(
            rect,
            ui.scope_id().with(("clip", format!("{key:?}"))),
            Sense::click_and_drag(),
        )
        .on_hover_and_drag_cursor(if ui.ctx().dragged_id().is_some() {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Grab
        });
    let selected = studio.clip == Some(key);
    let track_color = if selected {
        color
    } else {
        color.gamma_multiply(0.82)
    };
    ui.painter().rect_filled(rect, 5., track_color);
    if selected {
        ui.painter()
            .rect_stroke(rect, 5., Stroke::new(1., TEXT), StrokeKind::Inside);
    }
    if rect.width() > 10. {
        let inner = rect.shrink2(vec2(if rect.width() > 29. { 5. } else { 2. }, 2.));
        let p = ui.painter().with_clip_rect(inner);
        let title_band = Rect::from_min_max(inner.min, pos2(inner.right(), inner.top() + 17.));
        if rect.width() > 29. {
            label(
                &p.with_clip_rect(title_band),
                pos2(rect.left() + 8., title_band.center().y),
                title,
                12.,
                BASE,
            );
        }
        if let Some((notes, pitches)) = notes {
            let graph = Rect::from_min_max(
                pos2(
                    rect.left() + 2.,
                    if rect.width() > 29. {
                        title_band.bottom() + 1.
                    } else {
                        inner.top()
                    },
                ),
                pos2(rect.right() - 2., inner.bottom() - 2.),
            );
            note_preview(ui.painter(), graph, row, notes, pitches, span);
        } else if rect.width() > 29. {
            p.line_segment(
                [
                    pos2(rect.left() + 8., rect.bottom() - 7.),
                    pos2(rect.right() - 8., rect.bottom() - 7.),
                ],
                Stroke::new(1., BASE.gamma_multiply(0.7)),
            );
        }
    }
    if hit.clicked() || hit.double_clicked() {
        studio.select_clip(key, hit.double_clicked());
    }
    if let Some((_, delta, finished)) = gesture(&hit) {
        let shifted = rect.translate(vec2(delta.x, 0.));
        ui.painter()
            .rect_stroke(shifted, 5., Stroke::new(2., GREEN), StrokeKind::Inside);
        if finished && delta.x.abs() > 3. {
            let seconds = f64::from(delta.x / row.width()) * span;
            move_clip(
                studio,
                key,
                studio.round(start + seconds).min(300. - (end - start)),
                false,
            );
        }
    }
    hit.context_menu(|ui| {
        if ui.button("Open editor").clicked() {
            studio.select_clip(key, true);
            ui.close();
        }
        if ui.button("Loop clip").clicked() {
            studio.select_clip(key, false);
            studio.loop_range(start, end);
            ui.close();
        }
        if ui.button("Duplicate after clip").clicked() {
            move_clip(studio, key, end, true);
            ui.close();
        }
        if ui.button("Split at playhead").clicked() {
            split_clip(studio, key, studio.time());
            ui.close();
        }
        if ui.button("Delete clip").clicked() {
            delete_clip(studio, key);
            ui.close();
        }
    });
}

fn note_preview(
    painter: &egui::Painter,
    graph: Rect,
    row: Rect,
    notes: &[PreviewNote],
    (lowest, highest): (u8, u8),
    timeline_span: f64,
) {
    let painter = painter.with_clip_rect(graph);
    let middle = (f32::from(highest) + f32::from(lowest)) / 2.;
    let pitch_span = (f32::from(highest) - f32::from(lowest) + 2.).max(12.);
    let note_height = (graph.height() / pitch_span).clamp(1.25, 3.);
    for note in notes {
        let left = pos(row, note.start, timeline_span).max(graph.left());
        let right = pos(row, note.end, timeline_span).min(graph.right());
        if right < left {
            continue;
        }
        if left >= painter.clip_rect().right() || right < painter.clip_rect().left() {
            continue;
        }
        let y = graph.center().y - (f32::from(note.pitch) - middle) * graph.height() / pitch_span;
        let rect = Rect::from_min_size(
            pos2(left, y - note_height / 2.),
            vec2((right - left - 0.65).max(1.25), note_height),
        );
        painter.rect_filled(rect, 0.7, BASE);
    }
}

fn move_clip(studio: &mut Studio, key: ClipKey, to: f64, duplicate: bool) {
    let regions = studio.project.regions();
    studio.update(
        |project| match key {
            ClipKey::Midi(id) if id < regions.len() => {
                let clip = &regions[id];
                let shift = to - clip.start;
                let mut moved = clip.clone();
                moved.start += shift;
                moved.end += shift;
                if moved.end > 300.
                    || moved.start < 0.
                    || regions.iter().enumerate().any(|(i, c)| {
                        c.track == clip.track
                            && (duplicate || i != id)
                            && moved.start < c.end - 1e-7
                            && moved.end > c.start + 1e-7
                    })
                {
                    return;
                }
                project.midi_clips = regions.clone();
                if duplicate {
                    let notes: Vec<_> = project
                        .notes
                        .iter()
                        .filter(|n| {
                            n.track == clip.track && n.start >= clip.start && n.start < clip.end
                        })
                        .map(|n| {
                            let mut n = n.clone();
                            n.start += shift;
                            n.end += shift;
                            n
                        })
                        .collect();
                    let pedal: Vec<_> = project
                        .sustain
                        .iter()
                        .filter(|n| {
                            n.track == clip.track && n.time >= clip.start && n.time < clip.end
                        })
                        .map(|n| {
                            let mut n = n.clone();
                            n.time += shift;
                            n
                        })
                        .collect();
                    project.notes.extend(notes);
                    project.sustain.extend(pedal);
                    project.midi_clips.push(moved);
                } else {
                    for n in project.notes.iter_mut().filter(|n| {
                        n.track == clip.track && n.start >= clip.start && n.start < clip.end
                    }) {
                        n.start += shift;
                        n.end += shift;
                    }
                    for n in project.sustain.iter_mut().filter(|n| {
                        n.track == clip.track && n.time >= clip.start && n.time < clip.end
                    }) {
                        n.time += shift;
                    }
                    project.midi_clips[id] = moved;
                }
            }
            ClipKey::Audio(track, index) => {
                if let Some(row) = project.audio_tracks.get_mut(track) {
                    let clips = row.editable();
                    if let Some(old) = clips.get_mut(index) {
                        if to + old.duration <= 300. {
                            if duplicate {
                                let mut new = old.clone();
                                new.start = to;
                                clips.push(new);
                            } else {
                                old.start = to;
                            }
                        }
                    }
                }
            }
            _ => {}
        },
        if duplicate {
            "Clip duplicated"
        } else {
            "Clip moved"
        },
    );
}

fn split_clip(studio: &mut Studio, key: ClipKey, cut: f64) {
    let regions = studio.project.regions();
    studio.update(
        |project| match key {
            ClipKey::Midi(id) if id < regions.len() => {
                let region = &regions[id];
                if cut <= region.start + 0.002 || cut >= region.end - 0.002 {
                    return;
                }
                project.midi_clips = regions.clone();
                project.midi_clips[id].end = cut;
                project.midi_clips.push(MidiClip {
                    start: cut,
                    ..region.clone()
                });
                let mut split = Vec::new();
                for n in project.notes.iter_mut().filter(|n| {
                    n.track == region.track
                        && n.start >= region.start
                        && n.start < cut - 0.002
                        && n.end > cut + 0.002
                }) {
                    let at = cut - n.start;
                    let bend = n.offset(cut);
                    let mut tail = n.clone();
                    tail.start = cut;
                    if !n.bends.is_empty() {
                        tail.bends = std::iter::once((0., bend))
                            .chain(
                                n.bends
                                    .iter()
                                    .filter(|p| p.0 > at)
                                    .map(|(t, p)| (t - at, *p)),
                            )
                            .collect();
                        n.bends.retain(|point| point.0 < at);
                        n.bends.push((at, bend));
                    }
                    n.end = cut;
                    split.push(tail);
                }
                project.notes.extend(split);
            }
            ClipKey::Audio(track, id) => {
                let list = project.audio_tracks[track].editable();
                let Some(before) = list.get_mut(id) else {
                    return;
                };
                if cut > before.start + 0.002 && cut < before.end() - 0.002 {
                    let mut after = before.clone();
                    after.start = cut;
                    after.trim_start += cut - before.start;
                    after.duration = before.end() - cut;
                    before.duration = cut - before.start;
                    list.insert(id + 1, after);
                }
            }
            _ => {}
        },
        "Clip split",
    );
}

pub fn delete_clip(studio: &mut Studio, key: ClipKey) {
    let regions = studio.project.regions();
    studio.update(
        |project| match key {
            ClipKey::Midi(id) if id < regions.len() => {
                let clip = &regions[id];
                project.midi_clips = regions.clone();
                project.midi_clips.remove(id);
                project.notes.retain(|n| {
                    n.track != clip.track || n.start < clip.start || n.start >= clip.end
                });
                project
                    .sustain
                    .retain(|n| n.track != clip.track || n.time < clip.start || n.time >= clip.end);
            }
            ClipKey::Audio(track, index) => {
                let clips = project.audio_tracks[track].editable();
                if index < clips.len() {
                    clips.remove(index);
                }
            }
            _ => {}
        },
        "Clip deleted",
    );
    studio.clip = None;
    studio.piano = false;
}

fn mix_menu(studio: &mut Studio, ui: &mut Ui, midi: bool, index: usize) {
    let mut mix = if midi {
        studio.project.tracks[index].mix.clone()
    } else {
        studio.project.audio_tracks[index].mix.clone()
    };
    let mut changed = ui.checkbox(&mut mix.mute, "Mute").changed();
    changed |= ui.checkbox(&mut mix.solo, "Solo").changed();
    for (param, range, label) in [
        (&mut mix.gain_db, -60. ..=12., "Gain (dB)"),
        (&mut mix.pan, -1. ..=1., "Pan"),
        (&mut mix.reverb_send, 0. ..=1., "Reverb send"),
    ] {
        changed |= ui
            .add(egui::Slider::new(param, range).text(label))
            .changed();
    }
    changed |= effect_menu(ui, &mut mix.effects, |effect| {
        studio.open_plugin(crate::ui::PluginSlot::TrackEffect {
            midi,
            track: index,
            effect,
        });
    });
    if changed {
        studio.update(
            |project| {
                if midi {
                    project.tracks[index].mix = mix;
                } else {
                    project.audio_tracks[index].mix = mix;
                }
            },
            "Track mix updated",
        );
    }
}

pub(crate) fn effect_menu(
    ui: &mut Ui,
    effects: &mut Vec<crate::project::Effect>,
    mut edit: impl FnMut(usize),
) -> bool {
    let mut changed = false;
    ui.menu_button("Effects", |ui| {
        for (i, effect) in effects.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let label = effect
                    .vst
                    .as_ref()
                    .map(|v| crate::project::plugin_label(std::path::Path::new(&v.path)))
                    .unwrap_or_else(|| effect.kind.clone());
                changed |= ui
                    .checkbox(&mut effect.bypass, format!("Bypass {} · {label}", i + 1))
                    .changed();
                if effect.vst.is_some() && ui.button("Edit…").clicked() {
                    edit(i);
                    ui.close();
                }
            });
        }
        if ui.button("Add VST3 effect…").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("VST3", &["vst3"])
                .pick_file()
            {
                effects.push(crate::project::Effect {
                    kind: "vst3".into(),
                    vst: Some(crate::project::Plugin {
                        path: path.to_string_lossy().into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                });
                changed = true;
            }
        }
    });
    changed
}

pub fn editor(studio: &mut Studio, ui: &mut Ui, detached: bool) {
    let regions = studio.project.regions();
    let clip = studio.clip;
    let title = match clip {
        Some(ClipKey::Midi(index)) => regions
            .get(index)
            .map(|c| format!("Piano roll  /  {}", studio.project.tracks[c.track].name)),
        Some(ClipKey::Audio(track, _)) => studio
            .project
            .audio_tracks
            .get(track)
            .map(|t| format!("Waveform  /  {}", t.name)),
        None => None,
    };
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(title.as_deref().unwrap_or("Clip editor"))
                .size(16.)
                .strong(),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .small_button(if detached { "Dock" } else { "Hide" })
                .clicked()
            {
                if detached {
                    studio.detached = false;
                } else {
                    studio.piano = false;
                }
            }
            if ui
                .small_button(if detached {
                    "Maximize"
                } else {
                    "Open in window"
                })
                .clicked()
            {
                if detached {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                } else {
                    studio.detached = true;
                }
            }
            if matches!(clip, Some(ClipKey::Midi(_))) {
                if ui.small_button("+").on_hover_text("Zoom in").clicked() {
                    studio.piano_zoom = (studio.piano_zoom * 1.5).min(18.);
                }
                if ui.small_button("−").on_hover_text("Zoom out").clicked() {
                    studio.piano_zoom = (studio.piano_zoom / 1.5).max(1.);
                }
            }
        });
    });
    ui.add_space(5.);
    match clip {
        Some(ClipKey::Midi(index)) => {
            if let Some(clip) = regions.get(index) {
                piano(studio, ui, clip);
            }
        }
        Some(ClipKey::Audio(index, _)) => waveform(studio, ui, index),
        None => {
            ui.label("Double-click a clip in the arrangement.");
        }
    }
}

fn piano(studio: &mut Studio, ui: &mut Ui, clip: &MidiClip) {
    let notes: Vec<_> = studio
        .project
        .notes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.track == clip.track && n.start >= clip.start && n.start < clip.end)
        .map(|(i, n)| (i, n.clone()))
        .collect();
    let selected = studio.notes.clone();
    ui.horizontal(|ui| {
        if ui.small_button("Select all").clicked() {
            studio.notes = notes.iter().map(|(i, _)| *i).collect();
        }
        if ui
            .add_enabled(!selected.is_empty(), egui::Button::new("Quantize").small())
            .clicked()
        {
            let rounded = notes
                .iter()
                .filter(|(i, _)| selected.contains(i))
                .map(|(i, n)| {
                    (
                        *i,
                        studio
                            .round(n.start)
                            .clamp(clip.start, (clip.end - (n.end - n.start)).max(clip.start)),
                    )
                })
                .collect::<Vec<_>>();
            studio.update(
                |p| {
                    for (i, start) in rounded {
                        let n = &mut p.notes[i];
                        n.end += start - n.start;
                        n.start = start;
                    }
                },
                "Quantized notes",
            );
        }
        if let Some(index) = selected
            .first()
            .copied()
            .filter(|i| *i < studio.project.notes.len())
        {
            let mut velocity = studio.project.notes[index].velocity;
            if ui
                .add(
                    egui::DragValue::new(&mut velocity)
                        .range(1..=127)
                        .prefix("Velocity "),
                )
                .changed()
            {
                studio.update(
                    |p| {
                        for i in selected.iter().copied() {
                            if let Some(n) = p.notes.get_mut(i) {
                                n.velocity = velocity;
                            }
                        }
                    },
                    "Velocity updated",
                );
            }
            if selected.len() == 1 {
                edit_curve(studio, ui, index);
            }
        }
        if ui.small_button("Octave −").clicked() {
            studio.scroll_pitch -= 12;
        }
        if ui.small_button("Octave +").clicked() {
            studio.scroll_pitch += 12;
        }
    });
    let span = (clip.end - clip.start).max(0.002);
    let height = (ui.available_height() - 13.).max(112.);
    let area = Rect::from_min_size(
        ui.next_widget_position(),
        vec2(ui.available_width(), height),
    );
    let (pointer, zoom) = ui.input(|i| {
        (
            i.pointer.hover_pos(),
            if i.modifiers.ctrl { wheel_delta(i) } else { 0. },
        )
    });
    if zoom.abs() > 1.
        && let Some(pointer) = pointer.filter(|p| area.contains(*p))
    {
        let relative = (pointer.x - area.left() - 57.).max(0.);
        let scale = if zoom > 0. { 1.25 } else { 0.8 };
        let previous = studio.piano_zoom;
        studio.piano_zoom = (previous * scale).clamp(1., 32.);
        studio.piano_scroll =
            ((studio.piano_scroll + relative) * studio.piano_zoom / previous - relative).max(0.);
    }
    let width = (ui.available_width() - 57.).max(275.) * studio.piano_zoom;
    let mut pitches: Vec<_> = notes
        .iter()
        .map(|(_, note)| i32::from(note.pitch))
        .collect();
    pitches.sort_unstable();
    let center = pitches.get(pitches.len() / 2).copied().unwrap_or(63) + studio.scroll_pitch;
    let rows = (((height - 25.) / 10.5).floor() as i32).clamp(9, 64);
    let min = (center - rows / 2).clamp(0, 128 - rows);
    let max = min + rows - 1;
    let scroll = egui::ScrollArea::horizontal()
        .id_salt("piano-pan")
        .horizontal_scroll_offset(studio.piano_scroll)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            ui.horizontal(|ui| {
                let (label_rect, _) = ui.allocate_exact_size(vec2(57., 25.), Sense::hover());
                ui.painter().rect_filled(label_rect, 0., RULER);
                label(
                    ui.painter(),
                    label_rect.left_center() + vec2(8., 0.),
                    "Pitch",
                    11.,
                    QUIET,
                );
                let (ruler_rect, hit) =
                    ui.allocate_exact_size(vec2(width, 25.), Sense::click_and_drag());
                let hit = hit.on_hover_and_drag_cursor(egui::CursorIcon::Crosshair);
                ui.painter().rect_filled(ruler_rect, 0., RULER);
                ruler(
                    ui.painter(),
                    ruler_rect,
                    &studio.project,
                    span,
                    clip.start,
                    true,
                );
                if (hit.clicked() || hit.dragged() || hit.drag_started())
                    && let Some(pointer) = hit.interact_pointer_pos()
                {
                    studio.seek(clip.start + time(ruler_rect, pointer.x, span));
                }
                playhead(
                    ui.painter(),
                    ruler_rect,
                    studio.time(),
                    span,
                    clip.start,
                    true,
                );
            });
            ui.horizontal(|ui| {
                let (keyboard, _) = ui.allocate_exact_size(vec2(57., height - 25.), Sense::hover());
                let (body, empty) =
                    ui.allocate_exact_size(vec2(width, height - 25.), Sense::click_and_drag());
                if empty.hovered() {
                    let delta = ui.input(|i| {
                        if i.modifiers.shift {
                            0.
                        } else {
                            wheel_delta(i)
                        }
                    });
                    if delta.abs() > 1. {
                        studio.scroll_pitch = (studio.scroll_pitch
                            + if delta > 0. { 4 } else { -4 })
                        .clamp(-120, 120);
                    }
                }
                let row = body.height() / ((max - min + 1) as f32);
                let yc = |p: f32| body.top() + (max as f32 - p + 0.5) * row;
                let pitch =
                    |y: f32| (max - ((y - body.top()) / row).floor() as i32).clamp(min, max) as u8;
                let painter = ui.painter().with_clip_rect(body.union(keyboard));
                painter.rect_filled(body, 0., BASE);
                for p in min..=max {
                    let black = [1, 3, 6, 8, 10].contains(&(p % 12));
                    let y = yc(p as f32);
                    let gear = Rect::from_min_max(
                        pos2(keyboard.left(), y - row / 2.),
                        pos2(keyboard.right(), y + row / 2. - 1.),
                    );
                    let lane = Rect::from_min_max(
                        pos2(body.left(), y - row / 2.),
                        pos2(body.right(), y + row / 2. - 1.),
                    );
                    painter.rect_filled(
                        gear,
                        0.,
                        if black {
                            RULER
                        } else {
                            Color32::from_rgb(216, 224, 220)
                        },
                    );
                    painter.rect_filled(lane, 0., if black { BASE } else { PANEL });
                    if p % 12 == 0 && row >= 9. {
                        label(
                            &painter,
                            gear.left_center() + vec2(6., 0.),
                            pitch_name(p as u8),
                            row.min(13.),
                            BASE,
                        );
                    }
                }
                grid(&painter, body, &studio.project, span, clip.start);
                if empty.double_clicked()
                    && let Some(pointer) = empty.interact_pointer_pos()
                    && !notes.iter().any(|(_, n)| {
                        (yc(f32::from(n.pitch)) - pointer.y).abs() < row / 2.
                            && pointer.x >= pos(body, n.start - clip.start, span)
                            && pointer.x <= pos(body, n.end - clip.start, span)
                    })
                {
                    let start = studio
                        .round(time(body, pointer.x, span) + clip.start)
                        .clamp(clip.start, clip.end);
                    let end = (start + studio.project.beat() / studio.grid.max(1.)).min(clip.end);
                    if end - start >= 0.002 {
                        let key = pitch(pointer.y);
                        studio.update(
                            |p| {
                                p.notes.push(Note {
                                    start,
                                    end,
                                    pitch: key,
                                    velocity: 90,
                                    track: clip.track,
                                    bends: Vec::new(),
                                })
                            },
                            "Note added",
                        );
                    }
                }
                let active_color = color(clip.track);
                for (index, note) in &notes {
                    let selected = studio.notes.contains(index);
                    let size = (row * 0.72).max(3.);
                    let left = pos(body, note.start - clip.start, span);
                    let right = pos(body, note.end - clip.start, span).max(left + 4.);
                    let center = yc(note.pitch as f32);
                    let hitbox = Rect::from_min_max(
                        pos2(left, center - size / 2.),
                        pos2(right, center + size / 2.),
                    );
                    let response = ui.interact(
                        hitbox,
                        ui.scope_id().with(("note", index)),
                        Sense::click_and_drag(),
                    );
                    if note.bends.is_empty() {
                        painter.rect_filled(hitbox, 2., if selected { TEXT } else { active_color });
                    } else {
                        let mut trace =
                            vec![pos2(left, yc(note.pitch as f32 + note.offset(note.start)))];
                        trace.extend(note.bends.iter().map(|(t, p)| {
                            pos2(
                                pos(body, note.start + t - clip.start, span),
                                yc(note.pitch as f32 + p),
                            )
                        }));
                        trace.push(pos2(right, yc(note.pitch as f32 + note.offset(note.end))));
                        painter.add(egui::Shape::line(
                            trace,
                            Stroke::new(size, if selected { TEXT } else { active_color }),
                        ));
                    }
                    if response.clicked() || response.drag_started() {
                        let shift = ui.input(|i| i.modifiers.shift);
                        if shift {
                            if selected {
                                studio.notes.retain(|n| n != index);
                            } else {
                                studio.notes.push(*index);
                            }
                        } else if !selected {
                            studio.notes = vec![*index];
                        }
                    }
                    if response.hovered()
                        && ui
                            .input(|i| i.pointer.hover_pos())
                            .is_some_and(|p| right - p.x <= 6. && right - left > 8.)
                    {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    }
                    if let Some((from, delta, finished)) = gesture(&response) {
                        let resize = right - from.x <= 6. && right - left > 8.;
                        let pointer = from + delta;
                        let ghost = if resize {
                            Rect::from_min_max(
                                hitbox.min,
                                pos2(
                                    (hitbox.right() + delta.x).max(hitbox.left() + 2.),
                                    hitbox.bottom(),
                                ),
                            )
                        } else {
                            hitbox.translate(delta)
                        };
                        painter.rect_stroke(ghost, 2., Stroke::new(1., TEXT), StrokeKind::Inside);
                        if !finished {
                            continue;
                        }
                        let dt = f64::from(delta.x / body.width()) * span;
                        let transpose = (i32::from(pitch(pointer.y)) - i32::from(pitch(from.y)))
                            .clamp(-127, 127);
                        let fixed = if resize { note.end } else { note.start };
                        let snapped = if ui.input(|i| i.modifiers.alt) {
                            dt
                        } else {
                            studio.round(fixed + dt) - fixed
                        };
                        let selection = studio.notes.clone();
                        studio.update(
                            |project| {
                                for i in selection {
                                    let n = &mut project.notes[i];
                                    if resize {
                                        n.end = (n.end + snapped)
                                            .clamp(n.start + 0.002, clip.end.max(n.start + 0.002));
                                        let limit = n.end - n.start;
                                        n.bends.retain(|(at, _)| *at <= limit + 1e-9);
                                    } else {
                                        let duration = n.end - n.start;
                                        n.start = (n.start + snapped).clamp(
                                            clip.start,
                                            (clip.end - duration).max(clip.start),
                                        );
                                        n.end = n.start + duration;
                                        n.pitch =
                                            (i32::from(n.pitch) + transpose).clamp(0, 127) as u8;
                                    }
                                }
                            },
                            "Notes edited",
                        );
                    }
                }
                playhead(&painter, body, studio.time(), span, clip.start, false);
            });
        });
    studio.piano_scroll = scroll.state.clamped_offset().x;
}

fn edit_curve(studio: &mut Studio, ui: &mut Ui, index: usize) {
    ui.menu_button("Pitch curve", |ui| {
        let id = ui.scope_id().with(("bend-text", index));
        let original = &studio.project.notes[index];
        let mut text = ui
            .data_mut(|d| d.get_temp::<String>(id))
            .unwrap_or_else(|| {
                original
                    .bends
                    .iter()
                    .map(|(t, p)| format!("{t}:{p}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            });
        ui.label("Seconds and semitones");
        ui.add(egui::TextEdit::singleline(&mut text).hint_text("0:0, 0.25:5"));
        ui.data_mut(|d| d.insert_temp(id, text.clone()));
        if ui.button("Apply pitch curve").clicked() {
            let points = text
                .split(',')
                .filter(|s| !s.trim().is_empty())
                .map(|pair| {
                    let (t, p) = pair.split_once(':')?;
                    Some((t.trim().parse::<f64>().ok()?, p.trim().parse::<f32>().ok()?))
                })
                .collect::<Option<Vec<_>>>();
            if let Some(points) = points.filter(|p| {
                p.is_empty()
                    || p[0].0 == 0.
                        && p.iter().all(|(t, p)| {
                            t.is_finite() && p.abs() <= 48. && *t <= original.end - original.start
                        })
                        && p.windows(2).all(|x| x[0].0 < x[1].0)
            }) {
                studio.update(|p| p.notes[index].bends = points, "Pitch curve updated");
                ui.close();
            } else {
                studio.render_status =
                    "Set a curve starting at zero, within the duration of the note".into();
            }
        }
    });
}

fn waveform(studio: &mut Studio, ui: &mut Ui, index: usize) {
    let Some(clip) = studio.active_audio() else {
        return;
    };
    let list = studio.project.audio_tracks[index].takes.len();
    ui.horizontal(|ui| {
        let before = studio.take;
        egui::ComboBox::from_id_salt("take-list")
            .selected_text(if studio.take == 0 {
                "Clip audio".into()
            } else {
                format!("Take {}", studio.take)
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut studio.take, 0, "Clip audio");
                for take in 1..=list {
                    ui.selectable_value(&mut studio.take, take, format!("Take {take}"));
                }
            });
        if before != studio.take {
            studio.phrase = None;
            studio.load_wave();
        }
        if ui
            .add_enabled(studio.take > 0, egui::Button::new("Use phrase"))
            .clicked()
        {
            let (a, b) = studio.phrase.unwrap_or((clip.start, clip.end()));
            studio.update(
                |p| {
                    let old = p.audio_tracks[index].editable();
                    let mut next = Vec::new();
                    for active in old.iter() {
                        if active.end() <= a || active.start >= b {
                            next.push(active.clone());
                            continue;
                        }
                        if active.start + 0.002 < a {
                            let mut left = active.clone();
                            left.duration = a - left.start;
                            next.push(left);
                        }
                        if active.end() > b + 0.002 {
                            let mut right = active.clone();
                            right.start = b;
                            right.trim_start += b - active.start;
                            right.duration = active.end() - b;
                            next.push(right);
                        }
                    }
                    let mut chosen = clip.clone();
                    chosen.start = a;
                    chosen.duration = b - a;
                    chosen.trim_start += a - clip.start;
                    next.push(chosen);
                    next.sort_by(|a, b| a.start.total_cmp(&b.start));
                    *old = next;
                },
                "Vocal phrase placed",
            );
        }
        if ui
            .add_enabled(
                studio.take == 0 && studio.phrase.is_some(),
                egui::Button::new("Trim to phrase"),
            )
            .clicked()
            && let Some(ClipKey::Audio(_, id)) = studio.clip
            && let Some((a, b)) = studio.phrase
        {
            studio.update(
                |p| {
                    if let Some(active) = p.audio_tracks[index].editable().get_mut(id) {
                        active.trim_start += a - active.start;
                        active.start = a;
                        active.duration = b - a;
                    }
                },
                "Audio clip trimmed",
            );
            studio.phrase = None;
            studio.load_wave();
        }
        if ui.button("Vocal to MIDI").clicked() {
            studio.convert_phrase();
        }
    });
    let (rect, hover) = ui.allocate_exact_size(
        vec2(ui.available_width(), (ui.available_height() - 23.).max(80.)),
        Sense::click_and_drag(),
    );
    ui.painter().rect_filled(rect, 5., BASE);
    if let Some((a, b)) = studio.phrase {
        let band = Rect::from_min_max(
            pos2(pos(rect, a - clip.start, clip.duration), rect.top()),
            pos2(pos(rect, b - clip.start, clip.duration), rect.bottom()),
        );
        ui.painter()
            .rect_filled(band, 0., GREEN.gamma_multiply(0.2));
    }
    if let Some((_, wave)) = &studio.waveform {
        let width = rect.width() as usize;
        for column in 0..width {
            let left = column * wave.len() / width;
            let right = ((column + 1) * wave.len() / width)
                .max(left + 1)
                .min(wave.len());
            if left >= right {
                continue;
            }
            let (low, high) = wave[left..right]
                .iter()
                .map(|x| (x[0] + x[1]) * 0.5)
                .fold((0_f32, 0_f32), |(a, b), s| (a.min(s), b.max(s)));
            let x = rect.left() + column as f32;
            let amplitude = rect.height() * 0.47;
            ui.painter().line_segment(
                [
                    pos2(x, rect.center().y - high * amplitude),
                    pos2(x, rect.center().y - low * amplitude),
                ],
                Stroke::new(1., GREEN),
            );
        }
    }
    if let Some((from, delta, _)) = gesture(&hover) {
        let a = clip.start + time(rect, from.x, clip.duration);
        let b = clip.start + time(rect, from.x + delta.x, clip.duration);
        if (a - b).abs() > 0.002 {
            studio.phrase = Some((a.min(b), a.max(b)));
        }
    }
    let (a, b) = studio.phrase.unwrap_or((clip.start, clip.end()));
    ui.label(
        egui::RichText::new(format!("{a:.2}–{b:.2} s"))
            .color(QUIET)
            .small(),
    );
}

pub fn spectrum(ui: &mut Ui, output: Option<&audio::Output>) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width().max(350.), 165.), Sense::hover());
    ui.painter().rect_filled(rect, 4., BASE);
    let Some(output) = output else {
        return;
    };
    let samples = output.samples();
    if samples.is_empty() {
        return;
    }
    let count = 768;
    let start = audio::seconds(output.time(), output.rate).min(samples.len().saturating_sub(count));
    let mut points = Vec::new();
    for i in 0..90 {
        let f = 40_f32 * (16000_f32 / 40.).powf(i as f32 / 89.);
        let step = std::f32::consts::TAU * f / output.rate as f32;
        let (real, imag) = samples[start..samples.len().min(start + count)]
            .iter()
            .enumerate()
            .fold((0_f32, 0_f32), |(r, q), (i, s)| {
                let sample = (s[0] + s[1])
                    * 0.5
                    * (1. - (i as f32 / count as f32 * std::f32::consts::TAU).cos());
                let (a, b) = (i as f32 * step).sin_cos();
                (r + sample * b, q + sample * a)
            });
        let db = (20. * (real.hypot(imag) / count as f32).max(1e-5).log10()).clamp(-80., 0.);
        points.push(pos2(
            rect.left() + i as f32 / 89. * rect.width(),
            rect.top() + (-db / 80.) * rect.height(),
        ));
    }
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(1.7, GREEN)));
    ui.label(
        egui::RichText::new("40 Hz                                                       16 kHz")
            .color(QUIET)
            .small(),
    );
}
