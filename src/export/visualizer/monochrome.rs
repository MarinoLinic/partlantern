use super::{
    Color, FontId, Hit, NotePalette, Rect, Surface, VideoColors, VideoView, mix, paint_text, pos2,
    vec2,
};
use std::f32::consts::TAU;

pub const PAPER: Color = [245, 244, 239];
pub const INK: Color = [25, 25, 24];
pub const RULE: Color = [190, 187, 179];
pub const ROLL: Color = [236, 234, 227];
const WHITE: Color = [252, 251, 246];

pub struct Layout {
    illustration: Rect,
    wave: Rect,
    spectrum: Rect,
    roll: Rect,
}

impl Layout {
    pub fn new(roll: &mut Rect, view: VideoView, scale: f32) -> Self {
        let margin = (22. * scale).round();
        let gap = (15. * scale).round();
        roll.min.x = margin;
        roll.min.y = margin;
        roll.max.x = (roll.right() - 13. * scale).round();
        let left = roll.left();
        let top = roll.top();
        let right = roll.right();
        let bottom = roll.bottom();
        let (illustration, wave, spectrum) = match view {
            VideoView::Falling => {
                let height = (roll.height() * 0.255).round();
                let split = (left + roll.width() * 0.39).round();
                let middle = (top + height * 0.53).round();
                roll.min.y = top + height + gap;
                (
                    Rect::from_min_max(pos2(left, top), pos2(split, top + height)),
                    Rect::from_min_max(pos2(split + gap, top), pos2(right, middle)),
                    Rect::from_min_max(pos2(split + gap, middle + gap), pos2(right, top + height)),
                )
            }
            VideoView::Sideways => {
                let split = (left + roll.width() * 0.245).round();
                let seam = (top + roll.height() * 0.22).round();
                let middle = (split + (right - split) * 0.59).round();
                roll.min.x = split + gap;
                roll.min.y = seam + gap;
                (
                    Rect::from_min_max(pos2(left, top), pos2(split, bottom)),
                    Rect::from_min_max(pos2(split + gap, top), pos2(middle, seam)),
                    Rect::from_min_max(pos2(middle + gap, top), pos2(right, seam)),
                )
            }
        };
        Self {
            illustration,
            wave,
            spectrum,
            roll: *roll,
        }
    }

    pub fn paint_backdrop(&self, screen: &mut Surface, title: &str, caption: Rect, scale: f32) {
        illustration(screen, self.illustration, scale);
        // The outside rule stays on the paper, outside the renderer's note field.
        screen.fill(self.roll.expand(scale.max(1.)), RULE);
        let label_space = 16. * scale;
        for (panel, label) in [(self.wave, "WAVEFORM"), (self.spectrum, "SPECTRUM")] {
            let panel_fill = panel_inside(panel, scale);
            screen.fill(panel, INK);
            screen.fill(panel_fill, WHITE);
            let label_box = Rect::from_min_max(
                panel_fill.min + vec2(9., 3.) * scale,
                pos2(
                    panel_fill.right() - 9. * scale,
                    panel_fill.top() + (label_space + 4. * scale),
                ),
            );
            paint_text(
                screen,
                label,
                label_box,
                FontId::monospace(10. * scale),
                INK,
                false,
            );
        }
        paint_text(
            screen,
            title,
            caption,
            FontId::monospace(25. * scale),
            INK,
            false,
        );
    }

    pub fn paint_signal(&self, screen: &mut Surface, signal: Option<(&[f32], u32)>, scale: f32) {
        let plot = |panel: Rect| {
            Rect::from_min_max(
                panel.min + vec2(9., 24.) * scale,
                panel.max - vec2(9., 8.) * scale,
            )
        };
        let wave = plot(self.wave);
        let spectrum = plot(self.spectrum);
        let center = wave.center().y;
        screen.fill(
            Rect::from_min_size(pos2(wave.left(), center), vec2(wave.width(), scale.max(1.))),
            RULE,
        );
        screen.fill(
            Rect::from_min_size(
                pos2(spectrum.left(), spectrum.bottom() - scale.max(1.)),
                vec2(spectrum.width(), scale.max(1.)),
            ),
            RULE,
        );
        let Some((samples, rate)) = signal.filter(|(samples, _)| !samples.is_empty()) else {
            return;
        };

        // Peak buckets retain short transients without aliasing the waveform to a single sample per pixel.
        let buckets = (wave.width() / (scale * 1.75)).ceil() as usize;
        let stride = samples.len().div_ceil(buckets.max(1)).max(1);
        let width = wave.width() / samples.len().div_ceil(stride) as f32;
        for (i, block) in samples.chunks(stride).enumerate() {
            let (lo, hi) = block
                .iter()
                .fold((0_f32, 0_f32), |(lo, hi), &s| (lo.min(s), hi.max(s)));
            let x = wave.left() + i as f32 * width;
            let y = center - hi.clamp(0., 1.) * wave.height() * 0.47;
            let h = ((hi - lo).min(2.) * wave.height() * 0.47).max(scale * 0.6);
            screen.fill(Rect::from_min_size(pos2(x, y), vec2(width + 0.45, h)), INK);
        }

        let bands = band_peaks(samples, rate);
        let spacing = spectrum.width() / bands.len() as f32;
        for (i, level) in bands.into_iter().enumerate() {
            let x = spectrum.left() + spacing * (i as f32 + 0.5);
            let base = spectrum.bottom();
            let height = spectrum.height() * level;
            let line = scale.max(1.);
            // Stems and short caps echo the discrete analyzer in the reference.
            screen.fill(
                Rect::from_min_size(pos2(x - line * 0.5, base - height), vec2(line, height)),
                INK,
            );
            screen.fill(
                Rect::from_min_size(
                    pos2(x - spacing * 0.33, base - height - line),
                    vec2(spacing * 0.66, line),
                ),
                INK,
            );
        }
    }
}

fn panel_inside(panel: Rect, scale: f32) -> Rect {
    panel.shrink(scale.max(1.))
}

pub(super) fn note_palette(track: usize, colors: VideoColors) -> NotePalette {
    let ink_colors = [[34; 3], [91; 3], [59; 3], [112; 3], [73; 3]];
    let ink = ink_colors[track % ink_colors.len()];
    let cool = if colors == VideoColors::Gradient {
        mix(ink, ROLL, 0.48)
    } else {
        ink
    };
    NotePalette {
        cool,
        middle: ink,
        warm: ink,
    }
}

pub(super) fn paint_key(
    surface: &mut Surface,
    body: Rect,
    sharp: bool,
    hit: Option<Hit>,
    scale: f32,
) {
    let face = body.shrink2(vec2(scale * 0.32, scale * 0.15));
    let resting = if sharp { [44; 3] } else { WHITE };
    let down = hit.map_or(resting, |hit| {
        if sharp {
            mix(hit.color, WHITE, 0.40)
        } else {
            hit.color
        }
    });
    surface.fill(body, INK);
    surface.fill(face, down);
    let edge = face.bottom() - (scale * if sharp { 3. } else { 5. });
    let shading = if hit.is_some() {
        mix(down, WHITE, 0.24)
    } else {
        mix(down, RULE, 0.42)
    };
    surface.fill(
        Rect::from_min_max(pos2(face.left(), edge), face.max),
        shading,
    );
    if hit.is_some() {
        surface.fill(
            Rect::from_min_size(
                pos2(face.left(), face.top() + scale * 2.),
                vec2(face.width(), scale * 2.),
            ),
            WHITE,
        );
    }
}

fn illustration(screen: &mut Surface, area: Rect, scale: f32) {
    let unit = (area.width() * 0.91).min(area.height() * 0.94);
    let center = area.center() + vec2(0., area.height() * 0.018);
    let dot = (2.5 * scale).max(1.8);
    screen.shade(area, |x, y| {
        let nx = (x - center.x) / unit;
        let ny = (y - center.y) / unit;
        // A rotated, plan-view grand piano with the strings and keyboard visible.
        let u = nx * 0.94 + ny * 0.342;
        let v = -nx * 0.342 + ny * 0.94 + 0.5;
        let right = 0.33 - 0.43 * (1. - v).max(0.).powi(2);
        let left = -0.30 + 0.09 * (1. - v).max(0.).powi(4);
        let tail = 0.06 + 1.3 * (u + 0.095).powi(2);
        let screen_tone = ((x / dot).fract() - 0.5).hypot((y / dot).fract() - 0.5);
        let paper_dot = screen_tone < (0.22 + (nx * 0.09 + ny * 0.08).clamp(-0.12, 0.22));
        let mut value = if paper_dot {
            [159, 157, 149]
        } else {
            [229, 227, 220]
        };
        if u > left + 0.052 && u < right + 0.047 && v > tail + 0.065 && v < 1.048 {
            value = if screen_tone < 0.38 {
                [113, 112, 104]
            } else {
                value
            };
        }
        if u > left && u < right && v > tail && v < 1.02 {
            value = INK;
            if v < 0.752 && u > left + 0.025 && u < right - 0.024 && v > tail + 0.035 {
                // Strings fan out toward the bridge. Cross members interrupt the fine lines.
                let spread = 0.29 + v * 0.77;
                let strings = (u / spread + (1. - v) * 0.1) * 53.;
                let bridge =
                    (v - 0.37 - (u + 0.11) * 0.63).abs() < 0.015 || (v - 0.695).abs() < 0.015;
                value = if bridge {
                    INK
                } else if strings.rem_euclid(1.) < 0.21 {
                    [198, 195, 181]
                } else if screen_tone < 0.29 {
                    [72, 71, 64]
                } else {
                    [116, 113, 103]
                };
            }
            if (0.775..0.996).contains(&v) && (-0.269..0.302).contains(&u) {
                let key = (u + 0.269) / 0.571 * 24.;
                let semitone = ((key + 0.5).floor() as u32) % 7;
                let accidental =
                    !matches!(semitone, 0 | 3) && (key - key.round()).abs() < 0.2 && v < 0.914;
                value = if accidental || key.fract() < 0.07 {
                    INK
                } else {
                    WHITE
                };
            }
        }
        (value, 1.)
    });
}

fn band_peaks(samples: &[f32], sample_rate: u32) -> [f32; 24] {
    // Windowed radix-2 FFT. Zero padding keeps the time window stable at the end of the mix.
    const SIZE: usize = super::Scene::SIGNAL_SAMPLES;
    let mut bins = [(0., 0.); SIZE];
    for (i, &sample) in samples.iter().take(SIZE).enumerate() {
        let j = i.reverse_bits() >> (usize::BITS - SIZE.trailing_zeros());
        bins[j].0 = sample * (0.5 - 0.5 * (TAU * i as f32 / SIZE as f32).cos());
    }
    for order in 1..=SIZE.trailing_zeros() {
        let width = 1 << order;
        let half = width / 2;
        let (sin, cos) = (-TAU / width as f32).sin_cos();
        for block in bins.chunks_exact_mut(width) {
            let (mut re, mut im) = (1., 0.);
            for i in 0..half {
                let (a, b) = block[i + half];
                let (a, b) = (a * re - b * im, a * im + b * re);
                let (x, y) = block[i];
                block[i] = (x + a, y + b);
                block[i + half] = (x - a, y - b);
                (re, im) = (re * cos - im * sin, re * sin + im * cos);
            }
        }
    }
    let bin_for = |i| {
        (36. * (14000_f32 / 36.).powf(i as f32 / 24.) * SIZE as f32 / sample_rate.max(1) as f32)
            .round()
            .clamp(1., (SIZE / 2 - 1) as f32) as usize
    };
    std::array::from_fn(|i| {
        let lo = bin_for(i);
        let hi = bin_for(i + 1).max(lo + 1);
        let peak = bins[lo..hi]
            .iter()
            .map(|(re, im)| re.hypot(*im))
            .fold(0., f32::max);
        let db = 20. * (peak * 4. / SIZE as f32).max(1e-6).log10();
        ((db + 56.) / 56.).clamp(0., 1.)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyzer_maps_a_tone_to_the_expected_band_and_leaves_silence_flat() {
        let tone: Vec<_> = (0..4096)
            .map(|i| (TAU * 440. * i as f32 / 48000.).sin() * 0.5)
            .collect();
        let bands = band_peaks(&tone, 48000);
        let strongest = (0..bands.len())
            .max_by(|&a, &b| bands[a].total_cmp(&bands[b]))
            .unwrap();
        assert_eq!(strongest, 10);
        assert!(bands[strongest] > 0.8);
        assert_eq!(band_peaks(&[0.; 4096], 48000), [0.; 24]);
    }
}
