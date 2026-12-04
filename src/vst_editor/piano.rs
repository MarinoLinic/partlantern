use crate::ui;
use eframe::egui::{self, Align2, Color32, FontId, Key, Pos2, Rect, Stroke, StrokeKind};

const KEYBOARD: [(Key, &str); 17] = [
    (Key::A, "A"),
    (Key::W, "W"),
    (Key::S, "S"),
    (Key::E, "E"),
    (Key::D, "D"),
    (Key::F, "F"),
    (Key::T, "T"),
    (Key::G, "G"),
    (Key::Y, "Y"),
    (Key::H, "H"),
    (Key::U, "U"),
    (Key::J, "J"),
    (Key::K, "K"),
    (Key::O, "O"),
    (Key::L, "L"),
    (Key::P, "P"),
    (Key::Semicolon, ";"),
];
const WHITE: [usize; 15] = [0, 2, 4, 5, 7, 9, 11, 12, 14, 16, 17, 19, 21, 23, 24];
const BLACK: [(usize, usize); 10] = [
    (1, 1),
    (3, 2),
    (6, 4),
    (8, 5),
    (10, 6),
    (13, 8),
    (15, 9),
    (18, 11),
    (20, 12),
    (22, 13),
];

pub(super) struct Piano {
    octave: u8,
}

impl Default for Piano {
    fn default() -> Self {
        Self { octave: 5 }
    }
}

impl Piano {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        typing: bool,
        connecting: bool,
        native_keys: Option<u32>,
    ) -> (u128, bool) {
        ui.horizontal(|ui| {
            ui.strong("Piano").on_hover_text(
                "Click the keys or play the labeled keys on your computer keyboard.",
            );
            if connecting {
                ui.spinner();
                ui.small("Starting piano audio…");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(self.octave < 8, egui::Button::new("+"))
                    .on_hover_text("Octave up")
                    .clicked()
                {
                    self.octave += 1;
                }
                ui.label(format!("C{}", i16::from(self.octave) - 1));
                if ui
                    .add_enabled(self.octave > 0, egui::Button::new("−"))
                    .on_hover_text("Octave down")
                    .clicked()
                {
                    self.octave -= 1;
                }
            });
        });
        ui.add_space(3.);
        let (bounds, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 54.),
            egui::Sense::click_and_drag(),
        );
        let keyboard = Keys { bounds };
        let root = usize::from(self.octave) * 12;
        let mut notes = 0;
        if typing {
            if let Some(keys) = native_keys {
                notes = u128::from(keys) << root;
            } else {
                ui.input(|input| {
                    if input.focused && !input.modifiers.command && !input.modifiers.alt {
                        for (offset, (key, _)) in KEYBOARD.iter().enumerate() {
                            if input.key_down(*key) {
                                notes |= 1_u128 << (root + offset);
                            }
                        }
                    }
                });
            }
        }
        let clicked = response.is_pointer_button_down_on();
        if clicked
            && let Some(position) = response.interact_pointer_pos()
            && let Some(offset) = keyboard.pitch_at(position)
        {
            notes |= 1_u128 << (root + offset);
        }

        for (offset, rect, black) in keyboard.rects() {
            let playing = notes & (1_u128 << (root + offset)) != 0;
            let fill = match (playing, black) {
                (true, true) => Color32::from_rgb(63, 149, 130),
                (true, false) => ui::GREEN,
                (false, true) => Color32::from_rgb(38, 48, 56),
                (false, false) => Color32::from_rgb(228, 234, 234),
            };
            ui.painter().rect(
                rect,
                3.,
                fill,
                Stroke::new(1., ui::BASE),
                StrokeKind::Inside,
            );
            if let Some((_, label)) = KEYBOARD.get(offset) {
                let text = if black { ui::TEXT } else { ui::BASE };
                let point = Pos2::new(
                    rect.center().x,
                    rect.max.y - if offset % 12 == 0 { 14. } else { 5. },
                );
                ui.painter().text(
                    point,
                    Align2::CENTER_BOTTOM,
                    label,
                    FontId::proportional(11.),
                    text,
                );
            }
            if offset % 12 == 0 {
                ui.painter().text(
                    Pos2::new(rect.center().x, rect.max.y - 3.),
                    Align2::CENTER_BOTTOM,
                    format!("C{}", i16::from(self.octave) - 1 + (offset / 12) as i16),
                    FontId::proportional(10.),
                    Color32::from_rgb(66, 84, 88),
                );
            }
        }
        (notes, clicked)
    }
}

struct Keys {
    bounds: Rect,
}

impl Keys {
    fn rects(&self) -> impl DoubleEndedIterator<Item = (usize, Rect, bool)> + '_ {
        let width = self.bounds.width() / WHITE.len() as f32;
        WHITE
            .into_iter()
            .enumerate()
            .map(move |(position, offset)| {
                let start = self.bounds.left() + position as f32 * width;
                (
                    offset,
                    Rect::from_min_size(
                        Pos2::new(start, self.bounds.top()),
                        egui::vec2(width, self.bounds.height()),
                    ),
                    false,
                )
            })
            .chain(BLACK.into_iter().map(move |(offset, position)| {
                let start = self.bounds.left() + (position as f32 - 0.3) * width;
                (
                    offset,
                    Rect::from_min_size(
                        Pos2::new(start, self.bounds.top()),
                        egui::vec2(width * 0.6, self.bounds.height() * 0.6),
                    ),
                    true,
                )
            }))
    }

    fn pitch_at(&self, position: Pos2) -> Option<usize> {
        self.rects()
            .rev()
            .find(|(_, rect, _)| rect.contains(position))
            .map(|(offset, _, _)| offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_keys_take_precedence_and_white_keys_play_below_them() {
        let keys = Keys {
            bounds: Rect::from_min_size(Pos2::ZERO, egui::vec2(450., 80.)),
        };
        assert_eq!(keys.pitch_at(egui::pos2(28., 21.)), Some(1));
        assert_eq!(keys.pitch_at(egui::pos2(28., 71.)), Some(0));
        assert_eq!(keys.pitch_at(egui::pos2(445., 71.)), Some(24));
        assert_eq!(keys.pitch_at(egui::pos2(500., 71.)), None);
    }
}
