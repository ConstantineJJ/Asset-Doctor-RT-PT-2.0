//! ADR-0068 Multi Compare interface: the mode buttons, ten coloured slots
//! under the top bar, the bottom block and the Basic «Compare» button.
use super::{Actions, Mode, ViewerUi};
use crate::compare::{Arrangement, SLOT_COLORS, SLOTS, SubMode, View};
use crate::diagnostic_ui::triangle;
use crate::hint::Hint;
use crate::icons::Icon;
use egui::{Color32, RichText};

/// Height of one slot row.
const SLOT_HEIGHT: f32 = 26.;
/// Side of a slot's clip button.
const CLIP_BUTTON: f32 = 20.;
/// Owner 2026-12-01: the square at a slot's left end (open in Basic) and
/// the cross at its right end (remove from the comparison).
const CELL_BUTTON: f32 = 18.;

impl ViewerUi {
    /// ADR-0075: four mode buttons in the top bar — Basic, Rig, Animation,
    /// Multi Compare (keys 1…4).
    pub(super) fn mode_buttons(&mut self, ui: &mut egui::Ui, actions: &mut Actions) {
        let current = self.mode();
        for (mode, icon, hint) in [
            (
                Mode::Basic,
                Icon::Basic,
                "Basic — анализ, ремонт, объекты · 1",
            ),
            (
                Mode::Rig,
                Icon::Skeleton,
                "Rig — суставы, скин, подгонка · 2",
            ),
            (
                Mode::Animation,
                Icon::AnimationTimeline,
                "Animation — клипы, ключи, таймлайн · 3",
            ),
            (
                Mode::Compare,
                Icon::Compare,
                "Multi Compare — сравнение до 10 моделей · 4 или Enter",
            ),
        ] {
            let selected = current == mode;
            // Owner 2026-12-09: with «авто-Compare» off the Compare icon is
            // black and white (the mode still opens with a click).
            let image = if mode == Mode::Compare && !self.auto_compare {
                self.icons.image_grey(icon, 34.)
            } else {
                self.icons.image(icon, 34.)
            };
            let button = match image {
                Some(image) => egui::Button::image(image),
                None => egui::Button::new(mode.label()),
            };
            let response = ui
                .add(button.selected(selected).min_size(egui::vec2(42., 42.)))
                .hint(hint);
            #[cfg(test)]
            self.mode_rects.push((mode, response.rect));
            if response.clicked() && !selected {
                actions.mode = Some(mode);
            }
        }
        // Owner 2026-12-09: «авто-Compare» — a model dropped or opened while
        // another is open goes to Multi Compare (on) or replaces it (off).
        let on = self.auto_compare;
        let button = match self.icons.image(Icon::AutoCompare, 30.) {
            Some(image) => egui::Button::image(image),
            None => egui::Button::new("Авто"),
        };
        let response = ui
            .add(button.selected(on).min_size(egui::vec2(48., 48.)))
            .hint(if on {
                "Авто-Compare включён: новая модель (перетаскиванием или «Открыть…») при открытой модели уходит в Multi Compare. Нажмите — выключить: новая модель заменит текущую."
            } else {
                "Авто-Compare выключен: новая модель (перетаскиванием или «Открыть…») заменяет текущую. Нажмите — включить: она пойдёт в Multi Compare. Несколько файлов сразу всегда открывают Compare."
            });
        #[cfg(test)]
        {
            self.auto_compare_rect = response.rect;
        }
        if response.clicked() {
            self.auto_compare = !on;
            actions.auto_compare_changed = true;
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
        #[cfg(test)]
        self.cell_rects.clear();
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
        // ADR-0068 step 5: room for the clip buttons at the right end, left
        // of the cross; the square sits at the left end.
        let cells = entry.is_some() && rect.width() >= 90.;
        let buttons = entry.is_some_and(|e| e.clips > 0) && rect.width() >= 190.;
        let cross = if cells { CELL_BUTTON + 8. } else { 0. };
        let text_left = if cells { CELL_BUTTON + 14. } else { 12. };
        let text_right = cross + if buttons { 3. * CLIP_BUTTON + 14. } else { 12. };
        if !text.is_empty() {
            let galley = painter.layout(
                text.clone(),
                egui::FontId::proportional(13.),
                Color32::from_rgb(245, 246, 250),
                rect.width() - text_left - text_right,
            );
            let clip = egui::Rect::from_min_max(
                rect.min + egui::vec2(text_left, 0.),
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
            self.clip_buttons(ui, rect, cross, slot, entry, actions);
        }
        if cells {
            self.cell_buttons(ui, rect, slot, entry, actions);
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

    /// Owner 2026-12-01: the square at the left end opens the model in Basic
    /// (like a double click); the cross at the right end removes it from the
    /// comparison. The Basic model's own slot cannot be removed here (its
    /// cross is dim; «Очистить сцену» clears it).
    fn cell_buttons(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        slot: usize,
        entry: &crate::compare::SlotView,
        actions: &mut Actions,
    ) {
        let size = egui::vec2(CELL_BUTTON, CELL_BUTTON);
        let square = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 6. + CELL_BUTTON / 2., rect.center().y),
            size,
        );
        let cross = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 6. - CELL_BUTTON / 2., rect.center().y),
            size,
        );
        #[cfg(test)]
        self.cell_rects.push((slot, square, cross));
        let open = ui.interact(square, ui.id().with(("open", slot)), egui::Sense::click());
        let remove = ui.interact(
            cross,
            ui.id().with(("remove", slot)),
            if entry.basic {
                egui::Sense::hover()
            } else {
                egui::Sense::click()
            },
        );
        let painter = ui.painter();
        let ink = |hovered: bool| {
            if hovered {
                Color32::from_rgb(16, 18, 24)
            } else {
                Color32::WHITE
            }
        };
        if open.hovered() {
            painter.rect_filled(square, 3., Color32::from_rgb(250, 250, 252));
        }
        painter.rect_stroke(
            square.shrink(4.),
            2.,
            egui::Stroke::new(1.6, ink(open.hovered())),
            egui::StrokeKind::Inside,
        );
        let active = remove.hovered() && !entry.basic;
        painter.circle_filled(
            cross.center(),
            CELL_BUTTON / 2.,
            if active {
                Color32::from_rgb(250, 250, 252)
            } else {
                Color32::from_rgba_unmultiplied(16, 18, 24, 200)
            },
        );
        let arm = 4.;
        let stroke = egui::Stroke::new(
            1.8,
            if entry.basic {
                Color32::from_rgba_unmultiplied(255, 255, 255, 70)
            } else {
                ink(active)
            },
        );
        let c = cross.center();
        painter.line_segment(
            [c + egui::vec2(-arm, -arm), c + egui::vec2(arm, arm)],
            stroke,
        );
        painter.line_segment(
            [c + egui::vec2(-arm, arm), c + egui::vec2(arm, -arm)],
            stroke,
        );
        if open
            .hint(if entry.basic {
                "Вернуться в Basic · двойной щелчок по ячейке или по модели"
            } else {
                "Открыть в Basic · двойной щелчок по ячейке или по модели"
            })
            .clicked()
        {
            actions.compare_open_basic = Some(slot);
        }
        let remove = remove.hint(if entry.basic {
            "Модель Basic не убирается из сравнения; «Очистить сцену» убирает все модели"
        } else {
            "Убрать из сравнения"
        });
        if remove.clicked() && !entry.basic {
            actions.compare_remove = Some(slot);
        }
    }

    /// ◀ previous clip, ▶ / ❚❚ play or pause, ▶ next clip: contrast round
    /// buttons at the right end of a slot (on top of it), left of the
    /// cross (`right`: its width).
    #[allow(clippy::too_many_arguments)]
    fn clip_buttons(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        right: f32,
        slot: usize,
        entry: &crate::compare::SlotView,
        actions: &mut Actions,
    ) {
        let clip = entry.clip.clone().unwrap_or_else(|| "первый клип".into());
        for (i, step) in [-1i8, 0, 1].into_iter().enumerate() {
            let centre = egui::pos2(
                rect.right() - right - 6. - CLIP_BUTTON * (2.5 - i as f32) - 2. * (2 - i) as f32,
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
                    // colour · ` toggles, Ctrl held shows it.
                    let glow = ui
                        .add(egui::Button::selectable(view.highlight, "Подсветка"))
                        .hint("Подсветить пол под каждой моделью цветом её слота: ` (ё, ~) — вкл/выкл; удерживайте Ctrl — подсветка, пока клавиша нажата");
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
    /// Owner 2026-12-16: «В линейку» marks the chosen model with a white
    /// ring on the floor under it.
    pub(super) fn chosen_ring(&self, root: &egui::Ui, view: &View) {
        if view.chosen_ring.len() < 3 || view.chosen_ring.iter().any(Option::is_none) {
            return;
        }
        let scene = self.scene;
        let points: Vec<egui::Pos2> = view
            .chosen_ring
            .iter()
            .flatten()
            .map(|p| {
                egui::pos2(
                    scene.min.x + p[0] * scene.width(),
                    scene.min.y + p[1] * scene.height(),
                )
            })
            .collect();
        let painter = root.painter().with_clip_rect(scene);
        painter.add(egui::Shape::closed_line(
            points.clone(),
            egui::Stroke::new(5., egui::Color32::from_rgba_unmultiplied(10, 14, 22, 120)),
        ));
        painter.add(egui::Shape::closed_line(
            points,
            egui::Stroke::new(2.5, egui::Color32::from_rgb(245, 245, 245)),
        ));
    }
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

    /// ADR-0068 step 7: the ruler (a right triangle with marks) at the
    /// right edge of the viewport. A click opens or closes the black
    /// curtain; dragging it pulls the curtain up to 3/4 of the window.
    pub(super) fn comparison_curtain(&mut self, context: &egui::Context, view: &View, width: f32) {
        let scene = self.scene;
        if scene.width() < 200. || scene.height() < 120. {
            return;
        }
        let max = (width * 0.75).min(scene.width() - 40.).max(0.);
        self.curtain = self.curtain.clamp(0., max);
        let handle_at = egui::pos2(scene.right() - self.curtain - 40., scene.top() + 10.);
        let handle = egui::Area::new(egui::Id::new("compare_ruler"))
            .order(egui::Order::Foreground)
            .fixed_pos(handle_at)
            .show(context, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(32., 32.), egui::Sense::click_and_drag());
                let painter = ui.painter();
                let hot = response.hovered() || response.dragged();
                painter.rect_filled(
                    rect,
                    6.,
                    Color32::from_rgba_unmultiplied(12, 14, 18, if hot { 240 } else { 200 }),
                );
                // A right-triangle ruler: the right angle at the bottom left,
                // marks along the bottom edge.
                let ink = if hot {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(220, 224, 232)
                };
                let a = rect.left_bottom() + egui::vec2(6., -6.);
                let b = rect.right_bottom() + egui::vec2(-6., -6.);
                let c = rect.left_top() + egui::vec2(6., 6.);
                painter.add(egui::Shape::closed_line(
                    vec![a, b, c],
                    egui::Stroke::new(1.6, ink),
                ));
                for i in 1..5 {
                    let x = a.x + (b.x - a.x) * i as f32 / 5.;
                    let len = if i % 2 == 0 { 5. } else { 3. };
                    painter.line_segment(
                        [egui::pos2(x, a.y), egui::pos2(x, a.y - len)],
                        egui::Stroke::new(1.2, ink),
                    );
                }
                (rect, response)
            });
        let (rect, response) = handle.inner;
        #[cfg(test)]
        {
            self.ruler_rect = rect;
        }
        #[cfg(not(test))]
        let _ = rect;
        let response = response
            .hint("Сравнение: таблица и графики · щелчок — открыть или закрыть, тянуть — шире");
        if response.dragged() {
            self.curtain = (self.curtain - response.drag_delta().x).clamp(0., max);
        } else if response.clicked() {
            self.curtain = if self.curtain > 40. {
                0.
            } else {
                (width * 0.5).min(max)
            };
        }
        if response.hovered() || response.dragged() {
            self.pointer_on_gizmo = true;
        }
        if self.curtain < 1. {
            return;
        }
        let area = egui::Rect::from_min_max(
            egui::pos2(scene.right() - self.curtain, scene.top()),
            scene.right_bottom(),
        );
        egui::Area::new(egui::Id::new("compare_curtain"))
            .order(egui::Order::Middle)
            .fixed_pos(area.min)
            .show(context, |ui| {
                ui.set_min_size(area.size());
                ui.set_max_size(area.size());
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(8, 9, 12, 240))
                    .inner_margin(12.)
                    .show(ui, |ui| {
                        ui.set_min_size(area.size() - egui::vec2(24., 24.));
                        egui::ScrollArea::both()
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.comparison_table(ui, view));
                    });
            });
        if context
            .pointer_hover_pos()
            .is_some_and(|p| area.contains(p))
        {
            self.pointer_on_gizmo = true;
        }
    }

    /// The table (a row per parameter, a column per model in its slot
    /// colour, the largest value marked) and the charts.
    fn comparison_table(&mut self, ui: &mut egui::Ui, view: &View) {
        use crate::compare::{ModelStats, SizeMode};
        ui.heading("Сравнение моделей");
        if view.stats.is_empty() {
            ui.label("Нет моделей.");
            return;
        }
        // Owner 2026-12-08: height and width × depth at rest or in the pose
        // each model shows now.
        ui.horizontal(|ui| {
            ui.label("Габарит:");
            let mode = &mut self.compare_size_mode;
            ui.selectable_value(mode, SizeMode::Rest, "В покое")
                .on_hover_text("Размеры модели как в файле, без анимации");
            ui.selectable_value(mode, SizeMode::Pose, "В текущей позе")
                .on_hover_text("Размеры в позе, которую модель показывает сейчас (клип играет или на паузе); модель без показанной позы — в покое. Во время проигрывания пересчитывается до четырёх раз в секунду");
        });
        let mb = |b: u64| format!("{:.1} МБ", b as f64 / 1048576.);
        let count = |n: usize| {
            if n == 0 {
                "—".to_owned()
            } else {
                thousands(n as u64)
            }
        };
        #[allow(clippy::type_complexity)]
        let rows: Vec<(&str, &str, Box<dyn Fn(&ModelStats) -> (String, f64)>)> = vec![
            (
                "Файл",
                "Размер GLB-файла",
                Box::new(move |s| (mb(s.file_bytes), s.file_bytes as f64)),
            ),
            (
                "Вершины",
                "Вершины отрисовки",
                Box::new(move |s| (count(s.vertices), s.vertices as f64)),
            ),
            (
                "Треугольники",
                "Треугольники отрисовки",
                Box::new(move |s| (count(s.triangles), s.triangles as f64)),
            ),
            (
                "Draw Calls",
                "Вызовы отрисовки (экземпляры примитивов)",
                Box::new(move |s| (count(s.draw_calls), s.draw_calls as f64)),
            ),
            (
                "Примитивы",
                "Примитивы мешей в файле",
                Box::new(move |s| (count(s.primitives), s.primitives as f64)),
            ),
            (
                "Узлы",
                "Узлы сцены",
                Box::new(move |s| (count(s.nodes), s.nodes as f64)),
            ),
            (
                "Материалы",
                "Разные наборы материала, как их рисует рендер: множители, normal scale, сила AO, альфа, текстуры и их UV. Одинаковые материалы под разными номерами glTF — один; без материала — один по умолчанию",
                Box::new(move |s| (count(s.materials), s.materials as f64)),
            ),
            (
                "Текстуры",
                "Текстуры в файле",
                Box::new(move |s| (count(s.textures), s.textures as f64)),
            ),
            (
                "Память текстур",
                "Распакованные текстуры с mip-уровнями",
                Box::new(move |s| (mb(s.texture_bytes), s.texture_bytes as f64)),
            ),
            (
                "Высота",
                "Высота модели в единицах файла",
                Box::new(|s| (format!("{:.2}", s.size[1]), f64::from(s.size[1]))),
            ),
            (
                "Ш × Г",
                "Ширина и глубина в единицах файла",
                Box::new(|s| {
                    (
                        format!("{:.2} × {:.2}", s.size[0], s.size[2]),
                        f64::from(s.size[0] * s.size[2]),
                    )
                }),
            ),
            (
                "Суставы",
                "Суставы скинов",
                Box::new(move |s| (count(s.joints), s.joints as f64)),
            ),
            (
                "Клипы",
                "Клипы анимации",
                Box::new(move |s| (count(s.clips), s.clips as f64)),
            ),
            (
                "Морф-цели",
                "Морф-цели (blend shapes)",
                Box::new(move |s| (count(s.morph_targets), s.morph_targets as f64)),
            ),
            (
                "BLEND",
                "Части с прозрачностью (glTF BLEND)",
                Box::new(move |s| (count(s.blended), s.blended as f64)),
            ),
            (
                "Здоровье",
                "Замечания «Здоровья»",
                Box::new(|s| match s.findings {
                    None => ("н/д".to_owned(), 0.),
                    Some(0) if s.complete => ("OK".to_owned(), 0.),
                    Some(n) => (
                        format!("{n}{}", if s.complete { "" } else { "*" }),
                        n as f64,
                    ),
                }),
            ),
        ];
        #[cfg(test)]
        {
            self.curtain_rows = rows.len();
        }
        egui::Grid::new("compare_table")
            .striped(true)
            .spacing(egui::vec2(18., 6.))
            .show(ui, |ui| {
                ui.label("");
                for s in &view.stats {
                    let [r, g, b] = SLOT_COLORS[s.slot % SLOTS];
                    let name: String = s.name.chars().take(18).collect();
                    ui.label(
                        RichText::new(name)
                            .strong()
                            .color(Color32::from_rgb(r, g, b)),
                    )
                    .hint(&s.name);
                }
                ui.end_row();
                for (label, hint, value) in &rows {
                    ui.label(RichText::new(*label).strong()).hint(*hint);
                    let values: Vec<(String, f64)> = view.stats.iter().map(value).collect();
                    let largest = values.iter().map(|v| v.1).fold(f64::MIN, f64::max);
                    for (text, number) in values {
                        // The largest value of a row stands out (when they differ).
                        let mark = view.stats.len() > 1 && number > 0. && number == largest;
                        ui.label(if mark {
                            RichText::new(text).color(Color32::from_rgb(255, 190, 110))
                        } else {
                            RichText::new(text)
                        });
                    }
                    ui.end_row();
                }
            });
        ui.add_space(14.);
        for (title, value) in [
            (
                "Draw Calls",
                Box::new(|s: &ModelStats| s.draw_calls as f64) as Box<dyn Fn(&ModelStats) -> f64>,
            ),
            (
                "Треугольники",
                Box::new(|s: &ModelStats| s.triangles as f64),
            ),
            (
                "Память текстур, МБ",
                Box::new(|s: &ModelStats| s.texture_bytes as f64 / 1048576.),
            ),
        ] {
            bar_chart(ui, title, view, value.as_ref());
            ui.add_space(10.);
        }
    }

    /// Basic: the «Compare» button at the bottom-left of the viewport.
    pub(super) fn compare_button(&mut self, context: &egui::Context, actions: &mut Actions) {
        let scene = self.scene;
        if scene.width() < 200. || scene.height() < 120. {
            self.bottom_left_rect = egui::Rect::NOTHING;
            return;
        }
        let area = egui::Area::new(egui::Id::new("compare_button"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(scene.left_bottom() + egui::vec2(10., -10.))
            .show(context, |ui| {
                ui.horizontal(|ui| {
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
                    // Owner 14.12: the lamp's switch beside «Compare», just
                    // the studio light, half again as large — a click shows
                    // or hides the lamp's icon in the viewport, a right click
                    // opens every lamp setting.
                    let lamp = match self.icons.image(Icon::StudioLight, 33.) {
                        Some(image) => egui::Button::image(image),
                        None => egui::Button::new("Лампа"),
                    }
                    .corner_radius(14.)
                    .min_size(egui::vec2(34., 34.))
                    .selected(self.lamp_icon);
                    let lamp = ui.add(lamp).hint(if self.lamp_icon {
                        "Значок лампы во вьюпорте показан · щелчок — скрыть · правый щелчок — все настройки лампы"
                    } else {
                        "Значок лампы во вьюпорте скрыт · щелчок — показать · правый щелчок — все настройки лампы"
                    });
                    if lamp.clicked() {
                        self.lamp_icon = !self.lamp_icon;
                    }
                    lamp.context_menu(|ui| {
                        ui.set_min_width(300.);
                        self.lamp_menu(ui, actions);
                    });
                    #[cfg(test)]
                    {
                        self.lamp_button_rect = lamp.rect;
                    }
                    let freeze = self.freeze_button(ui);
                    if response.hovered() || lamp.hovered() || freeze.hovered() {
                        self.pointer_on_gizmo = true;
                    }
                });
            });
        self.bottom_left_rect = area.response.rect;
    }
    /// Owner 2026-12-16: the selection freeze beside the lamp — while on,
    /// viewport clicks keep the selection, only the selected objects (or
    /// the chosen Compare model) can be hit and dragged by the gizmo.
    pub(super) fn freeze_button(&mut self, ui: &mut egui::Ui) -> egui::Response {
        let button = match self.icons.image(Icon::FreezeSelection, 33.) {
            Some(image) => egui::Button::image(image),
            None => egui::Button::new("Заморозка"),
        }
        .corner_radius(14.)
        .min_size(egui::vec2(34., 34.))
        .selected(self.selection_frozen);
        let response = ui.add(button).hint(if self.selection_frozen {
            "Выбор заморожен: другие части и модели не выбираются, выбранное тянется за гизмо · щелчок или S — снять заморозку"
        } else {
            "Заморозить выбор (S): выбранная часть или модель остаётся выбранной, остальные не выбираются щелчком — удобно тянуть гизмо над другими частями"
        });
        if response.clicked() {
            self.toggle_freeze();
        }
        #[cfg(test)]
        {
            self.freeze_button_rect = response.rect;
        }
        response
    }
    /// The freeze button and its key (S by default).
    pub fn toggle_freeze(&mut self) {
        self.selection_frozen = !self.selection_frozen;
        self.set_status(
            if self.selection_frozen {
                "Выбор заморожен · S — снять"
            } else {
                "Заморозка выбора снята"
            },
            false,
        );
    }
    /// Owner 2026-12-16: a frozen selection shows as a blue frame around
    /// the viewport (about 3–4 mm) with a blue glow fading inwards.
    pub(super) fn freeze_frame(&self, root: &egui::Ui) {
        const FRAME: f32 = 5.;
        const GLOW: f32 = 70.;
        let blue = |alpha: u8| egui::Color32::from_rgba_unmultiplied(70, 150, 255, alpha);
        let rect = self.scene;
        if !self.selection_frozen || rect.width() < 2. * GLOW || rect.height() < 2. * GLOW {
            return;
        }
        let painter = root.painter().with_clip_rect(rect);
        let inner = rect.shrink(FRAME);
        let glow = inner.shrink(GLOW);
        // Four trapezoids between the frame and the glow's inner edge:
        // opaque-ish blue outside, transparent inside.
        let mut mesh = egui::Mesh::default();
        let outer = [
            inner.left_top(),
            inner.right_top(),
            inner.right_bottom(),
            inner.left_bottom(),
        ];
        let inside = [
            glow.left_top(),
            glow.right_top(),
            glow.right_bottom(),
            glow.left_bottom(),
        ];
        for side in 0..4 {
            let next = (side + 1) % 4;
            let base = mesh.vertices.len() as u32;
            mesh.colored_vertex(outer[side], blue(70));
            mesh.colored_vertex(outer[next], blue(70));
            mesh.colored_vertex(inside[next], blue(0));
            mesh.colored_vertex(inside[side], blue(0));
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base, base + 2, base + 3);
        }
        painter.add(egui::Shape::mesh(mesh));
        painter.rect_stroke(
            rect.shrink(FRAME / 2.),
            0.,
            egui::Stroke::new(FRAME, blue(220)),
            egui::StrokeKind::Middle,
        );
    }
    /// Compare «Свободный»: the freeze alone at the bottom-left.
    pub(super) fn freeze_area(&mut self, context: &egui::Context) {
        let scene = self.scene;
        if scene.width() < 200. || scene.height() < 120. {
            self.bottom_left_rect = egui::Rect::NOTHING;
            return;
        }
        let area = egui::Area::new(egui::Id::new("compare_freeze"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(scene.left_bottom() + egui::vec2(10., -10.))
            .show(context, |ui| {
                if self.freeze_button(ui).hovered() {
                    self.pointer_on_gizmo = true;
                }
            });
        self.bottom_left_rect = area.response.rect;
    }
}

/// 1234567 → «1 234 567».
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(ch);
    }
    out
}

/// A horizontal bar per model in its slot colour, longest = largest value.
fn bar_chart(
    ui: &mut egui::Ui,
    title: &str,
    view: &View,
    value: &dyn Fn(&crate::compare::ModelStats) -> f64,
) {
    ui.label(RichText::new(title).strong());
    let values: Vec<f64> = view.stats.iter().map(value).collect();
    let largest = values.iter().copied().fold(0f64, f64::max);
    let width = ui.available_width().clamp(200., 900.);
    for (s, v) in view.stats.iter().zip(values) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 18.), egui::Sense::hover());
        let painter = ui.painter();
        let label_w = 150.;
        let name: String = s.name.chars().take(20).collect();
        painter.text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            name,
            egui::FontId::proportional(12.),
            Color32::from_rgb(210, 214, 222),
        );
        let bar_max = (rect.width() - label_w - 70.).max(10.);
        let share = if largest > 0. {
            (v / largest) as f32
        } else {
            0.
        };
        let [r, g, b] = SLOT_COLORS[s.slot % SLOTS];
        let bar = egui::Rect::from_min_size(
            egui::pos2(rect.left() + label_w, rect.top() + 3.),
            egui::vec2(
                (bar_max * share).max(if v > 0. { 2. } else { 0. }),
                rect.height() - 6.,
            ),
        );
        painter.rect_filled(bar, 3., Color32::from_rgb(r, g, b));
        let text = if v.fract() == 0. {
            thousands(v as u64)
        } else {
            format!("{v:.1}")
        };
        painter.text(
            egui::pos2(bar.right() + 6., rect.center().y),
            egui::Align2::LEFT_CENTER,
            text,
            egui::FontId::proportional(12.),
            Color32::WHITE,
        );
    }
}
