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

/// Owner 14.12: the mini icon before a section's title, points.
pub const MINI_ICON: f32 = 18.;

/// Widest section, in points.
pub const WIDTH: f32 = 520.;

/// Owner 14.12: sections slide out from under the panel's edge and back,
/// seconds (instant in the tests, which step the clock by 1/60 s).
const SLIDE: f32 = if cfg!(test) { 0. } else { 0.2 };

/// What [`show`] drew: the header, and the open section's rect (read by
/// the tests; callers need neither yet).
#[cfg_attr(not(test), allow(dead_code))]
pub struct Shown {
    pub header: egui::Response,
    pub section: Option<egui::Rect>,
}

/// A header line in the panel (owner 14.12: a mini icon before the title);
/// when open, the section beside the panel at the header's height.
pub fn show(
    ui: &mut egui::Ui,
    id_salt: &str,
    title: &str,
    side: Side,
    icon: Option<egui::Image<'static>>,
    content: impl FnOnce(&mut egui::Ui),
) -> Shown {
    let id = ui.make_persistent_id(("flyout", id_salt));
    let mut open = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let button = match icon {
        Some(image) => egui::Button::image_and_text(image, title),
        None => egui::Button::new(title),
    };
    let header = ui
        .add(button.selected(open).frame_when_inactive(false))
        .hint(if open {
            "Свернуть обратно в панель"
        } else {
            "Развернуть рядом с панелью"
        });
    if header.clicked() {
        open = !open;
    }
    let panel = ui.max_rect();
    let edge = match side {
        Side::Left => panel.left(),
        Side::Right => panel.right(),
    };
    let section = slide(
        ui.ctx(),
        id,
        Place {
            edge,
            top: header.rect.top(),
            side,
        },
        &mut open,
        title,
        None,
        content,
    );
    ui.ctx().data_mut(|d| d.insert_temp(id, open));
    Shown { header, section }
}

/// Where a sliding section stands: beside the panel side at `edge`, its
/// top at `top`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub edge: f32,
    pub top: f32,
    pub side: Side,
}

/// How far the section `id` is out (0 folded, 1 open); call it every frame
/// so the first opening slides too.
pub fn progress(ctx: &egui::Context, id: egui::Id, open: bool) -> f32 {
    ctx.animate_bool_with_time(id.with("slide"), open, SLIDE)
}

/// Owner 14.12: a section that slides out from under the panel edge and
/// folds back the same way; nothing is drawn once it is folded. «×» folds
/// it (sets `open` to false). `accent` draws a strip of that colour under
/// the title (the colour of the card it came from). Returns the section's
/// rect while any of it is out.
pub fn slide(
    ctx: &egui::Context,
    id: egui::Id,
    place: Place,
    open: &mut bool,
    title: &str,
    accent: Option<egui::Color32>,
    content: impl FnOnce(&mut egui::Ui),
) -> Option<egui::Rect> {
    let t = progress(ctx, id, *open);
    if t <= 0. {
        return None;
    }
    let eased = 1. - (1. - t).powi(3);
    let screen = ctx.content_rect();
    let top = place.top.clamp(screen.top() + 4., screen.bottom() - 120.);
    let room = (screen.bottom() - top - 12.).max(100.);
    let width = ctx
        .data(|d| d.get_temp::<f32>(id.with("width")))
        .unwrap_or(WIDTH);
    // Still under the panel by this much; the part under it is clipped,
    // so the section comes out from behind the panel's edge.
    let hidden = (1. - eased) * (width + 12.);
    let (pivot, x, clip) = match place.side {
        Side::Left => (
            egui::Align2::RIGHT_TOP,
            place.edge - 12. + hidden,
            egui::Rect::from_min_max(screen.min, egui::pos2(place.edge, screen.bottom())),
        ),
        Side::Right => (
            egui::Align2::LEFT_TOP,
            place.edge + 12. - hidden,
            egui::Rect::from_min_max(egui::pos2(place.edge, screen.top()), screen.max),
        ),
    };
    let area = egui::Area::new(id.with("area"))
        .order(egui::Order::Foreground)
        .pivot(pivot)
        .fixed_pos(egui::pos2(x, top))
        .show(ctx, |ui| {
            ui.set_clip_rect(clip);
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(WIDTH);
                ui.horizontal(|ui| {
                    ui.strong(title);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").hint("Свернуть").clicked() {
                            *open = false;
                        }
                    });
                });
                match accent {
                    Some(color) => {
                        let (strip, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 3.),
                            egui::Sense::hover(),
                        );
                        ui.painter().rect_filled(strip, 1.5, color);
                        ui.add_space(2.);
                    }
                    None => {
                        ui.separator();
                    }
                }
                // Owner 14.12: as tall as its text, down to the window's
                // bottom; a scroll bar only when the text does not fit.
                // The height is measured each frame, so the section never
                // stays at an old, shorter size.
                let limit = room - 60.;
                let tall = ctx
                    .data(|d| d.get_temp::<f32>(id.with("tall")))
                    .unwrap_or(0.);
                let measured = if tall > limit {
                    egui::ScrollArea::vertical()
                        .max_height(limit)
                        .auto_shrink([true, true])
                        .show(ui, content)
                        .content_size
                        .y
                } else {
                    ui.scope(content).response.rect.height()
                };
                if (measured - tall).abs() > 0.5 {
                    ctx.data_mut(|d| d.insert_temp(id.with("tall"), measured));
                    ctx.request_repaint();
                }
            });
        });
    let rect = area.response.rect;
    ctx.data_mut(|d| d.insert_temp(id.with("width"), rect.width()));
    if t < 1. {
        ctx.request_repaint();
    }
    Some(rect)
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
                let shown = show(ui, "test", "Раздел", side, None, |ui| {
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

    /// Owner 14.12: a section is as tall as its text, down to the window's
    /// bottom — never cut short above it.
    #[test]
    fn a_section_grows_with_its_text_down_to_the_window_bottom() {
        for (lines, fits) in [(30, true), (300, false)] {
            let context = egui::Context::default();
            let mut section = None;
            for _ in 0..6 {
                let time = context.input(|i| i.time) + 0.5;
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1600., 900.),
                    )),
                    time: Some(time),
                    ..Default::default()
                };
                let output = context.run_ui(input, |root| {
                    egui::Panel::right("panel")
                        .default_size(380.)
                        .show(root, |ui| {
                            let mut open = true;
                            section = slide(
                                ui.ctx(),
                                egui::Id::new("tall"),
                                Place {
                                    edge: ui.max_rect().left(),
                                    top: 100.,
                                    side: Side::Left,
                                },
                                &mut open,
                                "Раздел",
                                None,
                                |ui| {
                                    for i in 0..lines {
                                        ui.label(format!("Строка {i}"));
                                    }
                                },
                            );
                        });
                });
                output.drop_without_applying_deltas();
            }
            let section = section.expect("open");
            assert!(section.bottom() <= 900., "{section:?}");
            if fits {
                assert!(section.height() > lines as f32 * 14., "{section:?}");
            } else {
                assert!(section.bottom() > 800., "down to the bottom: {section:?}");
            }
        }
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
