//! ADR-0068 Multi Compare interface: the mode buttons, ten coloured slots
//! under the top bar, the bottom block and the Basic «Compare» button.
use super::{Actions, ViewerUi};
use crate::compare::{Arrangement, SLOT_COLORS, SLOTS, View};
use crate::icons::Icon;
use egui::{Color32, RichText};

/// Height of one slot row.
const SLOT_HEIGHT: f32 = 26.;

impl ViewerUi {
    /// Two icon buttons in the top bar: «Basic» and «Multi Compare».
    pub(super) fn mode_buttons(&mut self, ui: &mut egui::Ui, actions: &mut Actions) {
        let compare = self.compare.is_some();
        for (icon, to_compare, hint) in [
            (Icon::Basic, false, "Basic — обычный редактор · Enter"),
            (
                Icon::Compare,
                true,
                "Multi Compare — сравнение до 10 моделей · Enter",
            ),
        ] {
            let selected = compare == to_compare;
            let button = match self.icons.image(icon, 24.) {
                Some(image) => egui::Button::image(image),
                None => egui::Button::new(if to_compare { "Compare" } else { "Basic" }),
            };
            let response = ui
                .add(button.selected(selected).min_size(egui::vec2(30., 30.)))
                .on_hover_text(hint);
            #[cfg(test)]
            self.mode_rects.push((to_compare, response.rect));
            if response.clicked() && !selected {
                actions.compare_mode = Some(to_compare);
            }
        }
    }

    /// Ten slots, two rows of five, under the top bar. A click shows the
    /// model; the right button opens its menu.
    pub(super) fn compare_slots(
        &mut self,
        root: &mut egui::Ui,
        view: &View,
        actions: &mut Actions,
    ) {
        #[cfg(test)]
        self.slot_rects.clear();
        egui::Panel::top("compare_slots")
            .exact_size(2. * SLOT_HEIGHT + 14.)
            .resizable(false)
            .show(root, |ui| {
                let gap = 6.;
                let width = ((ui.available_width() - 4. * gap) / 5.).max(40.);
                ui.spacing_mut().item_spacing = egui::vec2(gap, 4.);
                for row in 0..2 {
                    ui.horizontal(|ui| {
                        for column in 0..5 {
                            let slot = row * 5 + column;
                            self.slot_cell(ui, view, slot, width, actions);
                        }
                    });
                }
            });
    }

    fn slot_cell(
        &mut self,
        ui: &mut egui::Ui,
        view: &View,
        slot: usize,
        width: f32,
        actions: &mut Actions,
    ) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, SLOT_HEIGHT), egui::Sense::click());
        #[cfg(test)]
        self.slot_rects.push(rect);
        let [r, g, b] = SLOT_COLORS[slot % SLOTS];
        let entry = view.slots.get(slot).and_then(Option::as_ref);
        let shown = view.shown == Some(slot);
        let painter = ui.painter();
        let alpha = match (entry.is_some(), shown, response.hovered()) {
            (false, _, _) => 40,
            (true, true, _) => 200,
            (true, false, true) => 150,
            (true, false, false) => 110,
        };
        painter.rect_filled(
            rect,
            SLOT_HEIGHT / 2.,
            Color32::from_rgba_unmultiplied(r, g, b, alpha),
        );
        if shown {
            painter.rect_stroke(
                rect,
                SLOT_HEIGHT / 2.,
                egui::Stroke::new(2., Color32::from_rgb(240, 240, 245)),
                egui::StrokeKind::Inside,
            );
        }
        let text = match entry {
            Some(entry) if entry.basic => format!("{} · Basic", entry.name),
            Some(entry) => entry.name.clone(),
            None => String::new(),
        };
        if !text.is_empty() {
            let galley = painter.layout(
                text.clone(),
                egui::FontId::proportional(13.),
                Color32::from_rgb(245, 246, 250),
                rect.width() - 24.,
            );
            let clip = rect.shrink2(egui::vec2(12., 0.));
            painter.with_clip_rect(clip).galley(
                egui::pos2(clip.left(), rect.center().y - galley.size().y / 2.),
                galley,
                Color32::WHITE,
            );
        }
        let Some(entry) = entry else {
            return;
        };
        let response = response.on_hover_text(if entry.basic {
            format!("{text}\nМодель из Basic (только просмотр здесь). ПКМ — меню.")
        } else {
            format!("{text}\nНажмите, чтобы показать. ПКМ — меню.")
        });
        if response.clicked() {
            actions.compare_show = Some(slot);
        }
        let basic = entry.basic;
        response.context_menu(|ui| {
            if ui.button("Показать").clicked() {
                actions.compare_show = Some(slot);
                ui.close();
            }
            if !basic && ui.button("Убрать из сравнения").clicked() {
                actions.compare_remove = Some(slot);
                ui.close();
            }
        });
    }

    /// The Compare block at the bottom: sub-modes (coming in the next
    /// steps), the number of models and the way back to Basic.
    pub(super) fn compare_block(
        &mut self,
        root: &mut egui::Ui,
        view: &View,
        actions: &mut Actions,
    ) {
        #[cfg(test)]
        self.arrangement_rects.clear();
        egui::Panel::bottom("compare_block")
            .exact_size(46.)
            .resizable(false)
            .show(root, |ui| {
                ui.horizontal_centered(|ui| {
                    // Sub-modes: «В линейку» works; the others come next.
                    for (icon, label, hint, ready) in [
                        (
                            Icon::Camera,
                            "Вьюпорты",
                            "Каждая модель в своём вьюпорте — следующий шаг",
                            false,
                        ),
                        (
                            Icon::Radar,
                            "В линейку",
                            "Все модели в одной сцене: линия, квадрат или круг",
                            true,
                        ),
                        (
                            Icon::Waypoint,
                            "Свободный",
                            "Свободная расстановка по полу — следующие шаги",
                            false,
                        ),
                    ] {
                        let response = ui.add_enabled(
                            ready,
                            self.icons
                                .button(icon, 22., label)
                                .selected(ready)
                                .corner_radius(10.),
                        );
                        if ready {
                            response.on_hover_text(hint);
                        } else {
                            response.on_disabled_hover_text(hint);
                        }
                    }
                    ui.separator();
                    for (arrangement, label, hint) in [
                        (Arrangement::Line, "Линия", "Модели в одну линию"),
                        (Arrangement::Square, "Квадрат", "Модели сеткой, почти квадратом"),
                        (Arrangement::Circle, "Круг", "Модели по кругу"),
                    ] {
                        let response = ui
                            .add(egui::Button::selectable(view.arrangement == arrangement, label))
                            .on_hover_text(hint);
                        #[cfg(test)]
                        self.arrangement_rects.push((arrangement, response.rect));
                        if response.clicked() {
                            actions.compare_arrangement = Some(arrangement);
                        }
                    }
                    let height = ui
                        .add(egui::Button::selectable(view.same_height, "Одна высота"))
                        .on_hover_text("Автовыравнивание: все модели одной высоты (только вид, файлы не меняются)");
                    #[cfg(test)]
                    {
                        self.same_height_rect = height.rect;
                    }
                    if height.clicked() {
                        actions.compare_same_height = Some(!view.same_height);
                    }
                    ui.separator();
                    let count = view.slots.iter().flatten().count();
                    ui.label(format!("Моделей: {count} из {SLOTS}"));
                    if view.queued > 0 {
                        ui.spinner();
                        ui.label(format!("загружается: {}", view.queued));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let back = ui
                            .add(self.icons.button(Icon::Basic, 22., "Basic"))
                            .on_hover_text("Вернуться в обычный редактор · Enter");
                        actions.compare_toggle |= back.clicked();
                    });
                });
            });
    }

    /// Basic: the «Compare» button at the bottom-left of the viewport.
    pub(super) fn compare_button(&mut self, context: &egui::Context, actions: &mut Actions) {
        let scene = self.scene;
        if scene.width() < 200. || scene.height() < 120. {
            return;
        }
        egui::Area::new(egui::Id::new("compare_button"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(scene.left_bottom() + egui::vec2(10., -10.))
            .show(context, |ui| {
                let response = ui
                    .add(
                        self.icons
                            .button(Icon::Compare, 22., RichText::new("Compare").size(14.))
                            .corner_radius(14.)
                            .min_size(egui::vec2(0., 34.)),
                    )
                    .on_hover_text("Multi Compare: сравнение до 10 моделей · Enter. Перетащите в окно ещё модели — они добавятся сюда.");
                #[cfg(test)]
                {
                    self.compare_button_rect = response.rect;
                }
                actions.compare_toggle |= response.clicked();
                if response.hovered() {
                    self.pointer_on_gizmo = true;
                }
            });
    }
}
