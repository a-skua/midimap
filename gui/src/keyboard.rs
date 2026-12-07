//! Piano keyboard widget.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, EventFilter, FontId, Key, Modifiers, Pos2, Rect, Sense,
    Stroke, StrokeKind, Vec2, WidgetInfo, WidgetType,
};

use midimap::config::note_name;

/// A0 to C8, like an 88-key piano.
pub const RANGE: RangeInclusive<u8> = 21..=108;

const WHITE_W: f32 = 24.0;
const HEIGHT: f32 = 150.0;
const BLACK_W_RATIO: f32 = 0.62;
const BLACK_H_RATIO: f32 = 0.62;

const MAPPED_WHITE: Color32 = Color32::from_rgb(0x9c, 0xc8, 0xf5);
const MAPPED_BLACK: Color32 = Color32::from_rgb(0x1f, 0x5f, 0xa8);
const HELD_WHITE: Color32 = Color32::from_rgb(0x8f, 0xd9, 0x9b);
const HELD_BLACK: Color32 = Color32::from_rgb(0x2e, 0x8b, 0x45);
const SELECTED: Color32 = Color32::from_rgb(0xf2, 0xa1, 0x3b);

#[derive(Default)]
pub struct KeyboardResponse {
    /// Key the primary button went down on this frame, or the key selected
    /// with the arrow keys / played with Space while the keyboard has focus.
    pub pressed: Option<u8>,
    /// Key double-clicked, or Enter pressed while the keyboard has focus.
    pub edit: Option<u8>,
    pub hovered: Option<u8>,
}

pub fn is_black(note: u8) -> bool {
    matches!(note % 12, 1 | 3 | 6 | 8 | 10)
}

struct Layout {
    origin: Pos2,
    first: u8,
}

impl Layout {
    /// Index of the white key at or just below `note`, counted from the range start.
    fn white_index(&self, note: u8) -> usize {
        (self.first..note).filter(|&n| !is_black(n)).count()
    }

    fn key_rect(&self, note: u8) -> Rect {
        let i = self.white_index(note) as f32;
        if is_black(note) {
            let w = WHITE_W * BLACK_W_RATIO;
            let center_x = self.origin.x + i * WHITE_W;
            Rect::from_min_size(
                Pos2::new(center_x - w / 2.0, self.origin.y),
                Vec2::new(w, HEIGHT * BLACK_H_RATIO),
            )
        } else {
            Rect::from_min_size(
                Pos2::new(self.origin.x + i * WHITE_W, self.origin.y),
                Vec2::new(WHITE_W, HEIGHT),
            )
        }
    }

    fn hit(&self, range: &RangeInclusive<u8>, pos: Pos2) -> Option<u8> {
        // Black keys sit on top, so test them first.
        range
            .clone()
            .filter(|&n| is_black(n))
            .chain(range.clone().filter(|&n| !is_black(n)))
            .find(|&n| self.key_rect(n).contains(pos))
    }
}

/// Draw the keyboard. Keys present in `mapped` are tinted, keys in `held`
/// (pressed on a MIDI device) are lit, and `selected` is outlined.
///
/// The keyboard is focusable (Tab). While focused, Left/Right move the
/// selection by a semitone, Up/Down by an octave, Space plays the selected
/// key and Enter asks to edit it.
pub fn keyboard<T>(
    ui: &mut egui::Ui,
    mapped: &BTreeMap<u8, T>,
    held: &BTreeSet<u8>,
    selected: Option<u8>,
) -> KeyboardResponse {
    let whites = RANGE.clone().filter(|&n| !is_black(n)).count() as f32;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(whites * WHITE_W, HEIGHT), Sense::click());
    let layout = Layout {
        origin: rect.min,
        first: *RANGE.start(),
    };

    let hovered = resp.hover_pos().and_then(|p| layout.hit(&RANGE, p));
    let mut out = KeyboardResponse {
        hovered,
        ..Default::default()
    };
    if resp.hovered() && ui.input(|i| i.pointer.primary_pressed()) {
        out.pressed = hovered;
    }
    if resp.double_clicked() {
        out.edit = resp
            .interact_pointer_pos()
            .and_then(|p| layout.hit(&RANGE, p));
    }

    if resp.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                resp.id,
                EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            )
        });
        let (step, play, edit) = ui.input_mut(|i| {
            let mut step = 0i32;
            for (key, delta) in [
                (Key::ArrowLeft, -1),
                (Key::ArrowRight, 1),
                (Key::ArrowDown, -12),
                (Key::ArrowUp, 12),
            ] {
                if i.consume_key(Modifiers::NONE, key) {
                    step += delta;
                }
            }
            (
                step,
                i.consume_key(Modifiers::NONE, Key::Space),
                i.consume_key(Modifiers::NONE, Key::Enter),
            )
        });
        let current = selected.unwrap_or(60);
        let target = if step != 0 && selected.is_some() {
            Some(
                (i32::from(current) + step)
                    .clamp(i32::from(*RANGE.start()), i32::from(*RANGE.end()))
                    as u8,
            )
        } else if step != 0 || play {
            Some(current)
        } else {
            None
        };
        if let Some(n) = target {
            out.pressed = Some(n);
            ui.scroll_to_rect(layout.key_rect(n), None);
        }
        if edit {
            out.edit = Some(current);
        }
    }

    resp.widget_info(|| {
        let label = match selected {
            Some(n) => format!(
                "Piano keyboard, {} (MIDI {}) selected{}. \
                 Arrow keys select a key, Space plays it, Enter edits its mappings.",
                note_name(n),
                n,
                if mapped.contains_key(&n) {
                    ", mapped"
                } else {
                    ""
                }
            ),
            None => "Piano keyboard. Arrow keys select a key, Space plays it, \
                     Enter edits its mappings."
                .to_string(),
        };
        WidgetInfo::labeled(WidgetType::Other, true, label)
    });

    let painter = ui.painter_at(rect);
    let outline = Stroke::new(1.0, Color32::from_gray(60));

    for black in [false, true] {
        for note in RANGE.filter(|&n| is_black(n) == black) {
            let r = layout.key_rect(note);
            let mut fill = match (black, mapped.contains_key(&note)) {
                (false, false) => Color32::WHITE,
                (false, true) => MAPPED_WHITE,
                (true, false) => Color32::from_gray(25),
                (true, true) => MAPPED_BLACK,
            };
            if held.contains(&note) {
                fill = if black { HELD_BLACK } else { HELD_WHITE };
            }
            if hovered == Some(note) {
                fill = fill.gamma_multiply(0.85);
            }
            let radius = CornerRadius {
                nw: 0,
                ne: 0,
                sw: 3,
                se: 3,
            };
            painter.rect_filled(r, radius, fill);
            painter.rect_stroke(r, radius, outline, StrokeKind::Inside);
            if selected == Some(note) {
                painter.rect_stroke(
                    r.shrink(1.0),
                    radius,
                    Stroke::new(2.5, SELECTED),
                    StrokeKind::Inside,
                );
            }
            if note % 12 == 0 {
                let octave = i32::from(note / 12) - 1;
                painter.text(
                    r.center_bottom() - Vec2::new(0.0, 6.0),
                    Align2::CENTER_BOTTOM,
                    format!("C{}", octave),
                    FontId::proportional(10.0),
                    Color32::from_gray(90),
                );
            }
        }
    }

    if resp.has_focus() {
        painter.rect_stroke(rect, 0, ui.visuals().selection.stroke, StrokeKind::Inside);
    }

    out
}
