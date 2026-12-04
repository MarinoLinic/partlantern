use super::{COLORS, VideoColors, VideoStyle, VideoView};
use crate::project::{Note, Project};
use eframe::egui::{
    Color32, FontId, Pos2, Rect,
    epaint::text::{FontDefinitions, Fonts, LayoutJob, TextOptions},
    pos2, vec2,
};

type Color = [u8; 3];
mod monochrome;
mod sheet_music;
const LOOK_AHEAD: f64 = 3.2;
const SPARK_LIFETIME: f64 = 1.15;
const STAGE: Color = [3, 3, 6];
const VIOLET: Color = [102, 76, 208];
const ROSE: Color = [245, 53, 104];
const AMBER: Color = [255, 190, 82];
const PEARL: Color = [255, 249, 232];

pub struct Scene {
    notes: Vec<Note>,
    running_end: Vec<f64>,
    unisons: Vec<u16>,
    colors: VideoColors,
    multiple_voices: bool,
    keyboard: Keyboard,
    field: Rect,
    view: VideoView,
    frame_size: (usize, usize),
    scale: f32,
    duration: f64,
    backdrop: Vec<u8>,
    progress: Rect,
    print: Option<monochrome::Layout>,
    score: Option<sheet_music::Score>,
}

impl Scene {
    pub const SIGNAL_SAMPLES: usize = 4096;

    pub fn new(
        project: &Project,
        view: VideoView,
        (width, height): (usize, usize),
        duration: f64,
        colors: VideoColors,
        style: VideoStyle,
    ) -> Self {
        let solo = project
            .tracks
            .iter()
            .map(|track| &track.mix)
            .chain(project.audio_tracks.iter().map(|track| &track.mix))
            .any(|mix| mix.solo && !mix.mute);
        let mut notes: Vec<_> = project
            .notes
            .iter()
            .filter(|note| {
                let mix = &project.tracks[note.track].mix;
                !mix.mute && (!solo || mix.solo)
            })
            .collect();
        notes.sort_by(|a, b| a.start.total_cmp(&b.start));
        let multiple_voices = project
            .notes
            .first()
            .is_some_and(|first| project.notes.iter().any(|note| note.track != first.track));
        let mut unisons = vec![0; notes.len()];
        if multiple_voices {
            let mut active = [const { Vec::<usize>::new() }; 128];
            for (index, note) in notes.iter().enumerate() {
                if !note.bends.is_empty() {
                    continue;
                }
                let same_key = &mut active[note.pitch as usize];
                same_key.retain(|&other| notes[other].end > note.start);
                for &other in same_key.iter() {
                    let earlier = notes[other];
                    if earlier.track != note.track {
                        let voices = (1 << earlier.track) | (1 << note.track);
                        unisons[other] |= voices;
                        unisons[index] |= voices;
                    }
                }
                same_key.push(index);
            }
        }
        let scale = width.min(height) as f32 / 720.;
        let inset = match view {
            VideoView::Falling => 9.,
            VideoView::Sideways => 36.,
        };
        let mut field = Rect::from_min_max(
            pos2((inset * scale).round(), (8. * scale).round()),
            pos2(
                width as f32 - (9. * scale).round(),
                height as f32 - (118. * scale).round(),
            ),
        );
        let score = (style == VideoStyle::SheetMusic)
            .then(|| sheet_music::Score::new(project, &notes, (width, height), duration, colors));
        let print = (style == VideoStyle::Monochrome)
            .then(|| monochrome::Layout::new(&mut field, view, scale));
        let (span, travel) = match view {
            VideoView::Falling => (field.width(), field.height()),
            VideoView::Sideways => (field.height(), field.width()),
        };
        let keyboard = Keyboard::new(&notes, span, travel, scale);
        let mut backdrop = vec![0; width * height * 3];
        let mut screen = Surface::screen(&mut backdrop, (width, height));
        screen.fill(
            screen.bounds,
            if print.is_some() {
                monochrome::PAPER
            } else {
                STAGE
            },
        );
        let margin = (31. * scale).round();
        let progress = Rect::from_min_size(
            pos2(margin, height as f32 - (25. * scale).round()),
            vec2(width as f32 - 2. * margin, (2. * scale).max(1.)),
        );
        screen.fill(
            progress,
            if print.is_some() {
                monochrome::RULE
            } else {
                [43, 41, 49]
            },
        );
        let caption = Rect::from_min_max(
            pos2(margin, field.bottom()),
            pos2(width as f32 - margin, progress.top()),
        );
        if let Some(score) = &score {
            score.paint_backdrop(&mut screen, project);
        } else if let Some(layout) = &print {
            layout.paint_backdrop(&mut screen, &project.title, caption, scale);
        } else {
            paint_title(&mut screen, &project.title, caption, scale);
        }

        if score.is_none() {
            let mut stage = Surface::stage(&mut backdrop, (width, height), field, view);
            if print.is_some() {
                stage.fill(stage.bounds, monochrome::ROLL);
            } else {
                stage.shade(stage.bounds, |u, v| {
                    let center = (1. - (2. * u / span - 1.).abs()).powi(2);
                    let near_keys = (v / keyboard.strike).min(1.).powi(4);
                    (mix(STAGE, [18, 14, 25], near_keys * center), 1.)
                });
            }
            for (pitch, x) in keyboard.keys() {
                if pitch % 12 == 0 {
                    let seam = x - keyboard.unit * 0.5;
                    let rail = Rect::from_min_max(
                        pos2(seam, 0.),
                        pos2(seam + scale.max(1.), keyboard.strike),
                    );
                    stage.shade(rail, |_, v| {
                        if print.is_some() {
                            (monochrome::RULE, 0.64)
                        } else {
                            ([49, 44, 58], 0.04 + v / keyboard.strike * 0.25)
                        }
                    });
                }
            }
            stage.fill(
                Rect::from_min_max(pos2(0., keyboard.strike - 6. * scale), pos2(span, travel)),
                if print.is_some() {
                    monochrome::INK
                } else {
                    [8, 7, 11]
                },
            );
            for sharp in [false, true] {
                for (pitch, x) in keyboard.keys().filter(|(pitch, _)| black(*pitch) == sharp) {
                    keyboard.paint_key(&mut stage, pitch, x, None, print.is_some());
                }
            }
            if print.is_none() {
                stage.shade(
                    Rect::from_min_max(
                        pos2(0., keyboard.strike - 6. * scale),
                        pos2(span, keyboard.strike),
                    ),
                    |u, v| {
                        let rim = (1. - ((keyboard.strike - v) / scale - 4.).abs() / 1.7).max(0.);
                        let spotlight = 1. - (2. * u / span - 1.).abs().powi(2);
                        (
                            mix(
                                [11, 9, 16],
                                [126, 117, 139],
                                rim * (0.33 + 0.62 * spotlight),
                            ),
                            1.,
                        )
                    },
                );
            }
        }
        let mut last_end: f64 = 0.;
        let running_end = notes
            .iter()
            .map(|note| {
                last_end = last_end.max(note.end + SPARK_LIFETIME);
                last_end
            })
            .collect();
        Self {
            notes: notes.into_iter().cloned().collect(),
            running_end,
            unisons,
            colors,
            multiple_voices,
            keyboard,
            field,
            view,
            frame_size: (width, height),
            scale,
            duration,
            backdrop,
            progress,
            print,
            score,
        }
    }

    pub fn paint(&self, canvas: &mut [u8], time: f64, signal: Option<(&[f32], u32)>) {
        canvas.copy_from_slice(&self.backdrop);
        if let Some(score) = &self.score {
            score.paint(&mut Surface::screen(canvas, self.frame_size), time);
            return;
        }
        let keyboard = &self.keyboard;
        let strike = keyboard.strike;
        let mut stage = Surface::stage(canvas, self.frame_size, self.field, self.view);
        let mut hit = [None; 128];
        let mut attacks = [None; 128];
        let first = self.running_end.partition_point(|end| *end <= time);
        for (offset, note) in self.notes[first..]
            .iter()
            .take_while(|note| note.start <= time + LOOK_AHEAD)
            .enumerate()
        {
            if note.end + SPARK_LIFETIME <= time {
                continue;
            }
            let palette = if self.print.is_some() {
                monochrome::note_palette(note.track, self.colors)
            } else {
                NotePalette::new(note.track, self.multiple_voices, self.colors)
            };
            let pitch = |t| f32::from(note.pitch) + note.offset(t);
            let lanes = self.unisons[first + offset];
            let lane_count = lanes.count_ones().max(1) as f32;
            let lane_index = (lanes & ((1 << note.track) - 1)).count_ones() as f32;
            let key_width = keyboard.unit * if black(note.pitch) { 0.64 } else { 0.84 };
            let x = |t| {
                keyboard.position(pitch(t)) + key_width * ((lane_index + 0.5) / lane_count - 0.5)
            };
            let age = time - note.start;
            if age >= 0. && note.end > time {
                let key = pitch(time).round().clamp(0., 127.) as usize;
                let intensity = 0.47 + f32::from(note.velocity) / 235.;
                let strength = (0.48 + 0.52 * (-age * 7.5).exp() as f32) * intensity;
                let mut current = Hit {
                    x: x(time),
                    color: palette.warm,
                    strength,
                    accent: palette.middle,
                };
                if let Some(previous) = hit[key] {
                    let previous: Hit = previous;
                    current.x = (previous.x + current.x) * 0.5;
                    current.color = mix(previous.color, current.color, 0.5);
                    current.accent = mix(previous.accent, current.accent, 0.5);
                    current.strength = current.strength.max(previous.strength);
                }
                hit[key] = Some(current);
            }
            if age >= 0. && self.print.is_none() {
                let key = pitch(note.start).round().clamp(0., 127.) as usize;
                attacks[key] = Some(Attack {
                    x: x(note.start),
                    color: palette.warm,
                    accent: palette.middle,
                    age: age as f32,
                    held: if note.bends.is_empty() {
                        (note.end - note.start) as f32
                    } else {
                        0.
                    },
                    seed: (note.start * 1000.).round() as u32 ^ (key as u32 * 3727),
                    energy: 0.44 + f32::from(note.velocity) / 225.,
                });
            }
            if note.end <= time {
                continue;
            }
            let y = |t: f64| strike * (1. - ((t - time) / LOOK_AHEAD) as f32);
            let start = note.start.max(time);
            let top = y(note.end.min(time + LOOK_AHEAD));
            let bottom = y(start).max(top + 3. * self.scale).min(strike);
            let half = (key_width * 0.5 / lane_count).max(1.);
            let center_v = (top + bottom) * 0.5;
            let half_length = (bottom - top) * 0.5;
            let print = self.print.is_some();
            let radius = half_length.min(half * if print { 0.18 } else { 0.84 });
            let halo = if print { 1. } else { 9. * self.scale };
            let shade = |du: f32, v: f32| {
                let side = du - half + radius;
                let cap = (v - center_v).abs() - half_length + radius;
                let corner = (side.max(0.).powi(2) + cap.max(0.).powi(2)).sqrt();
                let distance = corner + side.max(cap).min(0.) - radius;
                let fill = (0.6 - distance).clamp(0., 1.);
                let glow = (1. - distance.max(0.) / halo).max(0.).powi(3) * 0.48;
                let core = 1. - (du / half).abs().min(1.);
                let approach = v / strike;
                let fade = (approach / 0.09).clamp(0., 1.);
                let color = palette.color(approach);
                if print {
                    return (color, fill * fade);
                }
                (
                    mix(
                        color,
                        PEARL,
                        fill * (0.14 + core * (0.12 + approach * 0.34)),
                    ),
                    (fill + (1. - fill) * glow) * fade,
                )
            };
            if note.bends.is_empty() {
                let x = x(start);
                let body = Rect::from_min_max(pos2(x - half, top), pos2(x + half, bottom));
                let clip = Rect::from_min_max(Pos2::ZERO, pos2(keyboard.span, strike));
                stage.shade(body.expand(halo).intersect(clip), |u, v| {
                    shade((u - x).abs(), v)
                });
            } else {
                for row in (top - halo).max(0.).floor() as usize
                    ..(bottom + halo).min(strike).ceil() as usize
                {
                    let v = row as f32;
                    let t = time + LOOK_AHEAD * f64::from(1. - ((v + 0.5) / strike));
                    let center = x(t.clamp(start, note.end));
                    let band = Rect::from_min_max(
                        pos2(center - half - halo, v),
                        pos2(center + half + halo, (v + 1.).min(strike)),
                    );
                    stage.shade(band, |u, v| shade((u - center).abs(), v));
                }
            }
        }
        for sharp in [false, true] {
            for (pitch, x) in keyboard.keys().filter(|(pitch, _)| black(*pitch) == sharp) {
                let index = pitch as usize;
                if hit[index].is_some()
                    || (sharp && (hit[index - 1].is_some() || hit[index + 1].is_some()))
                {
                    keyboard.paint_key(&mut stage, pitch, x, hit[index], self.print.is_some());
                }
            }
        }
        if self.print.is_none() {
            for hit in hit.into_iter().flatten() {
                stage.glow(
                    pos2(hit.x, strike - 19. * self.scale),
                    vec2(56., 108.) * self.scale,
                    mix(hit.accent, hit.color, 0.62),
                    hit.strength * 0.11,
                );
                stage.glow(
                    pos2(hit.x, strike + keyboard.depth * 0.21),
                    vec2(keyboard.unit * 3.05, keyboard.depth * 0.71),
                    hit.color,
                    hit.strength * 0.60,
                );
                stage.glow(
                    pos2(hit.x, strike - 4. * self.scale),
                    vec2(101., 3.3) * self.scale,
                    mix(hit.color, PEARL, 0.25),
                    hit.strength * 0.30,
                );
                stage.glow(
                    pos2(hit.x, strike),
                    vec2(24., 46.) * self.scale,
                    mix(hit.color, PEARL, 0.32),
                    hit.strength * 0.35,
                );
                stage.glow(
                    pos2(hit.x, strike),
                    vec2(11., 13.) * self.scale,
                    PEARL,
                    hit.strength * 0.91,
                );
            }
            for attack in attacks.into_iter().flatten() {
                attack.paint_embers(&mut stage, strike, self.scale);
            }
        }

        let mut screen = Surface::screen(canvas, self.frame_size);
        if let Some(layout) = &self.print {
            layout.paint_signal(&mut screen, signal, self.scale);
        }
        let progress = (time / self.duration.max(f64::EPSILON)).clamp(0., 1.) as f32;
        let end = self.progress.left() + self.progress.width() * progress;
        let completed = Rect::from_min_max(self.progress.min, pos2(end, self.progress.bottom()));
        if self.print.is_some() {
            screen.fill(completed, monochrome::INK);
        } else {
            screen.shade(completed, |x, _| {
                (
                    mix(
                        VIOLET,
                        AMBER,
                        (x - self.progress.left()) / self.progress.width(),
                    ),
                    1.,
                )
            });
        }
    }
}

#[derive(Clone, Copy)]
struct Hit {
    x: f32,
    color: Color,
    accent: Color,
    strength: f32,
}

#[derive(Clone, Copy)]
struct Attack {
    x: f32,
    color: Color,
    accent: Color,
    age: f32,
    held: f32,
    seed: u32,
    energy: f32,
}

impl Attack {
    fn paint_embers(&self, stage: &mut Surface, strike: f32, scale: f32) {
        for spark in 0..54 {
            let seed = self.seed.wrapping_add(spark * 307);
            let delay = noise(seed + 157) * 0.22;
            let period = 0.63 + noise(seed + 118) * 0.18;
            // A brief burst on attack, with some embers continuing while a key is held.
            let cycle = if spark % 3 == 0 {
                ((self.age.min(self.held) - delay) / period).floor().max(0.)
            } else {
                0.
            };
            let age = self.age - delay - cycle * period;
            let lifetime = 0.32 + noise(seed + 237) * 0.57;
            let life = age / lifetime;
            if !(0. ..1.).contains(&life) {
                continue;
            }
            let swirl = (life * 6. + noise(seed + 181) * std::f32::consts::TAU).sin();
            let spread = (noise(seed) - 0.5) * (9. + life * 59.) + swirl * life * 12.;
            let rise = (19. + noise(seed + 92) * 101.) * (1. - (1. - life).powi(2));
            let size = (0.9 + noise(seed + 71).powi(3) * 2.2) * scale;
            let brightness = self.energy * (1. - life).powi(2) * (0.30 + noise(seed + 43) * 0.70);
            let temperature = mix(mix(self.color, PEARL, 0.39), self.accent, life * 0.67);
            let point = pos2(self.x + spread * scale, strike - rise * scale);
            stage.glow(
                point,
                vec2(size, size * (1.6 - life * 0.6)),
                temperature,
                brightness,
            );
        }
        // Draw two short, curved trains of smaller embers behind the first burst.
        for stream in 0..2 {
            let seed = self.seed.wrapping_add(1697 + stream * 97);
            let life = (self.age - noise(seed + 403) * 0.14) / 0.82;
            if !(0. ..1.).contains(&life) {
                continue;
            }
            let phase = noise(seed + 7) * std::f32::consts::TAU;
            let drift = (noise(seed + 23) - 0.5) * 52.;
            let rise = 71. + noise(seed + 301) * 40.;
            for step in 0..24 {
                let distance = step as f32 / 24.;
                let t = life - distance * 0.32;
                if t <= 0. {
                    break;
                }
                let curve = (phase + t * 11.).sin() * (7. + t * 14.);
                let point = pos2(
                    self.x + (curve * t + drift * t) * scale,
                    strike - rise * t.sqrt() * scale,
                );
                let radius = (1.15 + distance * 1.4) * scale;
                let strength = self.energy * (1. - life) * (1. - distance).powi(2) * 0.16;
                stage.glow(
                    point,
                    vec2(radius, radius * 1.25),
                    mix(self.color, self.accent, t),
                    strength,
                );
            }
        }
    }
}

struct Keyboard {
    lower: u8,
    positions: Vec<f32>,
    span: f32,
    strike: f32,
    depth: f32,
    unit: f32,
    scale: f32,
}

impl Keyboard {
    fn new(notes: &[&Note], span: f32, travel: f32, scale: f32) -> Self {
        // Start with a full grand piano and expand only for MIDI notes or bends beyond it.
        let (mut lower, mut upper) = (21_u8, 108_u8);
        for note in notes {
            for pitch in std::iter::once(f32::from(note.pitch)).chain(
                note.bends
                    .iter()
                    .map(|(_, bend)| f32::from(note.pitch) + bend),
            ) {
                lower = lower.min(pitch.floor().max(0.) as u8);
                upper = upper.max(pitch.ceil().min(127.) as u8);
            }
        }
        while black(lower) {
            lower -= 1;
        }
        while black(upper) {
            upper += 1;
        }
        let white = (lower..=upper).filter(|&pitch| !black(pitch)).count();
        let unit = span / white as f32;
        let mut whites = 0;
        let positions = (lower..=upper)
            .map(|pitch| {
                let center = whites as f32 + if black(pitch) { 0. } else { 0.5 };
                whites += usize::from(!black(pitch));
                center * unit
            })
            .collect();
        let depth = (unit * 8.9).clamp(85. * scale, 157. * scale).round();
        let strike = travel - depth;
        Self {
            lower,
            positions,
            span,
            strike,
            depth,
            unit,
            scale,
        }
    }

    fn keys(&self) -> impl Iterator<Item = (u8, f32)> + '_ {
        self.positions
            .iter()
            .enumerate()
            .map(|(i, &x)| (self.lower + i as u8, x))
    }

    fn position(&self, pitch: f32) -> f32 {
        let last = self.positions.len() - 1;
        let pitch = (pitch - f32::from(self.lower)).clamp(0., last as f32);
        let index = pitch.floor() as usize;
        let a = self.positions[index];
        let b = self.positions[(index + 1).min(last)];
        a + (b - a) * pitch.fract()
    }

    fn paint_key(&self, surface: &mut Surface, pitch: u8, x: f32, hit: Option<Hit>, print: bool) {
        let sharp = black(pitch);
        let half = self.unit * if sharp { 0.302 } else { 0.47 };
        let down = self.depth * if sharp { 0.635 } else { 0.958 };
        let length = if hit.is_some() && !sharp {
            down - self.scale
        } else {
            down
        };
        let body = Rect::from_min_size(pos2(x - half, self.strike), vec2(2. * half, down));
        if print {
            monochrome::paint_key(surface, body, sharp, hit, self.scale);
            return;
        }
        let radius = (2.8 * self.scale).min(half * 0.42);
        surface.shade(body, |u, v| {
            let across = (u - x).abs();
            let down = v - self.strike;
            let face = down / length;
            let width = if sharp {
                half - self.scale * face.clamp(0., 1.) * 0.56
            } else {
                half
            };
            let bevel = (1. - (width - across).max(0.) / (1.35 * self.scale)).max(0.);
            let base = if sharp {
                let sheen = (1. - (face - 0.22).abs() * 1.8).max(0.) * (1. - bevel * 0.74);
                let left_edge = bevel * if u < x { 0.19 } else { 0.04 };
                let crown = (1. - ((u - x + half * 0.54) / self.scale).abs()).max(0.);
                mix(
                    [5, 4, 8],
                    [57, 54, 66],
                    sheen * 0.64 + left_edge + crown * 0.22,
                )
            } else {
                let bed_shadow = (1. - (1. - face.clamp(0., 1.)).powi(8)) * 0.61;
                let edge_falloff = (2. * u / self.span - 1.).abs().powi(2) * 0.18;
                let sheen = (1. - ((face - 0.71) * 2.6).abs()).max(0.) * 0.17;
                let neighbor = if u < x {
                    pitch.saturating_sub(1)
                } else {
                    pitch + 1
                };
                let mut light = (bed_shadow + sheen) * (1. - bevel * 0.21) - edge_falloff * 0.38;
                if black(neighbor) {
                    let falloff = (1. - (0.5 - across / self.unit) / 0.40).max(0.);
                    let forward = (1. - (face - 0.60).max(0.) / 0.16).max(0.);
                    light -= falloff * forward * 0.31;
                }
                mix([87, 83, 101], [232, 228, 219], light.max(0.))
            };
            let lit = hit.map_or(base, |hit| {
                let target = mix(hit.color, PEARL, 0.36 + 0.24 * (1. - face).max(0.));
                let brightness = (0.55 + 0.38 * (1. - face).powi(2)) * (0.73 + 0.27 * hit.strength);
                mix(base, target, brightness)
            });
            let front = if face > 0.94 {
                let front_shade = ((face - 0.94) * 12.).min(0.78);
                mix(lit, STAGE, front_shade)
            } else {
                lit
            };
            let corner_x = (across - width + radius).max(0.);
            let corner_y = (down - length + radius).max(0.);
            let alpha = (radius + 0.5 - corner_x.hypot(corner_y)).clamp(0., 1.);
            if sharp {
                (front, alpha)
            } else {
                // Clear the unpressed tip already in the backdrop when the key dips.
                (mix([8, 7, 11], front, alpha), 1.)
            }
        });
    }
}

fn black(pitch: u8) -> bool {
    matches!(pitch % 12, 1 | 3 | 6 | 8 | 10)
}

struct NotePalette {
    cool: Color,
    middle: Color,
    warm: Color,
}

impl NotePalette {
    fn new(track: usize, multiple_voices: bool, colors: VideoColors) -> Self {
        if !multiple_voices && track == 0 && colors == VideoColors::Gradient {
            Self {
                cool: VIOLET,
                middle: ROSE,
                warm: AMBER,
            }
        } else {
            let color = match track {
                0 => [245, 120, 103],
                1 => [67, 198, 231],
                _ => COLORS[track % COLORS.len()],
            };
            if colors == VideoColors::Solid {
                return Self {
                    cool: color,
                    middle: color,
                    warm: color,
                };
            }
            Self {
                cool: mix(color, STAGE, 0.43),
                middle: color,
                warm: if track == 0 {
                    AMBER
                } else {
                    mix(color, PEARL, 0.20)
                },
            }
        }
    }

    fn color(&self, approach: f32) -> Color {
        if approach < 0.58 {
            mix(self.cool, self.middle, approach / 0.58)
        } else {
            mix(self.middle, self.warm, (approach - 0.58) / 0.42)
        }
    }
}

fn mix(from: Color, to: Color, amount: f32) -> Color {
    std::array::from_fn(|i| (f32::from(from[i]) * (1. - amount) + f32::from(to[i]) * amount) as u8)
}

fn noise(seed: u32) -> f32 {
    let hashed = seed.wrapping_add(1).wrapping_mul(0x9E37_79B9);
    ((hashed ^ (hashed >> 11)) & 0xffff) as f32 / 65535.
}

fn paint_title(screen: &mut Surface<'_>, title: &str, field: Rect, scale: f32) {
    paint_text(
        screen,
        title,
        field,
        FontId::proportional(29. * scale),
        PEARL,
        true,
    );
}

fn paint_text(
    screen: &mut Surface<'_>,
    title: &str,
    field: Rect,
    font: FontId,
    color: Color,
    centered: bool,
) {
    let mut fonts = Fonts::new(TextOptions::default(), FontDefinitions::default());
    let mut job = LayoutJob::simple_singleline(
        title.split_whitespace().collect::<Vec<_>>().join(" "),
        font,
        Color32::WHITE,
    );
    job.wrap.max_width = field.width();
    job.wrap.max_rows = 1;
    let galley = fonts.with_pixels_per_point(1.).layout_job(job);
    let atlas = fonts.image();
    let origin = pos2(
        if centered {
            (field.center().x - galley.rect.width() * 0.5).round()
        } else {
            field.left().round()
        },
        (field.center().y - galley.rect.height() * 0.5).round(),
    );
    for row in &galley.rows {
        for glyph in &row.glyphs {
            let tex = glyph.uv_rect;
            let offset = origin + row.pos.to_vec2() + glyph.pos.to_vec2() + tex.offset;
            let min = pos2(offset.x.round(), offset.y.round());
            screen.shade(Rect::from_min_size(min, tex.size), |x, y| {
                let a = atlas[(
                    tex.min[0] as usize + (x - min.x) as usize,
                    tex.min[1] as usize + (y - min.y) as usize,
                )]
                    .a();
                (color, f32::from(a) / 255.)
            });
        }
    }
}

struct Surface<'a> {
    pixels: &'a mut [u8],
    width: usize,
    frame: Rect,
    bounds: Rect,
    sideways: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(frame: &[u8], width: usize, x: f32, y: f32) -> &[u8] {
        let start = (y as usize * width + x as usize) * 3;
        &frame[start..start + 3]
    }

    #[test]
    fn bass_and_treble_notes_reach_their_keys_in_both_views() {
        let project = Project {
            notes: [48, 84]
                .map(|pitch| Note {
                    start: 1.,
                    end: 2.,
                    pitch,
                    velocity: 90,
                    track: 0,
                    bends: Vec::new(),
                })
                .to_vec(),
            ..Default::default()
        };
        for view in [VideoView::Falling, VideoView::Sideways] {
            let (width, height) = view.dimensions();
            let scene = Scene::new(
                &project,
                view,
                (width, height),
                3.,
                VideoColors::Gradient,
                VideoStyle::Stage,
            );
            let mut frame = vec![0; width * height * 3];
            scene.paint(&mut frame, 1.1, None);
            for pitch in [48, 84] {
                let key = scene.keyboard.position(pitch as f32);
                for offset in [-14., scene.keyboard.depth * 0.67] {
                    let travel = scene.keyboard.strike + offset;
                    let (x, y) = match view {
                        VideoView::Falling => {
                            (scene.field.left() + key, scene.field.top() + travel)
                        }
                        VideoView::Sideways => {
                            (scene.field.right() - travel, scene.field.top() + key)
                        }
                    };
                    let color = pixel(&frame, width, x, y);
                    assert!(
                        i16::from(color[0]) - i16::from(color[2]) > 25,
                        "{view:?} pitch {pitch} at ({x}, {y}): {color:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn unison_voices_keep_distinct_colors_in_both_styles() {
        let project = Project {
            tracks: vec![Default::default(), Default::default()],
            notes: [0, 1]
                .map(|track| Note {
                    start: 1.,
                    end: 2.,
                    pitch: 60,
                    velocity: 84,
                    track,
                    bends: Vec::new(),
                })
                .to_vec(),
            ..Default::default()
        };
        let (width, height) = (720, 1280);
        for colors in [VideoColors::Gradient, VideoColors::Solid] {
            let scene = Scene::new(
                &project,
                VideoView::Falling,
                (width, height),
                3.,
                colors,
                VideoStyle::Stage,
            );
            let mut frame = vec![0; width * height * 3];
            scene.paint(&mut frame, 0.98, None);
            let center = scene.field.left() + scene.keyboard.position(60.);
            let shift = scene.keyboard.unit * 0.84 * 0.25;
            let sample = scene.field.top() + scene.keyboard.strike - 80.;
            let lead = pixel(&frame, width, center - shift, sample);
            let harmony = pixel(&frame, width, center + shift, sample);
            assert!(
                i16::from(lead[0]) - i16::from(lead[2]) > 35,
                "{colors:?} {lead:?}"
            );
            assert!(
                i16::from(harmony[2]) - i16::from(harmony[0]) > 35,
                "{colors:?} {harmony:?}"
            );
        }
    }

    #[test]
    fn title_and_progress_stay_horizontal_in_both_views() {
        let project = Project {
            title: "Étude, no. 4".into(),
            ..Default::default()
        };
        for view in [VideoView::Falling, VideoView::Sideways] {
            let (width, height) = view.dimensions();
            let scene = Scene::new(
                &project,
                view,
                (width, height),
                4.,
                VideoColors::Gradient,
                VideoStyle::Stage,
            );
            let mut frame = vec![0; width * height * 3];
            scene.paint(&mut frame, 2., None);
            let caption = &frame[(scene.field.bottom() as usize * width * 3)
                ..(scene.progress.top() as usize * width * 3)];
            assert!(
                caption
                    .chunks_exact(3)
                    .filter(|pixel| pixel[0] > 220)
                    .count()
                    > 80
            );
            let progress = |fraction| scene.progress.left() + scene.progress.width() * fraction;
            let y = scene.progress.center().y;
            assert!(pixel(&frame, width, progress(0.25), y)[0] > 100);
            assert_eq!(pixel(&frame, width, progress(0.75), y), [43, 41, 49]);
            scene.paint(&mut frame, 4., None);
            assert!(pixel(&frame, width, progress(0.99), y)[0] > 200);
        }
    }
}

impl<'a> Surface<'a> {
    fn screen(pixels: &'a mut [u8], (width, height): (usize, usize)) -> Self {
        let frame = Rect::from_min_size(Pos2::ZERO, vec2(width as f32, height as f32));
        Self::stage(pixels, (width, height), frame, VideoView::Falling)
    }

    fn stage(
        pixels: &'a mut [u8],
        (width, _): (usize, usize),
        frame: Rect,
        view: VideoView,
    ) -> Self {
        let sideways = view == VideoView::Sideways;
        let mut size = frame.size();
        if sideways {
            size = vec2(size.y, size.x);
        }
        Self {
            pixels,
            width,
            frame,
            bounds: Rect::from_min_size(Pos2::ZERO, size),
            sideways,
        }
    }

    fn fill(&mut self, region: Rect, color: Color) {
        self.shade(region, |_, _| (color, 1.));
    }

    fn shade(&mut self, region: Rect, shader: impl Fn(f32, f32) -> (Color, f32)) {
        self.visit(region, |u, v, pixel| {
            let (color, alpha) = shader(u, v);
            if alpha >= 1. {
                pixel.copy_from_slice(&color);
            } else if alpha > 0. {
                pixel.copy_from_slice(&mix([pixel[0], pixel[1], pixel[2]], color, alpha));
            }
        });
    }

    fn visit(&mut self, region: Rect, shader: impl Fn(f32, f32, &mut [u8])) {
        let region = region.intersect(self.bounds);
        // Rotate the stage clockwise. Its rightmost key becomes the bottom key.
        let rect = if self.sideways {
            Rect::from_min_max(
                pos2(
                    self.frame.right() - region.bottom(),
                    self.frame.top() + region.left(),
                ),
                pos2(
                    self.frame.right() - region.top(),
                    self.frame.top() + region.right(),
                ),
            )
        } else {
            region.translate(self.frame.min.to_vec2())
        };
        let left = (rect.left() - 0.5).ceil() as usize;
        let right = (rect.right() - 0.5).ceil() as usize;
        if left >= right {
            return;
        }
        for y in (rect.top() - 0.5).ceil() as usize..(rect.bottom() - 0.5).ceil() as usize {
            let row = y * self.width * 3;
            for (i, pixel) in self.pixels[row + left * 3..row + right * 3]
                .chunks_exact_mut(3)
                .enumerate()
            {
                let x = (left + i) as f32 + 0.5;
                let y = y as f32 + 0.5 - self.frame.top();
                let (u, v) = if self.sideways {
                    (y, self.frame.right() - x)
                } else {
                    (x - self.frame.left(), y)
                };
                shader(u, v, pixel);
            }
        }
    }

    fn glow(&mut self, center: Pos2, radius: eframe::egui::Vec2, color: Color, strength: f32) {
        let light = color.map(|channel| (f32::from(channel) / 255.).powi(2) * strength);
        self.visit(
            Rect::from_center_size(center, radius * 2.),
            |x, y, pixel| {
                let dx = (x - center.x) / radius.x;
                let dy = (y - center.y) / radius.y;
                let falloff = 1. - dx * dx - dy * dy;
                if falloff <= 0. {
                    return;
                }
                let energy = falloff.powi(3) * 255_f32.powi(2);
                // Add light in an approximate linear space so a flare can illuminate a key
                // or a neighboring glow without painting an opaque colored patch over it.
                for (channel, light) in pixel.iter_mut().zip(light) {
                    *channel = (f32::from(*channel).powi(2) + light * energy).sqrt() as u8;
                }
            },
        );
    }
}
