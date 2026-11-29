//! ADR-0068 Multi Compare interface: the mode buttons, ten coloured slots
//! under the top bar, the bottom block and the Basic «Compare» button.
use super::{Actions, ViewerUi};
use crate::compare::{Arrangement, SLOT_COLORS, SLOTS, SubMode, View};
use crate::diagnostic_ui::triangle;
use crate::hint::Hint;
use crate::icons::Icon;
use egui::{Color32, RichText};

/// Height of one slot row.
const SLOT_HEIGHT: f32 = 26.;
/// Side of a slot's clip button.
const CLIP_BUTTON: f32 = 20.;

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
            let button = match self.icons.image(icon, 40.) {
                Some(image) => egui::Button::image(image),
                None => egui::Button::new(if to_compare { "Compare" } else { "Basic" }),
            };
            let response = ui
                .add(button.selected(selected).min_size(egui::vec2(48., 48.)))
                .hint(hint);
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
        #[cfg(test)]
        self.clip_rects.clear();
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
        // A hidden model's slot is pale.
        let alpha = if entry.is_some_and(|e| e.hidden) {
            alpha / 3
        } else {
            alpha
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
        // ADR-0068 step 5: room for the clip buttons at the right end.
        let buttons = entry.is_some_and(|e| e.clips > 0) && rect.width() >= 150.;
        let text_right = if buttons { 3. * CLIP_BUTTON + 14. } else { 12. };
        if !text.is_empty() {
            let galley = painter.layout(
                text.clone(),
                egui::FontId::proportional(13.),
                Color32::from_rgb(245, 246, 250),
                rect.width() - 12. - text_right,
            );
            let clip = egui::Rect::from_min_max(
                rect.min + egui::vec2(12., 0.),
                rect.max - egui::vec2(text_right, 0.),
            );
            painter.with_clip_rect(clip).galley(
                egui::pos2(clip.left(), rect.center().y - galley.size().y / 2.),
                galley,
                Color32::WHITE,
            );
        }
        let Some(entry) = entry else {
            return;
        };
        let response = response.hint(if entry.basic {
            format!("{text}\nМодель из Basic (только просмотр здесь). ПКМ — меню.")
        } else {
            format!("{text}\nНажмите, чтобы показать. ПКМ — меню.")
        });
        if response.double_clicked() {
            // ADR-0068 step 6: a double click opens the model in Basic.
            actions.compare_open_basic = Some(slot);
        } else if response.clicked() {
            actions.compare_show = Some(slot);
        }
        if entry.hidden {
            ui.painter().line_segment(
                [
                    rect.left_center() + egui::vec2(10., 0.),
                    rect.right_center() - egui::vec2(10., 0.),
                ],
                egui::Stroke::new(1., Color32::from_rgba_unmultiplied(255, 255, 255, 90)),
            );
        }
        if buttons {
            self.clip_buttons(ui, rect, slot, entry, actions);
        }
        let basic = entry.basic;
        let hidden = entry.hidden;
        response.context_menu(|ui| {
            if ui.button("Навести камеру").clicked() {
                actions.compare_show = Some(slot);
                ui.close();
            }
            if ui
                .button("Открыть в Basic")
                .hint("Модель откроется одна в обычном редакторе · двойной щелчок")
                .clicked()
            {
                actions.compare_open_basic = Some(slot);
                ui.close();
            }
            ui.separator();
            if ui
                .button(if hidden {
                    "Показать"
                } else {
                    "Скрыть"
                })
                .clicked()
            {
                actions.compare_hide = Some((slot, !hidden));
                ui.close();
            }
            if ui.button("Только эта (solo)").clicked() {
                actions.compare_solo = Some(slot);
                ui.close();
            }
            if ui.button("Показать все").clicked() {
                actions.compare_show_all = true;
                ui.close();
            }
            if !basic {
                ui.separator();
                if ui.button("Убрать из сравнения").clicked() {
                    actions.compare_remove = Some(slot);
                    ui.close();
                }
            }
        });
    }

    /// ◀ previous clip, ▶ / ❚❚ play or pause, ▶ next clip: contrast round
    /// buttons at the right end of a slot (on top of it).
    fn clip_buttons(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        slot: usize,
        entry: &crate::compare::SlotView,
        actions: &mut Actions,
    ) {
        let clip = entry.clip.clone().unwrap_or_else(|| "первый клип".into());
        for (i, step) in [-1i8, 0, 1].into_iter().enumerate() {
            let centre = egui::pos2(
                rect.right() - 6. - CLIP_BUTTON * (2.5 - i as f32) - 2. * (2 - i) as f32,
                rect.center().y,
            );
            let button = egui::Rect::from_center_size(centre, egui::vec2(CLIP_BUTTON, CLIP_BUTTON));
            #[cfg(test)]
            self.clip_rects.push((slot, step, button));
            let response = ui.interact(
                button,
                ui.id().with(("clip", slot, step)),
                egui::Sense::click(),
            );
            let painter = ui.painter();
            let fill = if response.hovered() {
                Color32::from_rgb(250, 250, 252)
            } else {
                Color32::from_rgba_unmultiplied(16, 18, 24, 220)
            };
            let ink = if response.hovered() {
                Color32::from_rgb(16, 18, 24)
            } else {
                Color32::WHITE
            };
            painter.circle_filled(centre, CLIP_BUTTON / 2., fill);
            match step {
                -1 => triangle(painter, centre, 4.5, egui::vec2(-1., 0.), ink),
                1 => triangle(painter, centre, 4.5, egui::vec2(1., 0.), ink),
                _ if entry.playing => {
                    for dx in [-2.5, 2.5] {
                        painter.rect_filled(
                            egui::Rect::from_center_size(
                                centre + egui::vec2(dx, 0.),
                                egui::vec2(2.6, 9.),
                            ),
                            0.5,
                            ink,
                        );
                    }
                }
                _ => triangle(
                    painter,
                    centre + egui::vec2(1., 0.),
                    5.,
                    egui::vec2(1., 0.),
                    ink,
                ),
            }
            let hint = match step {
                -1 => "Предыдущий клип".to_owned(),
                1 => "Следующий клип".to_owned(),
                _ if entry.playing => format!("Пауза · {clip}"),
                _ => format!("Играть · {clip} (клипов: {})", entry.clips),
            };
            if response.hint(hint).clicked() {
                actions.compare_clip = Some((slot, step));
            }
        }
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
                    // Sub-modes: «Вьюпорты» and «В линейку»; «Свободный» next.
                    #[cfg(test)]
                    self.submode_rects.clear();
                    for (icon, label, hint, submode) in [
                        (
                            Icon::Camera,
                            "Вьюпорты",
                            "Каждая модель в своём вьюпорте со своей камерой",
                            Some(SubMode::Viewports),
                        ),
                        (
                            Icon::Radar,
                            "В линейку",
                            "Все модели в одной сцене: линия, квадрат или круг",
                            Some(SubMode::Lineup),
                        ),
                        (
                            Icon::Waypoint,
                            "Свободный",
                            "Каждую модель можно повернуть, передвинуть по полу и изменить по высоте",
                            Some(SubMode::Free),
                        ),
                    ] {
                        let response = ui.add_enabled(
                            submode.is_some(),
                            self.icons
                                .button(icon, 22., label)
                                .selected(submode == Some(view.submode))
                                .corner_radius(10.),
                        );
                        let Some(submode) = submode else {
                            response.disabled_hint(hint);
                            continue;
                        };
                        let response = response.hint(hint);
                        #[cfg(test)]
                        self.submode_rects.push((submode, response.rect));
                        if response.clicked() && submode != view.submode {
                            actions.compare_submode = Some(submode);
                        }
                    }
                    ui.separator();
                    if view.submode == SubMode::Free {
                        ui.label("Выберите модель в слоте:")
                            .hint("Кольцо — поворот вокруг своей оси, квадрат — по полу, стрелка вверх или центр — размер по высоте. Только вид: файлы не меняются.");
                        let reset = ui
                            .button("В линию")
                            .hint("Вернуть все модели в одну линию");
                        actions.compare_free_reset |= reset.clicked();
                    } else if view.submode == SubMode::Viewports {
                        let sync = ui
                            .add(egui::Button::selectable(view.sync_cameras, "Синхронная камера"))
                            .hint("Вращение, сдвиг и приближение в одном вьюпорте повторяются во всех");
                        #[cfg(test)]
                        {
                            self.sync_rect = sync.rect;
                        }
                        if sync.clicked() {
                            actions.compare_sync = Some(!view.sync_cameras);
                        }
                    } else {
                        for (arrangement, label, hint) in [
                            (Arrangement::Line, "Линия", "Модели в одну линию"),
                            (Arrangement::Square, "Квадрат", "Модели сеткой, почти квадратом"),
                            (Arrangement::Circle, "Круг", "Модели по кругу"),
                        ] {
                            let response = ui
                                .add(egui::Button::selectable(view.arrangement == arrangement, label))
                                .hint(hint);
                            #[cfg(test)]
                            self.arrangement_rects.push((arrangement, response.rect));
                            if response.clicked() {
                                actions.compare_arrangement = Some(arrangement);
                            }
                        }
                    }
                    let height = ui
                        .add_visible(view.submode != SubMode::Free, egui::Button::selectable(view.same_height, "Одна высота"))
                        .hint("Автовыравнивание: все модели одной высоты (только вид, файлы не меняются)");
                    #[cfg(test)]
                    {
                        self.same_height_rect = height.rect;
                    }
                    if height.clicked() {
                        actions.compare_same_height = Some(!view.same_height);
                    }
                    // ADR-0068 step 6: the floor under each model in its slot
                    // colour · Ctrl+`.
                    let glow = ui
                        .add(egui::Button::selectable(view.highlight, "Подсветка"))
                        .hint("Подсветить пол под каждой моделью цветом её слота · Ctrl+` (ё)");
                    #[cfg(test)]
                    {
                        self.highlight_rect = glow.rect;
                    }
                    if glow.clicked() {
                        actions.compare_highlight = Some(!view.highlight);
                    }
                    // ADR-0068 step 5: every model's clip at once.
                    if view.slots.iter().flatten().any(|e| e.clips > 0) {
                        ui.separator();
                        let playing = view.slots.iter().flatten().any(|e| e.playing);
                        let all = ui
                            .button(if playing { "❚❚ Все" } else { "▶ Все" })
                            .hint(if playing {
                                "Остановить анимации всех моделей"
                            } else {
                                "Запустить анимации всех моделей сразу"
                            });
                        if all.clicked() {
                            actions.compare_play_all = Some(!playing);
                        }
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
                            .hint("Вернуться в обычный редактор · Enter");
                        actions.compare_toggle |= back.clicked();
                    });
                });
            });
    }

    /// «Вьюпорты»: the model's name in its slot colour at the top of each
    /// viewport and a thin frame around it (the cells match the renderer's).
    pub(super) fn viewport_labels(&mut self, root: &egui::Ui, view: &View) {
        if view.submode != SubMode::Viewports {
            return;
        }
        let models: Vec<(usize, &str)> = view
            .slots
            .iter()
            .enumerate()
            .filter_map(|(slot, entry)| entry.as_ref().map(|e| (slot, e.name.as_str())))
            .collect();
        let scene = self.scene;
        let cells = crate::compare::viewport_grid(
            models.len(),
            [scene.min.x, scene.min.y, scene.width(), scene.height()],
            crate::compare::VIEWPORT_GAP,
        );
        let painter = root.painter().with_clip_rect(scene);
        for ((slot, name), cell) in models.into_iter().zip(cells) {
            let rect = egui::Rect::from_min_size(
                egui::pos2(cell[0], cell[1]),
                egui::vec2(cell[2], cell[3]),
            );
            let [r, g, b] = SLOT_COLORS[slot % SLOTS];
            let colour = Color32::from_rgb(r, g, b);
            painter.rect_stroke(
                rect,
                4.,
                egui::Stroke::new(if view.shown == Some(slot) { 2. } else { 1. }, colour),
                egui::StrokeKind::Inside,
            );
            let galley = painter.layout(
                name.to_owned(),
                egui::FontId::proportional(13.),
                Color32::from_rgb(245, 246, 250),
                (rect.width() - 24.).max(20.),
            );
            let plate = egui::Rect::from_min_size(
                rect.min + egui::vec2(6., 6.),
                galley.size() + egui::vec2(16., 6.),
            )
            .intersect(rect);
            painter.rect_filled(
                plate,
                plate.height() / 2.,
                Color32::from_rgba_unmultiplied(r, g, b, 170),
            );
            painter.galley(plate.min + egui::vec2(8., 3.), galley, Color32::WHITE);
        }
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
                    .hint("Multi Compare: сравнение до 10 моделей · Enter. Перетащите в окно ещё модели — они добавятся сюда.");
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
