use super::{
    Color, FontId, Note, Project, Rect, Surface, VideoColors, mix, paint_text, pos2, vec2,
};
use crate::notation::{Clef, DIVISIONS, Layout};
use eframe::egui::{
    Color32, FontData, FontFamily,
    epaint::text::{FontDefinitions, Fonts, LayoutJob, TextOptions},
};

const PAPER: Color = [249, 247, 240];
const INK: Color = [37, 40, 44];
const MUTED: Color = [105, 109, 113];
const RULE: Color = [163, 164, 164];
const ACCENT: Color = [33, 101, 149];
const FLAT_ORDER: [i32; 7] = [6, 2, 5, 1, 4, 0, 3];
const SHARP_ORDER: [i32; 7] = [3, 0, 4, 1, 5, 2, 6];

pub struct Score {
    scale: f32,
    field: Rect,
    strike: f32,
    beat_width: f32,
    spacing: f32,
    duration: f64,
    layout: Layout,
    piano_braces: Vec<(usize, usize)>,
    start_meter: (u8, u8),
    tempo: Option<f64>,
    fifths: i32,
    staffs: Vec<Staff>,
    marks: Vec<Mark>,
    beams: Vec<Beam>,
    rests: Vec<(usize, usize)>,
    glyphs: [Glyph; 8],
    colors: VideoColors,
}

struct Staff {
    name: String,
    bottom: f32,
    clef: Clef,
}

struct Mark {
    staff: usize,
    beat: f64,
    next: f64,
    step: i32,
    accidental: i8,
    units: u8,
    start: f64,
    end: f64,
    tied: bool,
    staccato: bool,
    stem: bool,
    up: bool,
    beam_tip: Option<i32>,
    stem_reference: i32,
}

struct Beam {
    staff: usize,
    from: f64,
    to: f64,
    step: i32,
    up: bool,
}

impl Score {
    pub fn new(
        project: &Project,
        notes: &[&Note],
        (width, height): (usize, usize),
        duration: f64,
        colors: VideoColors,
    ) -> Self {
        let (w, h) = (width as f32, height as f32);
        let scale = w.min(h) / 720.;
        let landscape = w > h;
        let margin = 30. * scale;
        let left = margin + if landscape { 151. } else { 135. } * scale;
        let field =
            Rect::from_min_max(pos2(left, 150. * scale), pos2(w - margin, h - 102. * scale));
        let strike = (field.left() + field.width() * 0.21).round();
        let beat_width = field.width() * if landscape { 0.089 } else { 0.133 };
        let layout = Layout::new(project, notes);
        let fifths = layout.fifths;
        let mut staffs = Vec::new();
        let mut staff_start = Vec::new();
        let mut piano_braces = Vec::new();
        for part in &layout.parts {
            staff_start.push(staffs.len());
            if part.clefs.len() == 2 {
                piano_braces.push((staffs.len(), staffs.len() + 1));
            }
            for (index, clef) in part.clefs.iter().enumerate() {
                let label = if landscape {
                    &part.name
                } else {
                    &part.short_name
                };
                staffs.push(Staff {
                    name: if index != 0 {
                        String::new()
                    } else {
                        match part.octave_shift {
                            1 => format!("{label}  8va"),
                            -1 => format!("{label}  8vb"),
                            _ => label.clone(),
                        }
                    },
                    bottom: 0.,
                    clef: *clef,
                });
            }
        }
        let mut bounds = vec![(0, 8); staffs.len()];
        let mut marks = Vec::new();
        let mut populated = vec![vec![false; layout.bars.len()]; staffs.len()];
        let mut accidental_at = std::collections::BTreeMap::new();
        for note in &layout.notes {
            let staff_index = staff_start[note.part] + note.staff;
            let staff = &staffs[staff_index];
            let (letter, accidental) = spelling(note.pitch, fifths);
            let step = letter - staff.clef.reference();
            let (bottom, top) = &mut bounds[staff_index];
            *bottom = (*bottom).min(step);
            *top = (*top).max(step);
            let mut tick = note.tick;
            while tick < note.end_tick {
                let bar_index = layout.bars.partition_point(|bar| bar.tick <= tick) - 1;
                let bar = &layout.bars[bar_index];
                populated[staff_index][bar_index] = true;
                let segment_end = (bar.tick + bar.units).min(note.end_tick);
                for units in duration_units(tick - bar.tick, segment_end - tick) {
                    let next = tick + i32::from(units);
                    let key = (staff_index, bar_index, letter);
                    let old = accidental_at.get(&key).copied().unwrap_or(2);
                    let sign = if tick == note.tick && old != accidental {
                        accidental_at.insert(key, accidental);
                        if accidental == 2 {
                            key_accidental(letter, fifths)
                        } else {
                            accidental
                        }
                    } else {
                        2
                    };
                    marks.push(Mark {
                        staff: staff_index,
                        beat: f64::from(tick) / f64::from(DIVISIONS),
                        next: f64::from(next) / f64::from(DIVISIONS),
                        step,
                        accidental: sign,
                        units,
                        start: note.start,
                        end: note.end,
                        tied: next < note.end_tick,
                        staccato: note.staccato && tick == note.tick,
                        stem: true,
                        up: step < 4,
                        beam_tip: None,
                        stem_reference: step,
                    });
                    tick = next;
                }
            }
        }
        // Give each part enough room for its ledger lines before allocating inter-staff gaps.
        let mut lanes = Vec::new();
        for (i, &(low, high)) in bounds.iter().enumerate() {
            let previous = lanes.last().copied().unwrap_or(0.);
            let gap = if i == 0 {
                0.
            } else if piano_braces.iter().any(|&(_, lower)| lower == i) {
                3.5
            } else {
                3.9
            };
            lanes.push(previous + gap + (high - low) as f32 * 0.5 + 2.4);
        }
        let extent = lanes.last().copied().unwrap_or(1.) + 1.8;
        let spacing = (field.height() / extent).min(12.0 * scale);
        let top = field.center().y - extent * spacing * 0.5;
        for (index, staff) in staffs.iter_mut().enumerate() {
            staff.bottom = top + (lanes[index] + bounds[index].0 as f32 * 0.5 - 0.8) * spacing;
        }
        let rests = populated
            .iter()
            .enumerate()
            .flat_map(|(staff, bars)| {
                bars.iter()
                    .enumerate()
                    .filter(|(_, populated)| !**populated)
                    .map(move |(bar, _)| (staff, bar))
            })
            .collect();
        let beams = prepare_beams(&layout, &mut marks);
        let start_meter = layout.bars[0].meter;
        let has_timed_bars = ["score_beat_map", "score_barlines"].into_iter().any(|key| {
            project
                .extra
                .get(key)
                .and_then(serde_json::Value::as_array)
                .is_some_and(|points| !points.is_empty())
        });
        let glyphs = glyphs(spacing);
        Self {
            scale,
            field,
            strike,
            beat_width,
            spacing,
            duration,
            layout,
            piano_braces,
            start_meter,
            tempo: (!has_timed_bars).then_some(project.tempo),
            fifths,
            staffs,
            marks,
            beams,
            rests,
            glyphs,
            colors,
        }
    }

    pub fn paint_backdrop(&self, screen: &mut Surface, project: &Project) {
        screen.fill(screen.bounds, PAPER);
        let scale = self.scale;
        let h = screen.bounds.height();
        let margin = 30. * scale;
        let right = self.field.right();
        let header = Rect::from_min_max(pos2(margin, 18. * scale), pos2(right, 86. * scale));
        paint_text(
            screen,
            &project.title,
            header,
            FontId::proportional(37. * scale),
            INK,
            false,
        );
        if let Some(credit) = project
            .extra
            .get("score_credit")
            .and_then(serde_json::Value::as_str)
        {
            let box_rect = Rect::from_min_max(pos2(margin, 85. * scale), pos2(right, 108. * scale));
            paint_text(
                screen,
                credit,
                box_rect,
                FontId::proportional(15. * scale),
                MUTED,
                false,
            );
        }
        rule(screen, margin, right, 127. * scale, scale, RULE);
        rule(screen, margin, right, h - 67. * scale, scale, RULE);
        self.paint_meter(screen, self.start_meter, false);
        let spacing = self.spacing;
        for staff in &self.staffs {
            let top = staff.bottom - 4. * spacing;
            let first_line = self.field.left() - 62. * scale;
            for line in 0..5 {
                rule(
                    screen,
                    first_line,
                    right,
                    top + line as f32 * spacing,
                    (0.9 * scale).max(0.8),
                    RULE,
                );
            }
            let name_box = Rect::from_min_max(
                pos2(margin, top - spacing * 0.3),
                pos2(first_line - 6. * scale, staff.bottom),
            );
            paint_text(
                screen,
                &staff.name,
                name_box,
                FontId::proportional(12. * scale),
                MUTED,
                false,
            );
            let (index, line, anchor) = match staff.clef {
                Clef::Treble => (0, 3., 0.60),
                Clef::Alto => (1, 2., 0.50),
                Clef::Bass => (2, 1., 0.24),
                Clef::Percussion => (7, 2., 0.50),
            };
            let x = first_line + spacing * 0.3;
            self.glyphs[index].paint(
                screen,
                x,
                top + line * spacing - self.glyphs[index].height as f32 * anchor,
                INK,
            );
            if self.fifths != 0 && staff.clef != Clef::Percussion {
                let flats = self.fifths < 0;
                let order = if flats { &FLAT_ORDER } else { &SHARP_ORDER };
                let glyph = &self.glyphs[if flats { 3 } else { 4 }];
                let start = x + self.glyphs[index].width as f32 + 3. * scale;
                let stride = (spacing * 0.79)
                    .min((self.field.left() - start) / self.fifths.unsigned_abs() as f32);
                for (i, letter) in order
                    .iter()
                    .take(self.fifths.unsigned_abs() as usize)
                    .enumerate()
                {
                    let mut step = (letter - staff.clef.reference()).rem_euclid(7);
                    if step < 2 {
                        step += 7;
                    }
                    let y = staff.bottom
                        - (step as f32 * spacing * 0.5)
                        - glyph.height as f32 * if flats { 0.73 } else { 0.5 };
                    glyph.paint(screen, start + i as f32 * stride, y, INK);
                }
            }
        }
        for &(upper, lower) in &self.piano_braces {
            let top = self.staffs[upper].bottom - 4. * spacing;
            let bottom = self.staffs[lower].bottom;
            let x = self.field.left() - 67. * scale;
            brace(screen, x, top, bottom, spacing, INK);
        }
    }

    pub fn paint(&self, screen: &mut Surface, time: f64) {
        let beat = self.layout.position(time) / f64::from(DIVISIONS);
        let x_at = |b: f64| self.strike + (b - beat) as f32 * self.beat_width;
        let elapsed = (time / self.duration.max(0.001)).clamp(0., 1.) as f32;
        let footer = screen.bounds.bottom() - 67. * self.scale;
        let left = 30. * self.scale;
        rule(
            screen,
            left,
            left + (self.field.right() - left) * elapsed,
            footer,
            2. * self.scale,
            ACCENT,
        );
        let bar = self
            .layout
            .bars
            .partition_point(|bar| bar.start <= time)
            .saturating_sub(1);
        let meter = self.layout.bars[bar].meter;
        if meter != self.start_meter {
            self.paint_meter(screen, meter, true);
        }
        let (Some(top), Some(bottom)) = (self.staffs.first(), self.staffs.last()) else {
            return;
        };
        let top = top.bottom - 6.1 * self.spacing;
        let bottom = bottom.bottom + 4.9 * self.spacing;
        screen.bounds = Rect::from_min_max(
            pos2(self.field.left(), self.field.top()),
            pos2(self.field.right(), self.field.bottom()),
        );
        vertical(
            screen,
            self.strike,
            top,
            bottom,
            8. * self.scale,
            mix(PAPER, ACCENT, 0.085),
        );
        for bar in &self.layout.bars {
            let x = x_at(f64::from(bar.tick) / f64::from(DIVISIONS)) - self.spacing * 0.82;
            if x < self.field.left() || x >= self.field.right() {
                continue;
            }
            vertical(
                screen,
                x,
                top + 2.1 * self.spacing,
                bottom - 4.9 * self.spacing,
                self.scale.max(1.),
                RULE,
            );
        }
        for &(staff, bar) in &self.rests {
            let bar = &self.layout.bars[bar];
            let x = x_at((f64::from(bar.tick) + f64::from(bar.units) * 0.5) / f64::from(DIVISIONS));
            if (self.field.left()..self.field.right()).contains(&x) {
                let y = self.staffs[staff].bottom - self.spacing * 3.;
                self.glyphs[6].paint(screen, x - self.spacing * 0.5, y, MUTED);
            }
        }
        let step = self.spacing * 0.5;
        for beam in &self.beams {
            let dx = self.spacing * if beam.up { 0.57 } else { -0.57 };
            let x0 = (x_at(beam.from) + dx).max(self.field.left());
            let x1 = (x_at(beam.to) + dx + 1.).min(self.field.right());
            if x1 > x0 {
                let y = self.staffs[beam.staff].bottom - beam.step as f32 * step;
                rule(screen, x0, x1, y, (self.spacing * 0.34).max(1.), INK);
            }
        }
        for mark in &self.marks {
            let x = x_at(mark.beat);
            let stop = x_at(mark.next);
            if stop + self.spacing < self.field.left()
                || x - self.spacing * 2.2 > self.field.right()
            {
                continue;
            }
            let staff = &self.staffs[mark.staff];
            let y = staff.bottom - mark.step as f32 * step;
            let active = mark.start <= time && time < mark.end && x <= self.strike + 0.01;
            let color = if active {
                ACCENT
            } else if x < self.strike {
                MUTED
            } else if self.colors == VideoColors::Gradient {
                mix(
                    INK,
                    MUTED,
                    ((x - self.strike) / self.field.width()).clamp(0., 1.) * 0.62,
                )
            } else {
                INK
            };
            if mark.tied {
                let tie_y = y + step * if mark.step >= 4 { -2.1 } else { 2.1 };
                tie(screen, x + step, stop - step, tie_y, step, color);
            }
            if x + self.spacing < self.field.left() {
                continue;
            }
            for ledger in (mark.step.min(-2)..=-2).chain(10..=mark.step) {
                if ledger % 2 == 0 && (mark.step <= -2 || ledger >= 10) {
                    rule(
                        screen,
                        x - self.spacing,
                        x + self.spacing,
                        staff.bottom - ledger as f32 * step,
                        self.scale.max(0.9),
                        color,
                    );
                }
            }
            // Right stems rise on low notes, left stems descend on high notes.
            let kind = rhythm(mark.units);
            let head = if kind.0 == 16 { 0.79 } else { 0.69 };
            ellipse(
                screen,
                pos2(x, y),
                vec2(head, 0.46) * self.spacing,
                color,
                kind.0 >= 8,
            );
            if kind.1 {
                ellipse(
                    screen,
                    pos2(x + self.spacing * 1.05, y - step * 0.28),
                    vec2(0.13, 0.13) * self.spacing,
                    color,
                    false,
                );
            }
            if kind.0 < 16 && mark.stem {
                let direction = if mark.up { -1. } else { 1. };
                let stem_x = x - direction * self.spacing * 0.57;
                let stem_tip = mark.beam_tip.map_or(
                    staff.bottom - mark.stem_reference as f32 * step
                        + direction * self.spacing * 3.03,
                    |tip| staff.bottom - tip as f32 * step,
                );
                vertical(
                    screen,
                    stem_x,
                    y.min(stem_tip),
                    y.max(stem_tip),
                    self.scale.max(1.),
                    color,
                );
                if kind.0 <= 2 && mark.beam_tip.is_none() {
                    for i in 0..if kind.0 == 1 { 2 } else { 1 } {
                        let hook = stem_tip - i as f32 * direction * self.spacing * 0.68;
                        tie(
                            screen,
                            stem_x,
                            stem_x + self.spacing * 0.92,
                            hook + self.spacing * 0.28,
                            step * 0.73,
                            color,
                        );
                    }
                }
            }
            if mark.staccato {
                ellipse(
                    screen,
                    pos2(x, y + step * if mark.up { 1.6 } else { -1.6 }),
                    vec2(0.15, 0.15) * self.spacing,
                    color,
                    false,
                );
            }
            let sign = match mark.accidental {
                -1 => 3,
                1 => 4,
                0 => 5,
                _ => continue,
            };
            let glyph = &self.glyphs[sign];
            let y = y - glyph.height as f32 * if sign == 3 { 0.75 } else { 0.5 };
            glyph.paint(
                screen,
                x - self.spacing * 1.22 - glyph.width as f32 * 0.5,
                y,
                color,
            );
        }
        vertical(
            screen,
            self.strike,
            top,
            bottom,
            (self.scale * 1.15).max(1.),
            ACCENT,
        );
    }

    fn paint_meter(&self, screen: &mut Surface, (numerator, denominator): (u8, u8), clear: bool) {
        let scale = self.scale;
        let h = screen.bounds.bottom();
        let field = Rect::from_min_max(
            pos2(30. * scale, h - 58. * scale),
            pos2(260. * scale, h - 20. * scale),
        );
        if clear {
            screen.fill(field, PAPER);
        }
        let mut meter = format!("{numerator}/{denominator}");
        if let Some(tempo) = self.tempo {
            meter.push_str(&format!("  ·  {tempo:.0} BPM"));
        }
        paint_text(
            screen,
            &meter,
            field,
            FontId::monospace(15. * scale),
            MUTED,
            false,
        );
    }
}

fn prepare_beams(layout: &Layout, marks: &mut [Mark]) -> Vec<Beam> {
    marks.sort_by(|a, b| {
        a.staff
            .cmp(&b.staff)
            .then(a.beat.total_cmp(&b.beat))
            .then(a.units.cmp(&b.units))
            .then(a.step.cmp(&b.step))
    });
    let mut chords = Vec::new();
    let mut start = 0;
    while start < marks.len() {
        let mark = &marks[start];
        let count = marks[start..].partition_point(|next| {
            next.staff == mark.staff && next.beat == mark.beat && next.units == mark.units
        });
        let range = start..start + count;
        let chord = &mut marks[range.clone()];
        let up = chord.iter().map(|mark| mark.step).sum::<i32>() < chord.len() as i32 * 4;
        set_stems(chord, up, None);
        chords.push(range);
        start += count;
    }

    let mut beams = Vec::new();
    let mut first = 0;
    while first < chords.len() {
        let mark = &marks[chords[first].start];
        let staff = mark.staff;
        let at = (mark.beat * f64::from(DIVISIONS)).round() as i32;
        let bar = &layout.bars[layout.bars.partition_point(|bar| bar.tick <= at) - 1];
        let (top, bottom) = bar.meter;
        let pulse = if top > 3 && top % 3 == 0 {
            3 * DIVISIONS * 4 / i32::from(bottom)
        } else {
            DIVISIONS
        };
        let window_end =
            (bar.tick + ((at - bar.tick) / pulse + 1) * pulse).min(bar.tick + bar.units);
        let mut end = first + 1;
        while end < chords.len() {
            let prev = &marks[chords[end - 1].start];
            let next = &marks[chords[end].start];
            if next.staff != staff
                || next.beat * f64::from(DIVISIONS) >= f64::from(window_end)
                || prev.units > 3
                || next.units > 3
                || prev.next != next.beat
            {
                break;
            }
            end += 1;
        }
        if end > first + 1 {
            let group = &marks[chords[first].start..chords[end - 1].end];
            let up = group.iter().map(|mark| mark.step).sum::<i32>() < group.len() as i32 * 4;
            let tip = if up {
                group.iter().map(|mark| mark.step).max().unwrap() + 6
            } else {
                group.iter().map(|mark| mark.step).min().unwrap() - 6
            };
            beams.push(Beam {
                staff,
                from: group[0].beat,
                to: group[group.len() - 1].beat,
                step: tip,
                up,
            });
            let secondary = tip + if up { -2 } else { 2 };
            for window in chords[first..end].windows(2) {
                let a = &marks[window[0].start];
                let b = &marks[window[1].start];
                if a.units == 1 && b.units == 1 {
                    beams.push(Beam {
                        staff,
                        from: a.beat,
                        to: b.beat,
                        step: secondary,
                        up,
                    });
                }
            }
            for window in &chords[first..end] {
                set_stems(&mut marks[window.clone()], up, Some(tip));
            }
        }
        first = end;
    }
    beams
}

fn set_stems(chord: &mut [Mark], up: bool, tip: Option<i32>) {
    let end = chord.len() - 1;
    let (anchor, other) = if up { (0, end) } else { (end, 0) };
    let reference = chord[other].step;
    for (i, mark) in chord.iter_mut().enumerate() {
        mark.up = up;
        mark.stem = i == anchor;
        mark.stem_reference = reference;
        mark.beam_tip = tip;
    }
}

fn duration_units(mut tick: i32, mut length: i32) -> Vec<u8> {
    let mut out = Vec::new();
    while length > 0 {
        let unit = [16, 12, 8, 6, 4, 3, 2, 1]
            .into_iter()
            .find(|&n| {
                n <= length
                    && (n == length
                        || tick
                            % if n >= 4 {
                                4
                            } else if n > 1 {
                                2
                            } else {
                                1
                            }
                            == 0)
            })
            .unwrap();
        out.push(unit as u8);
        tick += unit;
        length -= unit;
    }
    out
}

fn key_accidental(letter: i32, fifths: i32) -> i8 {
    let order = if fifths < 0 { FLAT_ORDER } else { SHARP_ORDER };
    if order[..fifths.unsigned_abs() as usize].contains(&letter.rem_euclid(7)) {
        fifths.signum() as i8
    } else {
        0
    }
}

fn brace(screen: &mut Surface, x: f32, top: f32, bottom: f32, spacing: f32, color: Color) {
    screen.shade(
        Rect::from_min_max(pos2(x - spacing, top), pos2(x + 2., bottom)),
        |u, y| {
            let edge = ((y - top) / (bottom - top).max(1.)) * 2.;
            let curve = (edge.fract() * std::f32::consts::PI).sin();
            let center = x - 0.60 * spacing * curve;
            (color, (1.5 - (u - center).abs()).clamp(0., 1.))
        },
    );
}

fn spelling(pitch: i32, fifths: i32) -> (i32, i8) {
    const SHARP: [(i32, i8); 12] = [
        (0, 0),
        (0, 1),
        (1, 0),
        (1, 1),
        (2, 0),
        (3, 0),
        (3, 1),
        (4, 0),
        (4, 1),
        (5, 0),
        (5, 1),
        (6, 0),
    ];
    const FLAT: [(i32, i8); 12] = [
        (0, 0),
        (1, -1),
        (1, 0),
        (2, -1),
        (2, 0),
        (3, 0),
        (4, -1),
        (4, 0),
        (5, -1),
        (5, 0),
        (6, -1),
        (6, 0),
    ];
    let (letter, accidental) = if fifths < 0 { FLAT } else { SHARP }[pitch.rem_euclid(12) as usize];
    let order = if fifths < 0 { FLAT_ORDER } else { SHARP_ORDER };
    let key = if order[..fifths.unsigned_abs() as usize].contains(&letter) {
        fifths.signum() as i8
    } else {
        0
    };
    (
        pitch.div_euclid(12) * 7 - 7 + letter,
        if accidental == key { 2 } else { accidental },
    )
}

fn rhythm(units: u8) -> (u8, bool) {
    [
        (16, false),
        (12, true),
        (8, false),
        (6, true),
        (4, false),
        (3, true),
        (2, false),
        (1, false),
    ]
    .into_iter()
    .min_by_key(|(d, _)| units.abs_diff(*d))
    .map(|(d, dot)| (if dot { d * 2 / 3 } else { d }, dot))
    .unwrap_or((4, false))
}

fn rule(screen: &mut Surface, x: f32, end: f32, y: f32, width: f32, color: Color) {
    screen.fill(
        Rect::from_min_max(pos2(x, y - width * 0.5), pos2(end, y + width * 0.5)),
        color,
    );
}

fn vertical(screen: &mut Surface, x: f32, y: f32, end: f32, width: f32, color: Color) {
    screen.fill(
        Rect::from_min_max(pos2(x - width * 0.5, y), pos2(x + width * 0.5, end)),
        color,
    );
}

fn ellipse(
    screen: &mut Surface,
    center: super::Pos2,
    radius: eframe::egui::Vec2,
    color: Color,
    hollow: bool,
) {
    screen.shade(
        Rect::from_center_size(center, radius * 2. + vec2(2., 2.)),
        |x, y| {
            let dy = (y - center.y) / radius.y;
            let dx = (x - center.x) / radius.x + dy * 0.26;
            let edge = dx.hypot(dy);
            let alpha = ((1. - edge) * radius.y + 0.5).clamp(0., 1.);
            let cutout = if hollow {
                ((edge - 0.58) * radius.y + 0.5).clamp(0., 1.)
            } else {
                1.
            };
            (color, alpha * cutout)
        },
    );
}

fn tie(screen: &mut Surface, from: f32, to: f32, y: f32, rise: f32, color: Color) {
    if to - from < 1. {
        return;
    }
    screen.shade(
        Rect::from_min_max(pos2(from, y - rise - 2.), pos2(to, y + 2.)),
        |x, v| {
            let u = (x - from) / (to - from);
            let center = y - 4. * rise * u * (1. - u);
            (color, (1.4 - (v - center).abs()).clamp(0., 1.))
        },
    );
}

struct Glyph {
    width: usize,
    height: usize,
    alpha: Vec<u8>,
}

fn glyphs(spacing: f32) -> [Glyph; 8] {
    let mut definitions = FontDefinitions::default();
    let name = "Bravura";
    let family = FontFamily::Name(name.into());
    definitions.font_data.insert(
        name.into(),
        FontData::from_static(include_bytes!("../../../assets/fonts/Bravura.otf")).into(),
    );
    definitions
        .families
        .insert(family.clone(), vec![name.into()]);
    let mut fonts = Fonts::new(TextOptions::default(), definitions);
    [
        "\u{e050}", "\u{e05c}", "\u{e062}", "\u{e260}", "\u{e262}", "\u{e261}", "\u{e4e3}",
        "\u{e069}",
    ]
    .map(|character| {
        let job = LayoutJob::simple_singleline(
            character.into(),
            FontId::new(spacing * 4., family.clone()),
            Color32::WHITE,
        );
        let galley = fonts.with_pixels_per_point(1.).layout_job(job);
        let atlas = fonts.image();
        let tex = galley.rows[0].glyphs[0].uv_rect;
        let (width, height) = (tex.size.x as usize, tex.size.y as usize);
        let mut alpha = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                alpha.push(atlas[(tex.min[0] as usize + x, tex.min[1] as usize + y)].a());
            }
        }
        Glyph {
            width,
            height,
            alpha,
        }
    })
}

impl Glyph {
    fn paint(&self, screen: &mut Surface, x: f32, y: f32, color: Color) {
        let (x, y) = (x.round(), y.round());
        let rect = Rect::from_min_size(pos2(x, y), vec2(self.width as f32, self.height as f32));
        screen.shade(rect, |u, v| {
            let a = self.alpha[(v - y) as usize * self.width + (u - x) as usize];
            (color, f32::from(a) / 255.)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rubato_bars_place_the_downbeat_under_the_playhead() {
        let mut project = Project::default();
        project.extra.insert(
            "score_barlines".into(),
            serde_json::json!([0., 4., 8.6, 12.6]),
        );
        let layout = Layout::new(&project, &[]);
        assert_eq!(layout.position(8.6) / 4., 8.);
        assert!((layout.position(6.3) / 4. - 6.).abs() < 1e-8);
        assert_eq!(spelling(63, -3), (30, 2));
        assert_eq!(spelling(64, -3), (30, 0));
    }
}
