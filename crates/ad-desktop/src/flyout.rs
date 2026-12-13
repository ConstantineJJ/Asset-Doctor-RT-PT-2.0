//! Owner 13.12: extra sections of a side panel open beside the panel, not
//! inside it — from the right panel to the left, from the left panel to the
//! right. A click on the header opens the section; another click (or
//! «×») folds it back.
use crate::hint::Hint;

/// Which way the section opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Into the viewport on the left (sections of the right panel).
    Left,
    /// Into the viewport on the right (sections of the left panel; none
    /// yet besides the tests).
    #[cfg_attr(not(test), allow(dead_code))]
    Right,
}

/// Widest section, in points.
const WIDTH: f32 = 520.;

/// What [`show`] drew: the header, and the open section's rect (read by
/// the tests; callers need neither yet).
#[cfg_attr(not(test), allow(dead_code))]
pub struct Shown {
    pub header: egui::Response,
    pub section: Option<egui::Rect>,
}

/// A header line in the panel; when open, the section beside the panel at
/// the header's height.
pub fn show(
    ui: &mut egui::Ui,
    id_salt: &str,
    title: &str,
    side: Side,
    content: impl FnOnce(&mut egui::Ui),
) -> Shown {
    let id = ui.make_persistent_id(("flyout", id_salt));
    let mut section = None;
    let mut open = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let arrow = match (side, open) {
        (Side::Left, false) => "◂",
        (Side::Left, true) => "▸",
        (Side::Right, false) => "▸",
        (Side::Right, true) => "◂",
    };
    let header = ui
        .add(egui::Button::selectable(open, format!("{arrow} {title}")).frame_when_inactive(false))
        .hint(if open {
            "Свернуть обратно в панель"
        } else {
            "Развернуть рядом с панелью"
        });
    if header.clicked() {
        open = !open;
    }
    if open {
        let panel = ui.max_rect();
        let (pivot, x) = match side {
            Side::Left => (egui::Align2::RIGHT_TOP, panel.left() - 12.),
            Side::Right => (egui::Align2::LEFT_TOP, panel.right() + 12.),
        };
        let screen = ui.ctx().content_rect();
        let top = header
            .rect
            .top()
            .clamp(screen.top() + 4., screen.bottom() - 120.);
        let room = (screen.bottom() - top - 12.).max(100.);
        let area = egui::Area::new(id.with("area"))
            .order(egui::Order::Foreground)
            .pivot(pivot)
            .fixed_pos(egui::pos2(x, top))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(WIDTH);
                    ui.horizontal(|ui| {
                        ui.strong(title);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").hint("Свернуть").clicked() {
                                open = false;
                            }
                        });
                    });
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .max_height(room - 60.)
                        .auto_shrink([true, true])
                        .show(ui, content);
                });
            });
        section = Some(area.response.rect);
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, open));
    Shown { header, section }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(context: &egui::Context, side: Side, events: Vec<egui::Event>) -> (egui::Rect, Shown) {
        let mut out = None;
        // Half a second per frame, so two clicks are not a double click.
        let time = context.input(|i| i.time) + 0.5;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600., 900.),
            )),
            time: Some(time),
            events,
            ..Default::default()
        };
        let output = context.run_ui(input, |root| {
            let panel = match side {
                Side::Left => egui::Panel::right("panel"),
                Side::Right => egui::Panel::left("panel"),
            };
            panel.default_size(380.).show(root, |ui| {
                ui.label("Панель");
                let shown = show(ui, "test", "Раздел", side, |ui| {
                    ui.label("Содержимое раздела");
                });
                out = Some((ui.max_rect(), shown));
            });
        });
        output.drop_without_applying_deltas();
        out.unwrap()
    }
    fn click(at: egui::Pos2) -> Vec<Vec<egui::Event>> {
        [true, false]
            .map(|pressed| {
                vec![
                    egui::Event::PointerMoved(at),
                    egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ]
            })
            .to_vec()
    }

    /// Owner 13.12: a click opens the section beside the panel (left of the
    /// right panel, right of the left one) at the header's height; another
    /// click folds it back.
    #[test]
    fn a_section_opens_beside_its_panel_and_folds_back() {
        for side in [Side::Left, Side::Right] {
            let context = egui::Context::default();
            // The panel settles at its size in the first frames.
            for _ in 0..3 {
                frame(&context, side, Vec::new());
            }
            let (_, shown) = frame(&context, side, Vec::new());
            assert!(shown.section.is_none());
            let header = shown.header.rect;
            for events in click(header.center()) {
                frame(&context, side, events);
            }
            let (panel, shown) = frame(&context, side, Vec::new());
            let section = shown.section.expect("open after a click");
            match side {
                Side::Left => assert!(section.right() <= panel.left(), "{section:?} {panel:?}"),
                Side::Right => assert!(section.left() >= panel.right(), "{section:?} {panel:?}"),
            }
            assert!((section.top() - header.top()).abs() < 1.);
            for events in click(header.center()) {
                frame(&context, side, events);
            }
            let (_, shown) = frame(&context, side, Vec::new());
            assert!(shown.section.is_none(), "folded back");
        }
    }
}
