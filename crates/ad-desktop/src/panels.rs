//! Owner layout of 2026-11-21: top bar with drop-down menus (▼) without
//! nested foldable groups, a lamp switch, the right block with tabs
//! («Здоровье», «Инфо», «Rigging», «Параметры»), the scene tree under its button in
//! the viewport's top-left corner and Undo/Redo in its bottom-right corner.
use super::{Actions, HealthPage, Mode, StatusStyle, Tab, TopMenu, ViewerUi};
use crate::diagnostic_ui::triangle;
use crate::hint::Hint;
use crate::icons::Icon;
use crate::imports::PreparedAsset;
use ad_render_vulkan::lighting::{ShadingMode, ViewLighting};
use egui::{Color32, RichText};

const DOWN: egui::Vec2 = egui::vec2(0., 1.);
const UP: egui::Vec2 = egui::vec2(0., -1.);
const RIGHT: egui::Vec2 = egui::vec2(1., 0.);
const LAMP_ON: Color32 = Color32::from_rgb(255, 210, 60);
/// Side of the icons on top-bar buttons (owner 2026-11-29: twice the first
/// size) and on the right-block tabs (ADR-0068 §7).
const ICON: f32 = 40.;
const TAB_ICON: f32 = 22.;
/// Height of the top bar (room for the large icons).
pub(crate) const TOP_BAR: f32 = 60.;
/// Height of the top-bar buttons.
const TOP_BUTTON: f32 = 48.;
/// Height of the light grey tool strip under the top bar.
const STRIP_HEIGHT: f32 = 26.;
/// Colour marks of the Work-Tree (and fixed outline colours): red, orange,
/// yellow, green, cyan, blue, magenta.
pub(crate) const MARK_COLORS: [[u8; 3]; 7] = [
    [235, 64, 64],
    [245, 150, 40],
    [240, 220, 50],
    [70, 200, 90],
    [60, 200, 220],
    [70, 120, 240],
    [210, 80, 220],
];
/// Outline colours: the seven mark colours (the indices kept in view
/// settings stay valid), then bright «acid» ones (owner 2026-11-25).
pub(crate) const OUTLINE_COLORS: [[u8; 3]; 18] = [
    [235, 64, 64],
    [245, 150, 40],
    [240, 220, 50],
    [70, 200, 90],
    [60, 200, 220],
    [70, 120, 240],
    [210, 80, 220],
    [57, 255, 20],   // neon green
    [204, 255, 0],   // acid yellow-green
    [255, 255, 0],   // electric yellow
    [255, 95, 31],   // neon orange
    [255, 7, 58],    // neon red
    [255, 20, 147],  // hot pink
    [255, 0, 255],   // magenta
    [191, 0, 255],   // electric purple
    [0, 255, 255],   // electric cyan
    [0, 150, 255],   // electric blue
    [255, 255, 255], // white
];
/// View menus of the top bar, left to right (ADR-0045 amendment).
/// Owner 2026-11-29: «Освещение» lives inside «Окружение».
const VIEW_MENUS: [(TopMenu, &str, &str); 7] = [
    (TopMenu::View, "Вид", "Вид"),
    (
        TopMenu::Shading,
        "Шейдинг: Smooth, Flat, Hybrid и каркас",
        "Шейдинг",
    ),
    (TopMenu::Grid, "Сетка и помощники", "Сетка"),
    (TopMenu::Exposure, "Экспозиция и сила света", "Экспозиция"),
    (TopMenu::Scene, "Сцена", "Сцена"),
    (TopMenu::Sky, "Окружение и освещение", "Окружение"),
    (TopMenu::Model, "Модель", "Модель"),
];

/// ADR-0068 §7: the owner's icon of a top-bar menu.
fn menu_icon(menu: TopMenu) -> Option<Icon> {
    Some(match menu {
        TopMenu::Settings => Icon::Settings,
        TopMenu::View => Icon::View,
        TopMenu::Shading => Icon::Shading,
        TopMenu::Grid => Icon::Retopology,
        TopMenu::Exposure => Icon::Exposure,
        TopMenu::Scene => Icon::GridFloor,
        TopMenu::Sky => Icon::Environment,
        TopMenu::Model => Icon::Model,
    })
}

impl ViewerUi {
    pub(super) fn top_bar(
        &mut self,
        root: &mut egui::Ui,
        width: f32,
        loading: bool,
        actions: &mut Actions,
    ) {
        self.menu_buttons.clear();
        #[cfg(test)]
        {
            self.menu_rects.clear();
            self.tab_rects.clear();
            self.mode_rects.clear();
            self.page_rects.clear();
            self.lamp_handle_rects.clear();
            self.model_gizmo_rects.clear();
        }
        egui::Panel::top("tools")
            .exact_size(TOP_BAR)
            .resizable(false)
            .show(root, |ui| {
                ui.horizontal_centered(|ui| {
                    if width >= 260. {
                        // Owner 2026-11-29: the energy shield instead of «✚».
                        match self.icons.image(Icon::Shield, ICON) {
                            Some(image) => {
                                ui.add(image).hint("Asset Doctor RT-PT");
                            }
                            None => {
                                ui.label(
                                    RichText::new("✚")
                                        .size(23.)
                                        .color(Color32::from_rgb(240, 68, 78)),
                                );
                            }
                        }
                    }
                    // ADR-0075: four mode buttons need the room below 2400.
                    if width > 2400. {
                        ui.strong("ASSET DOCTOR");
                        ui.separator();
                    }
                    if self.icons.texture(Icon::Settings).is_some() {
                        self.menu_button(ui, TopMenu::Settings, "")
                            .hint("Настройки");
                    } else {
                        let _ = self.menu_button(ui, TopMenu::Settings, "Настройки");
                    }
                    ui.separator();
                    let idle = !loading && self.edit.busy.is_none();
                    // ADR-0068: nothing is saved in Compare.
                    let basic = self.compare.is_none();
                    if width >= 900. && basic {
                        let overwrite = ui
                            .add_enabled(
                                idle && self.edit.can_overwrite && self.edit.dirty,
                                self.file_button(Icon::Save, "Сохранить", width),
                            )
                            .hint("Перезаписать рабочий файл проверенной версией · Ctrl+S. Первый раз спрашивает подтверждение; если файл изменён другой программой, перезаписи не будет.");
                        #[cfg(test)]
                        {
                            self.overwrite_rect = overwrite.rect;
                        }
                        actions.save |= overwrite.clicked();
                        let save = ui
                            .add_enabled(idle && self.edit.can_save, self.file_button(Icon::Export, "Сохранить копию…", width))
                            .hint("Сохранить копию… — проверенная копия GLB в новый файл · Ctrl+Shift+S. Существующие файлы не перезаписываются; после сохранения можно сделать копию рабочим файлом.");
                        #[cfg(test)]
                        {
                            self.save_rect = save.rect;
                        }
                        actions.save_copy |= save.clicked();
                    }
                    let open = ui
                        .add(self.file_button(Icon::Import, "Открыть…", width))
                        .hint("Открыть… — GLB-модель · Ctrl+O");
                    #[cfg(test)]
                    {
                        self.open_rect = open.rect;
                    }
                    actions.open |= open.clicked();
                    // Owner 2026-12-01: «Очистить сцену» (also in «Настройки»).
                    let clear = ui
                        .add_enabled(
                            idle && self.can_clear,
                            match self.icons.image(Icon::Hide, ICON) {
                                Some(image) if width < 2300. => egui::Button::image(image)
                                    .min_size(egui::vec2(TOP_BUTTON, TOP_BUTTON)),
                                _ => self
                                    .icons
                                    .button(Icon::Hide, ICON, "Очистить сцену…".to_owned())
                                    .min_size(egui::vec2(0., TOP_BUTTON)),
                            },
                        )
                        .hint("Очистить сцену… — убрать все модели (Basic и сравнения), освободив место новым. Сначала спросит подтверждение; файлы на диске не меняются.");
                    #[cfg(test)]
                    {
                        self.clear_rect = clear.rect;
                    }
                    if clear.clicked() {
                        self.confirm_clear = true;
                    }
                    ui.separator();
                    self.mode_buttons(ui, actions);
                    if self.edit.dirty && width >= 900. && basic {
                        ui.colored_label(Color32::from_rgb(255, 190, 120), "* не сохранено")
                            .hint("Есть правки, которых нет ни в исходном файле, ни в последней проверенной копии.");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if width >= 1400. && basic {
                            let repair = ui
                                .add_enabled(
                                    !loading,
                                    match self.icons.image(Icon::Queue, ICON) {
                                        Some(image) => egui::Button::image(image)
                                            .min_size(egui::vec2(TOP_BUTTON, TOP_BUTTON)),
                                        None => egui::Button::new("Ремонт"),
                                    },
                                )
                                .hint("Ремонт: список ремонтов и их очередь во вкладке «Здоровье» → «Ремонт».");
                            #[cfg(test)]
                            {
                                self.queue_top_rect = repair.rect;
                            }
                            if repair.clicked() {
                                // Owner 14.12: opens the «Ремонт» page.
                                self.tab = Tab::Health;
                                self.health_page = HealthPage::Repair;
                                self.show_summary = true;
                            }
                        }
                        if width >= 560. {
                            // ADR-0067: below 1600 points «Шейдинг» lives at
                            // the top of «Вид» (no room for one more button).
                            self.shading_in_view = width < 1600.;
                            self.view_menus(ui, width < 2100.);
                        }
                    });
                });
            });
    }

    /// «Открыть…» / «Сохранить копию…»: icon and name; icon only below
    /// 2300 points, where the view menus and the mode buttons need the room
    /// (name on hover).
    fn file_button(&self, icon: Icon, label: &str, width: f32) -> egui::Button<'static> {
        match self.icons.image(icon, ICON) {
            Some(image) if width < 2300. => {
                egui::Button::image(image).min_size(egui::vec2(TOP_BUTTON, TOP_BUTTON))
            }
            _ => self
                .icons
                .button(icon, ICON, label.to_owned())
                .min_size(egui::vec2(0., TOP_BUTTON)),
        }
    }

    /// The view menus and the lamp switch, in the right part of the top bar:
    /// their right edge meets the viewport's right edge (last frame) when
    /// there is room, otherwise they follow «Очередь ремонтов…».
    /// `short`: narrow windows use the short names (full name on hover).
    fn view_menus(&mut self, ui: &mut egui::Ui, short: bool) {
        let free = ui.available_rect_before_wrap();
        let edge = self.scene.right() - 8.;
        if self.scene.is_positive()
            && edge < free.right()
            && edge - self.menu_group_width > free.left() + 8.
        {
            ui.add_space(free.right() - edge);
        }
        let start = ui.available_rect_before_wrap().right();
        self.amoeba_switch(ui);
        self.lamp_switch(ui);
        for (menu, label, brief) in VIEW_MENUS.into_iter().rev() {
            if menu == TopMenu::Shading && self.shading_in_view {
                continue;
            }
            if menu == TopMenu::Sky {
                self.skybox_button(ui);
            }
            // ADR-0068 §7: menus with an icon show only it (name on hover).
            if menu_icon(menu).is_some_and(|icon| self.icons.texture(icon).is_some()) {
                self.menu_button(ui, menu, "").hint(label);
                continue;
            }
            let response = self.menu_button(ui, menu, if short { brief } else { label });
            if short && brief != label {
                response.hint(label);
            }
        }
        self.menu_group_width = start - ui.available_rect_before_wrap().right();
    }

    /// «SkyBox» opens or closes the SkyBox window (and lists its folder the
    /// first time).
    fn skybox_button(&mut self, ui: &mut egui::Ui) {
        let button = match self.icons.image(Icon::Skybox, ICON) {
            Some(image) => egui::Button::image(image).selected(self.show_skybox),
            None => egui::Button::selectable(self.show_skybox, "SkyBox"),
        };
        let response = ui
            .add(button.min_size(egui::vec2(TOP_BUTTON, TOP_BUTTON)))
            .hint("Выбор панорамы-фона с превью (PNG/JPEG/HDR), поворот и качество.");
        #[cfg(test)]
        {
            self.skybox_button_rect = response.rect;
        }
        self.menu_buttons.push(response.rect);
        if response.clicked() {
            self.show_skybox = !self.show_skybox;
            self.menu = None;
            if self.show_skybox && self.skybox_library.folder.is_none() {
                let folder = self
                    .skybox_folder
                    .clone()
                    .or_else(|| {
                        self.skybox_path
                            .as_ref()
                            .and_then(|p| p.parent().map(Into::into))
                    })
                    .or_else(crate::skybox_library::default_folder);
                if let Some(folder) = folder {
                    self.skybox_library.open(folder);
                }
            }
        }
    }

    /// A top-bar button with a filled triangle that opens its menu.
    fn menu_button(&mut self, ui: &mut egui::Ui, menu: TopMenu, label: &str) -> egui::Response {
        let open = self.menu == Some(menu);
        let image = menu_icon(menu).and_then(|icon| self.icons.image(icon, ICON));
        let button = match (label.is_empty(), image) {
            (true, Some(image)) => egui::Button::image_and_text(image, "    ").selected(open),
            _ => egui::Button::selectable(open, format!("{label}      ")),
        };
        let response = ui.add(button.min_size(egui::vec2(0., TOP_BUTTON)));
        let color = ui.visuals().strong_text_color();
        triangle(
            ui.painter(),
            egui::pos2(response.rect.right() - 12., response.rect.center().y),
            4.5,
            if open { UP } else { DOWN },
            color,
        );
        #[cfg(test)]
        {
            self.menu_rects.push((menu, response.rect));
        }
        self.menu_buttons.push(response.rect);
        if response.clicked() {
            self.menu = if open { None } else { Some(menu) };
        }
        if self.menu == Some(menu) {
            self.menu_anchor = response.rect;
        }
        response
    }

    /// The amoeba: object outline on/off (Tab). Coloured like the outline
    /// (several colours for the dynamic contrast), grey when off.
    fn amoeba_switch(&mut self, ui: &mut egui::Ui) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(TOP_BUTTON, TOP_BUTTON), egui::Sense::click());
        #[cfg(test)]
        {
            self.amoeba_rect = rect;
        }
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(rect, 5., ui.visuals().widgets.hovered.weak_bg_fill);
        }
        // ADR-0068 §7: the owner's outline icon, tinted with the fixed outline
        // colour, grey when off; the painted amoeba is the fallback.
        if let Some(image) = self.icons.image(Icon::Outline, ICON) {
            let tint = match (
                self.outline_on,
                self.outline_color
                    .map(|i| OUTLINE_COLORS[i % OUTLINE_COLORS.len()]),
            ) {
                (false, _) => Color32::from_rgba_unmultiplied(150, 150, 150, 150),
                (true, Some([r, g, b])) => Color32::from_rgb(r, g, b),
                (true, None) => Color32::WHITE,
            };
            image.tint(tint).paint_at(
                ui,
                egui::Rect::from_center_size(rect.center(), egui::vec2(ICON, ICON)),
            );
        } else {
            let c = rect.center();
            let n = 28;
            let points: Vec<egui::Pos2> = (0..n)
                .map(|i| {
                    let a = i as f32 / n as f32 * std::f32::consts::TAU;
                    let r = 9. + 1.8 * (3. * a).sin() + 1.1 * (5. * a + 1.).cos();
                    c + egui::vec2(a.cos(), a.sin()) * r
                })
                .collect();
            let fixed = self
                .outline_color
                .map(|i| OUTLINE_COLORS[i % OUTLINE_COLORS.len()]);
            if self.outline_on {
                let fill = fixed.map_or(
                    Color32::from_rgba_unmultiplied(255, 255, 255, 40),
                    |[r, g, b]| Color32::from_rgba_unmultiplied(r, g, b, 70),
                );
                painter.add(egui::Shape::convex_polygon(
                    points.clone(),
                    fill,
                    egui::Stroke::NONE,
                ));
            }
            // Dashed outline: every other segment; the dynamic mode cycles colours.
            for i in (0..n).step_by(2) {
                let color = match (self.outline_on, fixed) {
                    (false, _) => ui.visuals().weak_text_color(),
                    (true, Some([r, g, b])) => Color32::from_rgb(r, g, b),
                    (true, None) => {
                        let [r, g, b] = MARK_COLORS[(i / 2) % MARK_COLORS.len()];
                        Color32::from_rgb(r, g, b)
                    }
                };
                painter.line_segment(
                    [points[i], points[(i + 1) % n]],
                    egui::Stroke::new(1.8, color),
                );
            }
        }
        let response = response.hint(if self.outline_on {
            "Контур объектов включён (Tab): пунктир — под курсором, сплошной — выбранный. Цвет — в «Настройках»."
        } else {
            "Контур объектов выключен (Tab)."
        });
        if response.clicked() {
            self.outline_on = !self.outline_on;
        }
    }

    /// Yellow lamp: the lamp shines; grey and black: it is off. Click toggles.
    fn lamp_switch(&mut self, ui: &mut egui::Ui) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(TOP_BUTTON, TOP_BUTTON), egui::Sense::click());
        #[cfg(test)]
        {
            self.lamp_switch_rect = rect;
        }
        let on = self.lighting.enabled;
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(rect, 5., ui.visuals().widgets.hovered.weak_bg_fill);
        }
        if let Some(image) = self.icons.image(Icon::Sun, ICON) {
            // ADR-0068 §7: the owner's lamp; dimmed and grey when off.
            let tint = if on {
                Color32::WHITE
            } else {
                Color32::from_rgba_unmultiplied(150, 150, 150, 150)
            };
            image.tint(tint).paint_at(
                ui,
                egui::Rect::from_center_size(rect.center(), egui::vec2(ICON, ICON)),
            );
        } else {
            let c = rect.center() - egui::vec2(0., 3.);
            if on {
                for i in 0..8 {
                    let a = i as f32 * std::f32::consts::FRAC_PI_4 - std::f32::consts::FRAC_PI_2;
                    if a.sin() > 0.5 {
                        continue; // no rays over the base
                    }
                    let v = egui::vec2(a.cos(), a.sin());
                    painter
                        .line_segment([c + v * 9., c + v * 12.], egui::Stroke::new(1.5, LAMP_ON));
                }
                painter.circle_filled(c, 7., LAMP_ON);
                painter.circle_stroke(
                    c,
                    7.,
                    egui::Stroke::new(1., Color32::from_rgb(150, 110, 20)),
                );
            } else {
                painter.circle_filled(c, 7., Color32::from_rgb(24, 24, 26));
                painter.circle_stroke(
                    c,
                    7.,
                    egui::Stroke::new(1.5, Color32::from_rgb(225, 225, 225)),
                );
            }
            let base = egui::Rect::from_min_max(c + egui::vec2(-3.5, 6.), c + egui::vec2(3.5, 11.));
            painter.rect_filled(base, 1., Color32::from_rgb(200, 200, 205));
            painter.line_segment(
                [base.left_center(), base.right_center()],
                egui::Stroke::new(1., Color32::from_rgb(90, 90, 95)),
            );
        }
        let response = response.hint(if on {
            "Лампа включена. Нажмите, чтобы выключить (останутся заполнение и свет окружения)."
        } else {
            "Лампа выключена. Нажмите, чтобы включить."
        });
        if response.clicked() {
            self.lighting.enabled = !on;
        }
    }

    /// The open menu under its button. A press outside it (and outside its
    /// own pop-ups such as colour pickers) or Esc closes it.
    pub(super) fn menu_popup(
        &mut self,
        context: &egui::Context,
        height: f32,
        asset: Option<&PreparedAsset>,
        actions: &mut Actions,
    ) {
        let Some(menu) = self.menu else {
            return;
        };
        if context.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.menu = None;
            return;
        }
        // One area per menu, sized by its own content every frame: no size
        // remembered from another menu and no inner scrolling.
        let _ = height;
        let area = egui::Area::new(egui::Id::new(("top_menu", menu)))
            .order(egui::Order::Foreground)
            .constrain(true)
            .fixed_pos(self.menu_anchor.left_bottom() + egui::vec2(0., 6.))
            .show(context, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(10.)
                    .show(ui, |ui| {
                        ui.set_width(350.);
                        match menu {
                            TopMenu::Settings => self.settings_menu(ui, actions),
                            TopMenu::View => self.view_menu(ui),
                            TopMenu::Shading => self.shading_menu(ui),
                            TopMenu::Grid => self.grid_menu(ui),
                            TopMenu::Exposure => self.exposure_menu(ui),
                            TopMenu::Scene => self.scene_menu(ui),
                            TopMenu::Sky => {
                                self.sky_menu(ui);
                                ui.separator();
                                self.light_menu(ui);
                            }
                            TopMenu::Model => self.model_menu(ui, asset, actions),
                        }
                    });
            });
        let rect = area.response.rect;
        let press = context.input(|i| {
            i.pointer
                .any_pressed()
                .then(|| i.pointer.interact_pos())
                .flatten()
        });
        if let Some(pos) = press
            && !rect.contains(pos)
            && !self.menu_buttons.iter().any(|r| r.contains(pos))
            && !context.layer_id_at(pos).is_some_and(|layer| {
                matches!(layer.order, egui::Order::Foreground | egui::Order::Tooltip)
            })
        {
            self.menu = None;
        }
    }

    /// A plain (not foldable) group title inside a menu.
    fn heading(ui: &mut egui::Ui, title: &str) {
        ui.add_space(4.);
        ui.label(RichText::new(title).strong().size(14.5));
    }
    /// Owner 2026-12-16: «Размер» — the selected part, or the whole model
    /// when nothing is selected (as the gizmo), by a slider (the gizmo's centre square sizes by the wheel). Dragging
    /// previews; releasing is one edit.
    fn scale_params(&mut self, ui: &mut egui::Ui, asset: &PreparedAsset, actions: &mut Actions) {
        use ad_document::Placement;
        self.icon_heading(ui, crate::icons::Icon::UniformScale, "Размер");
        // The gizmo follows the selection: a selected part, else the model.
        let part = self.object_gizmo.is_some();
        let document = asset.document();
        let target = match self.object_gizmo {
            Some(node) => format!(
                "Часть «{}»",
                document
                    .nodes()
                    .get(node.0)
                    .map_or("?", |n| n.name.as_str())
            ),
            None => "Вся модель".to_owned(),
        };
        // The model shows its scale from the imported size; a part, the
        // factor from its size now (back to 1 after each edit).
        let base = if part { 1. } else { self.placement.scale };
        let range = if part {
            0.1..=10.
        } else {
            Placement::MIN_SCALE.max(0.01)..=Placement::MAX_SCALE.min(100.)
        };
        let mut shown = base * self.scale_draft.unwrap_or(1.);
        let response = ui
            .add(
                egui::Slider::new(&mut shown, range)
                    .logarithmic(true)
                    .max_decimals(3)
                    .text(if part { "× от текущего" } else { "× от исходного" }),
            )
            .hint(format!("{target}: тяните — предпросмотр, отпускание — одна правка (Ctrl+Z отменит). Колёсико над квадратом в центре гизмо — шаг 10 %."));
        if response.changed() && shown.is_finite() && base > 0. {
            let factor = shown / base;
            self.scale_draft = Some(factor);
            actions.scale_preview = Some(factor);
        }
        if (response.drag_stopped() || (response.changed() && !response.dragged()))
            && self.scale_draft.take().is_some()
        {
            actions.model_drag_end = true;
        }
        ui.horizontal(|ui| {
            ui.weak(&target);
            if part
                && ui
                    .add_enabled(
                        !self.selection_frozen,
                        egui::Button::new("Вся модель").small(),
                    )
                    .hint(
                        "Снять выбор: ползунок и гизмо — для всей модели (не при заморозке выбора)",
                    )
                    .clicked()
            {
                self.tree.select_only(None);
                self.scale_draft = None;
            }
        });
    }
    /// [`Self::heading`] with an icon before the title (owner 2026-12-16:
    /// icons where they help to find a section).
    fn icon_heading(&self, ui: &mut egui::Ui, icon: crate::icons::Icon, title: &str) {
        ui.add_space(4.);
        ui.horizontal(|ui| {
            if let Some(image) = self.icons.image(icon, 20.) {
                ui.add(image);
            }
            ui.label(RichText::new(title).strong().size(14.5));
        });
    }

    /// Owner 2026-12-01: «Очистить сцену?» — the models leave the scene
    /// only after «Очистить»; unsaved Basic edits are asked about next.
    pub(super) fn clear_dialog(&mut self, context: &egui::Context, actions: &mut Actions) {
        if !self.confirm_clear {
            return;
        }
        egui::Window::new("Очистить сцену?")
            .id(egui::Id::new("clear_scene"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .default_width(380.)
            .show(context, |ui| {
                ui.label("Все модели уйдут из сцены: модель Basic и все модели сравнения. Место освободится для новых.");
                ui.weak("Файлы на диске не меняются. Если у модели Basic есть несохранённые правки, программа спросит, что с ними делать.");
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    let clear = crate::accent::decision(ui, crate::accent::Decision::Confirm, true, "Очистить");
                    #[cfg(test)]
                    {
                        self.clear_confirm_rect = clear.rect;
                    }
                    if clear.clicked() {
                        actions.clear_scene = true;
                        self.confirm_clear = false;
                    }
                    if crate::accent::decision(ui, crate::accent::Decision::Cancel, true, "Отмена").clicked() {
                        self.confirm_clear = false;
                    }
                });
            });
    }

    /// Owner 2026-12-09: the status line and notifications at the top of
    /// the viewport (right of «Work-Tree» in Basic, under the slots in
    /// Compare) in a rounded, contrasting frame: loading or edit progress
    /// with its cancel button, the status (warnings in orange), an error on
    /// a second line, the renderer and the log button at the right end.
    /// Its backing, opacity, colour and font size are set in «Настройки».
    pub(super) fn status_line(
        &mut self,
        context: &egui::Context,
        basic: bool,
        loading: bool,
        width: f32,
        actions: &mut Actions,
    ) {
        let style = self.status_style;
        let left = if basic && self.strip_rect.is_positive() {
            self.strip_rect.right() + 10.
        } else if basic {
            self.scene.left() + 124.
        } else {
            self.scene.left() + 10.
        };
        let right = self.scene.right() - 10.;
        let top = if basic {
            TOP_BAR + 2.
        } else {
            self.scene.top() + 6.
        };
        if right - left < 120. {
            self.status_rect = egui::Rect::NOTHING;
            return;
        }
        let font = style.font_size;
        let line = (font * 1.45).max(22.);
        let [r, g, b] = style.color;
        let fill = if style.backing {
            Color32::from_rgba_unmultiplied(r, g, b, (style.opacity * 255.).round() as u8)
        } else {
            Color32::TRANSPARENT
        };
        let ink = Color32::from_rgb(238, 240, 246);
        let area = egui::Area::new(egui::Id::new("status_line"))
            .order(egui::Order::Middle)
            .fixed_pos(egui::pos2(left, top))
            .interactable(true)
            .show(context, |ui| {
                egui::Frame::new()
                    .fill(fill)
                    .stroke(egui::Stroke::new(
                        1.5,
                        Color32::from_rgba_unmultiplied(236, 238, 244, 230),
                    ))
                    .corner_radius(10.)
                    .inner_margin(egui::Margin::symmetric(10, 3))
                    .show(ui, |ui| {
                        ui.set_width(right - left - 20.);
                        ui.style_mut().override_font_id = Some(egui::FontId::proportional(font));
                        if let Some(error) = &self.error {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(error).color(Color32::from_rgb(255, 173, 173)),
                                )
                                .truncate(),
                            )
                            .hint(error);
                        }
                        ui.horizontal(|ui| {
                            ui.set_min_height(line);
                            if loading {
                                ui.spinner();
                                if width >= 430. {
                                    ui.label(RichText::new("Загрузка GLB…").color(ink));
                                }
                                actions.cancel |= ui
                                    .button(if width >= 430. {
                                        "Отменить · Esc"
                                    } else {
                                        "Отменить"
                                    })
                                    .hint("Отменить загрузку · Esc")
                                    .clicked();
                            } else if let Some(busy) = &self.edit.busy {
                                ui.spinner();
                                if width >= 430. {
                                    ui.label(RichText::new(busy).color(ink));
                                }
                                actions.cancel_edit |= ui
                                    .button("Отменить подготовку")
                                    .hint("Модель не изменится · Esc")
                                    .clicked();
                            }
                            // The log button and the renderer at the right
                            // end; the status takes what is left.
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    self.bug_button(ui);
                                    // ADR-0085: the connected agent and the
                                    // owner's way to end its connection.
                                    if let Some(name) = self.agent_client.clone() {
                                        if ui
                                            .button("Отключить")
                                            .hint("Разорвать соединение агента; канал остаётся открытым, агент может подключиться снова")
                                            .clicked()
                                        {
                                            actions.agent_disconnect = true;
                                        }
                                        ui.label(
                                            RichText::new(format!("Агент: {name}"))
                                                .color(Color32::from_rgb(150, 210, 255)),
                                        )
                                        .hint("К AD подключён агент через канал агентов (ADR-0085)");
                                        if let Some(image) = self
                                            .icons
                                            .image(crate::icons::Icon::Agents, 18.)
                                        {
                                            ui.add(image);
                                        }
                                        ui.separator();
                                    }
                                    if ui.available_width() > 520. {
                                        ui.label(
                                            RichText::new("Vulkan · геометрия и базовые цвета")
                                                .color(Color32::from_rgb(170, 176, 190)),
                                        );
                                        ui.separator();
                                    }
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            if !loading && self.edit.busy.is_none() {
                                                let color = if self.status_warning {
                                                    Color32::from_rgb(255, 190, 120)
                                                } else {
                                                    ink
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&self.status).color(color),
                                                    )
                                                    .truncate(),
                                                )
                                                .hint(&self.status);
                                            }
                                        },
                                    );
                                },
                            );
                        });
                    });
            });
        self.status_rect = area.response.rect;
    }

    /// Owner 2026-12-09: «Строка состояния» in «Настройки».
    fn status_settings(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Строка состояния");
        let style = &mut self.status_style;
        ui.checkbox(&mut style.backing, "Подложка").hint(
            "Залитый фон под строкой состояния и уведомлениями; без неё видна только рамка и текст",
        );
        ui.add_enabled_ui(style.backing, |ui| {
            let mut percent = (style.opacity * 100.).round();
            if ui
                .add(
                    egui::Slider::new(&mut percent, 0.0..=100.0)
                        .suffix(" %")
                        .text("непрозрачность"),
                )
                .changed()
            {
                style.opacity = percent / 100.;
            }
            ui.horizontal(|ui| {
                ui.label("Цвет подложки");
                ui.color_edit_button_srgb(&mut style.color);
            });
        });
        ui.add(
            egui::Slider::new(
                &mut style.font_size,
                StatusStyle::FONT_MIN..=StatusStyle::FONT_MAX,
            )
            .suffix(" pt")
            .text("размер шрифта"),
        );
        if ui.button("По умолчанию").clicked() {
            *style = StatusStyle::default();
        }
    }

    fn settings_menu(&mut self, ui: &mut egui::Ui, actions: &mut Actions) {
        Self::heading(ui, "Сцена");
        if ui
            .add_enabled(self.can_clear, egui::Button::new("Очистить сцену…"))
            .hint("Убрать все модели (Basic и сравнения), освободив место новым; сначала подтверждение.")
            .clicked()
        {
            self.confirm_clear = true;
            self.menu = None;
        }
        ui.separator();
        self.status_settings(ui);
        ui.separator();
        Self::heading(ui, "Управление");
        ui.weak("Клавиши и кнопки мыши, включая боковые: переназначение, конфликты, сброс.");
        if ui.button("Клавиши и мышь…").clicked() {
            self.show_controls = true;
            self.menu = None;
        }
        ui.separator();
        Self::heading(ui, "Контур объектов");
        self.outline_controls(ui);
        ui.separator();
        Self::heading(ui, "Справка");
        if ui
            .button("Справка…")
            .hint("Клавиши, мышь и что где находится · H")
            .clicked()
        {
            self.help = true;
            self.menu = None;
        }
        ui.separator();
        Self::heading(ui, "Окно");
        ui.horizontal(|ui| {
            use super::WindowMode as W;
            ui.selectable_value(&mut self.window_mode, W::Normal, "Окно")
                .hint("Обычное окно");
            ui.selectable_value(&mut self.window_mode, W::Fullscreen, "Полный экран")
                .hint("Без рамки поверх всего · F11 — переключить, Esc — вернуть окно");
        });
        ui.checkbox(&mut self.frameless, "Окно без рамки и заголовка (F1)")
            .hint("Убирает рамку и верхнюю полосу с кнопками свернуть/развернуть/закрыть; F1 — вернуть.");
        self.ui_scale_controls(ui);
        ui.separator();
        self.graphics_settings(ui, actions);
        ui.separator();
        self.agent_settings(ui);
        ui.separator();
        Self::heading(ui, "Анимация");
        ui.checkbox(
            &mut self.autoplay,
            "Запускать первый клип при открытии модели",
        )
        .hint("Модель с анимацией сразу проигрывает свой первый клип; Пробел — пауза.");
        ui.separator();
        Self::heading(ui, "Обновления");
        self.update_settings(ui, actions);
        ui.separator();
        let exit = ui
            .button("Выход")
            .hint("Закрыть программу; о несохранённых правках будет вопрос");
        #[cfg(test)]
        {
            self.exit_rect = exit.rect;
        }
        if exit.clicked() {
            actions.exit = true;
            self.menu = None;
        }
    }

    /// ADR-0085: «Агенты» — the channel and what agents may do.
    fn agent_settings(&mut self, ui: &mut egui::Ui) {
        // Folded: one line in the menu until opened.
        let title = match (&self.agent_client, self.agents.channel) {
            (Some(name), _) => format!("Агенты · подключён {name}"),
            (None, true) => "Агенты · канал открыт".to_owned(),
            (None, false) => "Агенты · выключено".to_owned(),
        };
        egui::CollapsingHeader::new(RichText::new(title).strong())
            .id_salt("agent_settings")
            .default_open(false)
            .show(ui, |ui| {
                ui.weak("Агенты (Диагност через ConHub) работают инструментами AD. Только этот компьютер и ваша учётная запись Windows; сохранение поверх файла — только ваше «Сохранить».");
                ui.checkbox(&mut self.agents.channel, "Канал агентов")
                    .hint("Открывает канал (именованный pipe) для агентов. Выключено — канала нет вовсе. Включено — агент может читать модель, находки, карточки и историю.");
                ui.add_enabled_ui(self.agents.channel, |ui| {
                    ui.checkbox(&mut self.agents.scan, "Сканирование")
                        .hint("Агент может запускать сканирование «Баланс», «Глубокий», «Полный» в фоне; модель не меняется.");
                    ui.checkbox(&mut self.agents.edit, "Правки")
                        .hint("Агент может делать предпросмотр, ремонт тем же путём, что «Применить» (одна запись Undo на шаг, в истории — имя агента), Undo/Redo и очередь ремонтов. Сохранение в файл — только ваше.");
                    ui.checkbox(&mut self.agents.handoff, "Передача Хирургу")
                        .hint("Агент может передать то, что AD не исправит, Хирургу в Blender: папка в данных AD с карточками, снимками, копией модели и описанием. Ваш файл не меняется.");
                });
                if !self.agent_note.is_empty() {
                    ui.weak(&self.agent_note);
                }
            });
    }

    /// ADR-0076 P9.1: «Графика» — the video card (next start), vertical
    /// sync (at once); the settings folder and resetting the view settings.
    fn graphics_settings(&mut self, ui: &mut egui::Ui, actions: &mut Actions) {
        use ad_render_vulkan::presentation::CardChoice;
        Self::heading(ui, "Графика");
        let label = |card: &CardChoice| match card {
            CardChoice::Discrete => "Дискретная (по умолчанию)".to_owned(),
            CardChoice::Integrated => "Встроенная".to_owned(),
            CardChoice::Named(name) => name.clone(),
        };
        let before = self.card.clone();
        ui.horizontal(|ui| {
            ui.label("Видеокарта");
            egui::ComboBox::from_id_salt("graphics_card")
                .selected_text(label(&self.card))
                .width(240.)
                .show_ui(ui, |ui| {
                    for choice in [CardChoice::Discrete, CardChoice::Integrated]
                        .into_iter()
                        .chain(self.cards.iter().cloned().map(CardChoice::Named))
                    {
                        let text = label(&choice);
                        ui.selectable_value(&mut self.card, choice, text);
                    }
                })
                .response
                .hint("Какую видеокарту открыть: применится при следующем запуске программы.");
        });
        if !self.card_in_use.is_empty() {
            ui.weak(format!("Сейчас: {}", self.card_in_use));
        }
        if self.card != before {
            self.set_status("Видеокарта сменится при следующем запуске программы", false);
        }
        ui.checkbox(&mut self.vsync, "Вертикальная синхронизация")
            .hint("Кадры в такт с монитором, без разрывов. Выключено — кадры без ожидания (если видеокарта умеет MAILBOX; иначе синхронизация остаётся).");
        ui.horizontal(|ui| {
            if ui
                .button("Папка настроек")
                .hint("Открыть папку, где лежат настройки вида и клавиш")
                .clicked()
            {
                actions.open_settings_folder = true;
                self.menu = None;
            }
            if ui
                .button("Сбросить настройки вида…")
                .hint("Вернуть настройки вида, окна и графики к значениям по умолчанию; клавиши сбрасываются в «Клавиши и мышь…». Сначала подтверждение.")
                .clicked()
            {
                self.confirm_reset_view = true;
                self.menu = None;
            }
        });
    }

    /// ADR-0076 P9.2 / P9.3: at start — the previous run did not exit
    /// (with its crash report or without one) and unsaved edits it left.
    pub(super) fn previous_crash_window(&mut self, context: &egui::Context, actions: &mut Actions) {
        if self.previous_crash.is_none() && self.recovery.is_none() {
            return;
        }
        let report = self.previous_crash.clone().flatten();
        let title = if self.previous_crash.is_some() {
            "Прошлый запуск завершился сбоем"
        } else {
            "Несохранённые правки"
        };
        egui::Window::new(title)
            .id(egui::Id::new("previous_crash"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0., 0.))
            .show(context, |ui| {
                if self.previous_crash.is_some() {
                    match &report {
                        Some(path) => {
                            ui.label("Программа завершилась с ошибкой. Отчёт о сбое сохранён: что случилось, где и последние строки журнала.");
                            ui.weak(path.display().to_string());
                        }
                        None => {
                            ui.label("Программа закрылась не сама: её остановили, отключилось питание или сбой случился в видеодрайвере. Отчёта нет.");
                        }
                    }
                    ui.weak("Исходные файлы моделей не меняются, пока вы их не сохраните.");
                }
                if let Some(offer) = self.recovery.clone() {
                    ui.separator();
                    ui.strong(format!("Есть несохранённые правки: «{}»", offer.name));
                    if let Some(source) = &offer.source {
                        ui.weak(format!("Файл: {source}"));
                    }
                    ui.weak(format!("Автосохранено {} · ревизия {}", offer.saved, offer.revision));
                    ui.label("«Восстановить» откроет модель с этими правками как несохранённую (исходный файл не меняется; сохраните её через «Сохранить копию…»). «Удалить» сотрёт автосохранение.");
                    ui.horizontal(|ui| {
                        let recover = crate::accent::decision(ui, crate::accent::Decision::Confirm, true, "Восстановить");
                        let discard = crate::accent::decision(ui, crate::accent::Decision::Cancel, true, "Удалить");
                        #[cfg(test)]
                        {
                            self.recover_rect = recover.rect;
                            self.discard_recovery_rect = discard.rect;
                        }
                        actions.recover |= recover.clicked();
                        actions.discard_recovery |= discard.clicked();
                    });
                    ui.separator();
                }
                ui.horizontal(|ui| {
                    if let Some(path) = &report
                        && ui.button("Открыть отчёт").clicked()
                    {
                        actions.open_path = Some(path.clone());
                    }
                    if self.previous_crash.is_some() && ui.button("Папка журналов").clicked() {
                        actions.open_path = crate::log::default_folder();
                    }
                    let close = ui
                        .button("Закрыть")
                        .hint("Закрыть окно; автосохранение останется и будет предложено при следующем запуске");
                    #[cfg(test)]
                    {
                        self.crash_close_rect = close.rect;
                    }
                    if close.clicked() {
                        self.previous_crash = None;
                        self.recovery = None;
                    }
                });
            });
    }

    /// ADR-0076 P9.1: «Сбросить настройки вида?».
    pub(super) fn reset_view_question(&mut self, context: &egui::Context, actions: &mut Actions) {
        if !self.confirm_reset_view {
            return;
        }
        egui::Window::new("Сбросить настройки вида?")
            .id(egui::Id::new("reset_view_settings"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0., 0.))
            .show(context, |ui| {
                ui.label("Свет, пол, небо, затенение, панели, окно, графика и строка состояния вернутся к значениям по умолчанию. Модель и правки не меняются; клавиши остаются.");
                ui.horizontal(|ui| {
                    let reset = crate::accent::decision(ui, crate::accent::Decision::Confirm, true, "Сбросить");
                    #[cfg(test)]
                    {
                        self.reset_view_rect = reset.rect;
                    }
                    if reset.clicked() {
                        actions.reset_view_settings = true;
                        self.confirm_reset_view = false;
                    }
                    if crate::accent::decision(ui, crate::accent::Decision::Cancel, true, "Отмена").clicked() {
                        self.confirm_reset_view = false;
                    }
                });
            });
    }

    /// Interface scale 75–200 % (text, buttons, panels; not the 3D view):
    /// a slider in 5 % steps (the mouse wheel too) and «100 %».
    pub(super) fn ui_scale_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let mut percent = (self.ui_scale * 100.).round();
            let response = ui
                .add(
                    egui::Slider::new(&mut percent, 75.0..=200.0)
                        .step_by(5.)
                        .suffix(" %")
                        .text("Масштаб интерфейса"),
                )
                .hint("Размер текста, кнопок и панелей · колёсико — шаг 5 %");
            crate::accent::wheel_value(ui, &response, &mut percent, 5., 75.0..=200.0);
            if ui
                .add_enabled(percent != 100., egui::Button::new("100 %"))
                .clicked()
            {
                percent = 100.;
            }
            self.ui_scale = percent / 100.;
        });
    }

    /// Outline switch, width and colour («Настройки» and the right-click
    /// menu): dynamic contrast or one of OUTLINE_COLORS.
    pub(super) fn outline_controls(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.outline_on, "Показывать контур (Tab)");
        let width = ui
            .add(
                egui::Slider::new(&mut self.outline_width, ad_render_vulkan::outline::WIDTHS)
                    .step_by(1.)
                    .suffix(" px")
                    .text("Толщина"),
            )
            .hint("Толщина линии контура в пикселях экрана: 1–32 · колёсико — шаг 1.");
        crate::accent::wheel_value(
            ui,
            &width,
            &mut self.outline_width,
            1.,
            ad_render_vulkan::outline::WIDTHS,
        );
        ui.radio_value(&mut self.outline_color, None, "Динамический контраст")
            .hint("Линия инвертирует то, что под ней: видна на любом фоне.");
        ui.label("Цвет:");
        for row in OUTLINE_COLORS.chunks(9).enumerate() {
            ui.horizontal(|ui| {
                for (k, [r, g, b]) in row.1.iter().copied().enumerate() {
                    let i = row.0 * 9 + k;
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(22., 22.), egui::Sense::click());
                    ui.painter()
                        .rect_filled(rect.shrink(1.), 3., Color32::from_rgb(r, g, b));
                    if self.outline_color == Some(i) {
                        ui.painter().rect_stroke(
                            rect,
                            3.,
                            egui::Stroke::new(2., ui.visuals().strong_text_color()),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if response.clicked() {
                        self.outline_color = Some(i);
                    }
                }
            });
        }
    }

    /// ADR-0067: how the surface is shaded, and the wireframe (W).
    fn shading_menu(&mut self, ui: &mut egui::Ui) {
        use ad_render_vulkan::lighting::SurfaceShading;
        ui.strong("Шейдинг поверхности");
        for (surface, hint) in [
            (
                SurfaceShading::Smooth,
                "Нормали вершин из файла: плавные поверхности, жёсткие рёбра — там, где их задал автор.",
            ),
            (
                SurfaceShading::Flat,
                "Каждый треугольник освещён своей нормалью: видна топология и грани.",
            ),
            (
                SurfaceShading::Hybrid,
                "Гладко, где нормаль вершины близка к грани (до 25°), плоско на острых рёбрах (больше 45°).",
            ),
        ] {
            ui.radio_value(&mut self.surface, surface, surface.label())
                .hint(hint);
        }
        ui.weak("Только вид: файл не меняется.");
        ui.separator();
        let wire = self
            .bindings
            .describe(crate::input::Action::ToggleWireframe);
        ui.checkbox(
            &mut self.wireframe,
            format!("Каркас (топологическая сетка) · {wire}"),
        )
        .hint("Рёбра треугольников поверх модели.");
    }

    fn view_menu(&mut self, ui: &mut egui::Ui) {
        if self.shading_in_view {
            self.shading_menu(ui);
            ui.separator();
        }
        egui::ComboBox::from_id_salt("shading_mode")
            .selected_text(match self.lighting.mode {
                ShadingMode::BaseColor => "Базовый вид",
                ShadingMode::DirectPbr => "PBR · направленный свет",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut self.lighting.mode,
                    ShadingMode::BaseColor,
                    "Базовый вид",
                );
                ui.selectable_value(
                    &mut self.lighting.mode,
                    ShadingMode::DirectPbr,
                    "PBR · направленный свет",
                );
            });
        let channel = egui::ComboBox::from_label("Канал")
            .selected_text(self.channel.label())
            .show_ui(ui, |ui| {
                for channel in ad_render_vulkan::lighting::Channel::ALL {
                    ui.selectable_value(&mut self.channel, channel, channel.label());
                }
            })
            .response
            .hint("Что показывать на модели: обычное освещение или один канал данных (нормали, UV, карты материала). Только вид · колёсико — соседний.");
        let all = ad_render_vulkan::lighting::Channel::ALL;
        let at = all.iter().position(|c| *c == self.channel).unwrap_or(0);
        self.channel = all[crate::accent::wheel_choice(ui, &channel, at, all.len())];
        ui.checkbox(&mut self.textures, "Базовые текстуры")
            .hint("Включить выборку встроенных PNG/JPEG. Исходные материалы не изменяются.");
        let pbr = self.lighting.mode == ShadingMode::DirectPbr;
        if !pbr {
            ui.weak("Карты материала действуют в режиме PBR.");
        }
        ui.add_enabled_ui(pbr, |ui| {
            let _maps = ui.checkbox(&mut self.mr_maps, "Карты металла/шероховатости").hint("Включить карты параметров материала. Не зависит от переключателя базовых текстур; исходник не изменяется.");
            #[cfg(test)]
            {
                self.mr_maps_rect = _maps.rect;
            }
            let _normal = ui.checkbox(&mut self.normal_maps, "Карты нормалей").hint("Детали поверхности из линейной RGB-карты. Источник и геометрия не изменяются.");
            #[cfg(test)]
            {
                self.normal_maps_rect = _normal.rect;
            }
            let _ao = ui.checkbox(&mut self.ao_maps, "Окклюзия · AO").hint("Затемнение заполняющего света из карты материала. Направленный свет не меняется.");
            #[cfg(test)]
            {
                self.ao_maps_rect = _ao.rect;
            }
            let _emission = ui.checkbox(&mut self.emission, "Свечение").hint("Собственный цвет поверхности из материала и карты. Без ореола и освещения соседних объектов.");
            #[cfg(test)]
            {
                self.emission_rect = _emission.rect;
            }
        });
    }

    fn grid_menu(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled(
            self.wireframe_supported,
            egui::Checkbox::new(&mut self.wireframe, "Топологическая сетка (каркас)"),
        )
        .hint("Рёбра треугольников поверх модели.")
        .disabled_hint("Видеокарта не поддерживает отрисовку линиями (fillModeNonSolid).");
        ui.checkbox(&mut self.show_axes, "Оси").hint("Мировые оси из начала координат: X красная, Y зелёная, Z синяя; отрицательные половины тусклее.");
        ui.checkbox(&mut self.show_bounds, "Габариты").hint("Ограничивающий бокс модели и её размеры (ширина x высота x глубина, в единицах файла).");
        ui.checkbox(&mut self.skeleton_on, "Скелет").hint("Кости и суставы скина поверх модели — в режимах Rig и Animation. Клик по суставу выбирает его.");
    }

    fn light_menu(&mut self, ui: &mut egui::Ui) {
        let pbr = self.lighting.mode == ShadingMode::DirectPbr;
        Self::heading(ui, "Тени");
        ui.checkbox(&mut self.shadows, "Тени").hint(
            "Тень от лампы на модели и на полу. Только вид; при выключенной лампе теней нет.",
        );
        let strength = ui.add_enabled(
            self.shadows,
            egui::Slider::new(&mut self.shadow_strength, 0.0..=1.0).text("Сила тени"),
        );
        crate::accent::wheel_value(ui, &strength, &mut self.shadow_strength, 0.05, 0.0..=1.0);
        ui.separator();
        Self::heading(ui, "Свет окружения");
        if !pbr {
            ui.weak("Действует в режиме PBR (меню «Вид»).");
        }
        ui.add_enabled_ui(pbr, |ui| {
            ui.checkbox(&mut self.environment_light, "Свет окружения").hint("С показанной панорамой (скайбокс PNG/JPEG или HDR) модель освещается ею целиком: рассеянный свет и отражения с учётом шероховатости (IBL). Без панорамы — приближение цветами выбранного окружения (небо сверху, земля снизу).");
            let range = 0.0..=ad_render_vulkan::sky::EnvironmentLight::MAX_STRENGTH;
            let strength = ui.add_enabled(self.environment_light, egui::Slider::new(&mut self.environment_strength, range.clone()).text("Сила"));
            crate::accent::wheel_value(ui, &strength, &mut self.environment_strength, 0.1, range);
        });
        ui.separator();
        let reset = ui
            .button("Сбросить освещение")
            .hint("Лампа, экспозиция, основной свет и заполнение — по умолчанию, режим PBR.");
        #[cfg(test)]
        {
            self.reset_lighting_rect = reset.rect;
        }
        if reset.clicked() {
            self.lighting = ViewLighting {
                mode: ShadingMode::DirectPbr,
                ..Default::default()
            };
        }
    }

    pub(super) fn lamp_menu(&mut self, ui: &mut egui::Ui, actions: &mut Actions) {
        ui.checkbox(&mut self.lighting.enabled, "Лампа включена")
            .hint("Выключенная лампа не светит; остаются заполнение и свет окружения.");
        let kelvin = ui
            .add(egui::Slider::new(&mut self.lamp_kelvin, 1500.0..=10000.0).text("Температура, K"))
            .hint("Цветовая температура лампы: меньше — теплее, больше — холоднее · колёсико — шаг 100 K.");
        if kelvin.changed()
            | crate::accent::wheel_value(ui, &kelvin, &mut self.lamp_kelvin, 100., 1500.0..=10000.0)
        {
            self.lighting.color = crate::lamp::kelvin_to_rgb(self.lamp_kelvin);
        }
        ui.horizontal(|ui| {
            ui.label("Цвет лампы");
            ui.color_edit_button_rgb(&mut self.lighting.color);
            ui.checkbox(&mut self.lamp_icon, "Значок лампы").hint("Значок лампы во вьюпорте: тяните его или его стрелки, чтобы повернуть свет; правая кнопка — меню.");
        });
        let distance = ui.add(
            egui::Slider::new(&mut self.lighting.distance, ad_render_vulkan::lighting::LAMP_DISTANCES)
                .text("Расстояние"),
        )
        .hint("Расстояние от центра модели в её размерах (радиусах). Ближе — ярче и с более резким перепадом света; тень расходится от лампы. 2,5 — как прежняя лампа.");
        crate::accent::wheel_value(
            ui,
            &distance,
            &mut self.lighting.distance,
            0.1,
            ad_render_vulkan::lighting::LAMP_DISTANCES,
        );
        let (mut azimuth, mut elevation) = crate::lamp::angles(self.lighting.direction);
        let turn = ui.add(egui::Slider::new(&mut azimuth, -180.0..=180.0).text("Азимут"));
        let turned = turn.changed()
            | crate::accent::wheel_value(ui, &turn, &mut azimuth, 5., -180.0..=180.0);
        let heights = -crate::lamp::MAX_ELEVATION..=crate::lamp::MAX_ELEVATION;
        let raise = ui.add(egui::Slider::new(&mut elevation, heights.clone()).text("Высота"));
        let raised =
            raise.changed() | crate::accent::wheel_value(ui, &raise, &mut elevation, 5., heights);
        if turned || raised {
            self.lighting.direction = crate::lamp::from_angles(azimuth, elevation);
        }
        ui.horizontal(|ui| {
            if ui.button("Сбросить положение").clicked() {
                self.lighting.direction = ad_render_vulkan::lighting::DEFAULT_LAMP_DIRECTION;
            }
            if ui.button("Свет сверху").clicked() {
                self.lighting.direction =
                    crate::lamp::from_angles(azimuth, crate::lamp::MAX_ELEVATION);
            }
            actions.lamp_from_camera |= ui.button("От камеры").clicked();
        });
    }

    fn exposure_menu(&mut self, ui: &mut egui::Ui) {
        let pbr = self.lighting.mode == ShadingMode::DirectPbr;
        if !pbr {
            ui.weak("Действует в режиме PBR (меню «Вид»).");
        }
        ui.add_enabled_ui(pbr, |ui| {
            egui::ComboBox::from_label("Пресет света").selected_text("Выбрать").show_ui(ui, |ui| {
                for preset in crate::lamp::LightPreset::ALL {
                    if ui.selectable_label(false, preset.label()).clicked() {
                        preset.apply(&mut self.lighting);
                    }
                }
            }).response.hint("Задаёт лампу, основной свет, заполнение и экспозицию одним выбором. Окружение и режим не меняются.");
            let l = &mut self.lighting;
            let r = ui.add(egui::Slider::new(&mut l.exposure_ev, -6.0..=6.0).text("Экспозиция · EV"));
            crate::accent::wheel_value(ui, &r, &mut l.exposure_ev, 0.25, -6.0..=6.0);
            let r = ui.add(egui::Slider::new(&mut l.key, 0.0..=8.0).text("Основной свет"));
            crate::accent::wheel_value(ui, &r, &mut l.key, 0.1, 0.0..=8.0);
            let r = ui.add(egui::Slider::new(&mut l.fill, 0.0..=1.0).text("Заполнение"));
            crate::accent::wheel_value(ui, &r, &mut l.fill, 0.05, 0.0..=1.0);
        });
    }

    fn scene_menu(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Пол");
        for theme in ad_render_vulkan::grid::FloorTheme::ALL {
            if ui.radio(self.floor == Some(theme), theme.label()).clicked() {
                self.floor = Some(theme);
                self.last_floor = theme;
            }
        }
        if ui.radio(self.floor.is_none(), "Без поверхности").clicked() {
            self.floor = None;
        }
        ui.weak("Пол на уровне нижней точки модели в исходном положении. Только вид. G — скрыть или вернуть.");
    }

    fn sky_menu(&mut self, ui: &mut egui::Ui) {
        egui::ComboBox::from_label("Погода и время суток")
            .selected_text(self.environment.label())
            .show_ui(ui, |ui| {
                for preset in ad_render_vulkan::sky::Environment::ALL {
                    ui.selectable_value(&mut self.environment, preset, preset.label());
                }
            })
            .response
            .hint("Фон-небо за моделью. Только вид: лампы, экспозиция и подсветка не меняются.");
        if self.skybox_on && self.skybox_name.is_some() {
            ui.weak("Сейчас показан SkyBox; небо видно, когда SkyBox скрыт.");
        }
    }

    /// The SkyBox window: preview, the shown panorama and its settings, and
    /// the panoramas of a folder with their previews.
    pub(super) fn skybox_window(&mut self, context: &egui::Context, actions: &mut Actions) {
        if !self.show_skybox {
            return;
        }
        self.skybox_library.poll(context);
        let mut open = true;
        egui::Window::new("SkyBox")
            .id(egui::Id::new("skybox_window"))
            .open(&mut open)
            .resizable(true)
            .default_size([560., 620.])
            .show(context, |ui| {
                let width = ui.available_width();
                // Large preview: the hovered panorama, else the shown one.
                let shown = self
                    .skybox_path
                    .as_ref()
                    .and_then(|p| self.skybox_library.entries.iter().position(|e| &e.path == p));
                let preview = self.skybox_hover.or(shown);
                let preview_size = egui::vec2(width, (width / 2.).min(280.));
                match preview.and_then(|i| self.skybox_library.entries.get(i)) {
                    Some(crate::skybox_library::Entry {
                        thumb: crate::skybox_library::Thumb::Ready(texture),
                        name,
                        ..
                    }) => {
                        ui.add(egui::Image::new((texture.id(), preview_size)).corner_radius(6.));
                        ui.weak(name);
                    }
                    _ => {
                        let (rect, _) = ui.allocate_exact_size(preview_size, egui::Sense::hover());
                        ui.painter().rect_filled(rect, 6., ui.visuals().extreme_bg_color);
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "Наведите на панораму, чтобы увидеть её здесь",
                            egui::FontId::proportional(14.),
                            ui.visuals().weak_text_color(),
                        );
                    }
                }
                ui.separator();
                if let Some(name) = self.skybox_name.clone() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut self.skybox_on, format!("Показать: {name}"))
                            .hint("Показать панораму вместо неба «Окружения». Со «Светом окружения» она освещает модель.");
                        if ui.button("Убрать").clicked() {
                            actions.skybox_remove = true;
                        }
                    });
                    if self.skybox_on {
                        let yaw = ui.add(
                            egui::Slider::new(&mut self.skybox_yaw, 0.0..=360.0)
                                .text("Поворот")
                                .suffix(" град."),
                        );
                        crate::accent::wheel_value(ui, &yaw, &mut self.skybox_yaw, 5., 0.0..=360.0);
                    }
                } else {
                    ui.weak("SkyBox не выбран: показано небо «Окружения».");
                }
                self.skybox_quality_ui(ui, actions);
                ui.separator();
                ui.horizontal(|ui| {
                    let folder = self
                        .skybox_library
                        .folder
                        .as_ref()
                        .map_or_else(|| "Папка не выбрана".to_string(), |f| f.display().to_string());
                    if ui.button("Папка…").hint("Выбрать папку с панорамами: укажите любой файл в ней.").clicked() {
                        actions.skybox_folder_choose = true;
                    }
                    if ui.add_enabled(self.skybox_library.folder.is_some(), egui::Button::new("Обновить")).clicked()
                        && let Some(folder) = self.skybox_library.folder.clone()
                    {
                        self.skybox_library.open(folder);
                    }
                    actions.skybox_load |= ui
                        .button("Другой файл…")
                        .hint("Открыть одну панораму PNG/JPEG/HDR из любого места.")
                        .clicked();
                    ui.add(egui::Label::new(egui::RichText::new(folder).weak()).truncate());
                });
                if let Some(error) = &self.skybox_library.error {
                    ui.colored_label(Color32::from_rgb(255, 190, 120), error);
                }
                let pending = self.skybox_library.pending();
                if pending > 0 {
                    ui.weak(format!("Готовятся превью: {pending}"));
                }
                self.skybox_hover = None;
                let tile = egui::vec2(168., 84.);
                let columns = ((ui.available_width() + 8.) / (tile.x + 8.)).floor().max(1.) as usize;
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let entries = self.skybox_library.entries.len();
                    for row in (0..entries).step_by(columns) {
                        ui.horizontal(|ui| {
                            for i in row..(row + columns).min(entries) {
                                let entry = &self.skybox_library.entries[i];
                                let current = self.skybox_path.as_ref() == Some(&entry.path);
                                let response = ui
                                    .vertical(|ui| {
                                        ui.set_width(tile.x);
                                        let (rect, response) = ui.allocate_exact_size(tile, egui::Sense::click());
                                        match &entry.thumb {
                                            crate::skybox_library::Thumb::Ready(texture) => {
                                                egui::Image::new((texture.id(), tile))
                                                    .corner_radius(4.)
                                                    .paint_at(ui, rect);
                                            }
                                            crate::skybox_library::Thumb::Pending => {
                                                ui.painter().rect_filled(rect, 4., ui.visuals().extreme_bg_color);
                                            }
                                            crate::skybox_library::Thumb::Failed(_) => {
                                                ui.painter().rect_filled(rect, 4., Color32::from_rgb(70, 40, 40));
                                            }
                                        }
                                        let stroke = if current {
                                            egui::Stroke::new(2.5, Color32::from_rgb(255, 205, 80))
                                        } else if response.hovered() {
                                            egui::Stroke::new(1.5, ui.visuals().strong_text_color())
                                        } else {
                                            egui::Stroke::NONE
                                        };
                                        ui.painter().rect_stroke(rect, 4., stroke, egui::StrokeKind::Inside);
                                        ui.add(egui::Label::new(egui::RichText::new(&entry.name).small()).truncate());
                                        response
                                    })
                                    .inner;
                                #[cfg(test)]
                                {
                                    self.skybox_tile_rects.push(response.rect);
                                }
                                let hint = match &entry.thumb {
                                    crate::skybox_library::Thumb::Failed(error) => error.clone(),
                                    _ => format!("{} · {:.1} МБ · нажмите, чтобы показать", entry.name, entry.bytes as f64 / 1048576.),
                                };
                                let response = response.hint(hint);
                                if response.hovered() {
                                    self.skybox_hover = Some(i);
                                }
                                if response.clicked() && !current {
                                    actions.skybox_open = Some(entry.path.clone());
                                }
                            }
                        });
                    }
                    if entries == 0 && self.skybox_library.folder.is_some() {
                        ui.weak("В папке нет панорам PNG/JPEG/HDR.");
                    }
                });
            });
        self.show_skybox &= open;
    }

    /// SkyBox quality: widest level kept on the GPU; changing it prepares
    /// the shown panorama again.
    fn skybox_quality_ui(&mut self, ui: &mut egui::Ui, actions: &mut Actions) {
        let before = self.skybox_width;
        ui.horizontal(|ui| {
            ui.label("Качество SkyBox");
            for (width, label) in ad_render_vulkan::ibl::WIDTHS.into_iter().zip(["2K", "4K", "8K"]) {
                ui.radio_value(&mut self.skybox_width, width, label);
            }
        })
        .response
        .hint("Ширина панорамы на видеокарте. 4K — чёткий фон при умеренной памяти (около 90 МБ видеопамяти); 8K — самый чёткий, около 360 МБ видеопамяти и до 0,7 ГБ памяти во время подготовки. Освещение от этого почти не меняется.");
        if self.skybox_width != before
            && let Some(path) = self.skybox_path.clone()
        {
            actions.skybox_reload = Some(path);
        }
    }

    fn model_menu(
        &mut self,
        ui: &mut egui::Ui,
        asset: Option<&PreparedAsset>,
        actions: &mut Actions,
    ) {
        let Some(asset) = asset else {
            ui.label("Откройте модель.");
            return;
        };
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.model_gizmo_on, "Гизмо модели").hint("Стрелки X/Y/Z сдвигают модель, кольца поворачивают её вокруг Y и X, квадрат масштабирует равномерно — всё от нижней точки центра. Каждое отпускание — одна правка: Ctrl+Z отменит, «Сохранить» запишет в файл.");
            if ui.add_enabled(!self.placement.is_identity(), egui::Button::new("Сбросить положение")).clicked() {
                actions.model_reset = true;
            }
        });
        ui.separator();
        Self::heading(ui, "Положение, поворот, масштаб");
        let snapshot = asset.snapshot();
        self.placement_fields_ui(ui, snapshot.bounds, snapshot.source_bounds, actions);
    }

    pub(super) fn right_panel(
        &mut self,
        root: &mut egui::Ui,
        asset: Option<&PreparedAsset>,
        loading: bool,
        actions: &mut Actions,
    ) {
        let panel = egui::Panel::right("side")
            .default_size(390.)
            .min_size(330.)
            .max_size(570.)
            .show(root, |ui| {
                ui.add_space(4.);
                let mode = self.mode();
                ui.horizontal(|ui| {
                    if mode == Mode::Basic {
                        // ADR-0068 §7: icons; the open tab also shows its
                        // name, the others show it on hover.
                        for (tab, icon, label) in [
                            (Tab::Health, Icon::Health, "Здоровье"),
                            (Tab::Info, Icon::Info, "Инфо"),
                            (Tab::Params, Icon::CommandTerminal, "Параметры"),
                        ] {
                            let open = self.tab == tab;
                            let button = match self.icons.image(icon, TAB_ICON) {
                                Some(image) if open => egui::Button::image_and_text(
                                    image,
                                    RichText::new(label).size(15.),
                                ),
                                Some(image) => egui::Button::image(image),
                                None => egui::Button::new(RichText::new(label).size(15.)),
                            };
                            let response = ui
                                .add(button.selected(open).min_size(egui::vec2(0., 30.)))
                                .hint(label);
                            #[cfg(test)]
                            {
                                self.tab_rects.push((tab, response.rect));
                            }
                            if response.clicked() {
                                self.tab = tab;
                            }
                        }
                    } else {
                        // ADR-0075: Rig and Animation have one block each;
                        // owner 14.12: plus their «Параметры».
                        let open = self.mode_params;
                        if ui
                            .selectable_label(!open, RichText::new(mode.label()).size(15.).strong())
                            .hint(format!("Блок режима {}", mode.label()))
                            .clicked()
                        {
                            self.mode_params = false;
                        }
                        let button = match self.icons.image(Icon::CommandTerminal, TAB_ICON) {
                            Some(image) if open => egui::Button::image_and_text(
                                image,
                                RichText::new("Параметры").size(15.),
                            ),
                            Some(image) => egui::Button::image(image),
                            None => egui::Button::new(RichText::new("Параметры").size(15.)),
                        };
                        let response = ui
                            .add(button.selected(open).min_size(egui::vec2(0., 30.)))
                            .hint(format!("Параметры режима {}", mode.label()));
                        #[cfg(test)]
                        {
                            self.mode_params_rect = response.rect;
                        }
                        if response.clicked() {
                            self.mode_params = !open;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("Скрыть")
                            .hint("Скрыть правую панель")
                            .clicked()
                        {
                            self.show_summary = false;
                        }
                    });
                });
                ui.separator();
                if matches!(mode, Mode::Rig | Mode::Animation) && self.mode_params {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.params_tab(ui, asset, actions));
                } else if matches!(mode, Mode::Rig | Mode::Animation) {
                    let part = if mode == Mode::Rig {
                        super::rig_ui::Part::Rig
                    } else {
                        super::rig_ui::Part::Animation
                    };
                    ui.add_enabled_ui(self.edit.busy.is_none(), |ui| {
                        super::rig_ui::show(
                            ui,
                            part,
                            asset,
                            &self.icons,
                            self.playback,
                            &mut self.joint_local_axes,
                            &mut self.joint_gizmo_size,
                            &mut self.joint_gizmo_on,
                            &mut self.skeleton_on,
                            &mut self.root_path,
                            &mut self.fit,
                            self.morph_preview.as_deref(),
                            actions,
                        );
                    });
                } else {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| match self.tab {
                            Tab::Health => self.health_tab(ui, asset, loading, actions),
                            Tab::Params => self.params_tab(ui, asset, actions),
                            Tab::Info => self.info_tab(ui, asset),
                        });
                }
            });
        // Owner 14.12: repair previews slide out from this edge.
        self.side_edge = Some(panel.response.rect.left());
    }

    /// «Параметры» (owner 11.12/13.12/14.12): the settings of the open mode.
    /// Basic: the colour of a finding shown on the model (ADR-0082) and how
    /// a second model opens; Rig: the skeleton and the joint gizmo;
    /// Animation: the first clip at opening and the root path.
    fn params_tab(
        &mut self,
        ui: &mut egui::Ui,
        asset: Option<&PreparedAsset>,
        actions: &mut Actions,
    ) {
        let mode = self.mode();
        ui.strong(format!("Параметры · {}", mode.label()));
        ui.add_space(6.);
        match mode {
            Mode::Rig => {
                Self::heading(ui, "Скелет");
                ui.checkbox(&mut self.skeleton_on, "Показывать скелет")
                    .hint("Кости, суставы и гизмо выбранного сустава · Z");
                self.icon_heading(ui, crate::icons::Icon::TransformGizmo, "Гизмо сустава");
                ui.checkbox(&mut self.joint_local_axes, "Локальные оси")
                    .hint("Стрелки гизмо по осям сустава; выключено — по осям сцены");
                ui.add(
                    egui::Slider::new(&mut self.joint_gizmo_size, 0.5..=2.)
                        .text("Размер")
                        .fixed_decimals(1),
                )
                .hint("Размер гизмо сустава");
                ui.checkbox(&mut self.joint_gizmo_on, "Показывать гизмо")
                    .hint("Скрытое гизмо не мешает смотреть; выбор сустава остаётся. Клавиша gizmo — как в Basic. Двойной щелчок по пустому месту снимает выбор.");
                ui.weak("Те же переключатели есть в нижней панели Rig; значения сохраняются между запусками.");
                self.icon_heading(ui, crate::icons::Icon::BoneChain, "Таблица костей");
                crate::bone_map_ui::section(ui, self.bone_map.as_deref());
            }
            Mode::Animation => {
                Self::heading(ui, "Открытие модели");
                ui.checkbox(
                    &mut self.autoplay,
                    "Запускать первый клип при открытии модели",
                )
                .hint("Модель с анимацией сразу проигрывает свой первый клип; Пробел — пауза.");
                self.icon_heading(ui, crate::icons::Icon::MotionCheck, "Проверка движения");
                crate::motion_ui::section(
                    ui,
                    &self.icons,
                    asset,
                    self.motion.as_deref(),
                    self.motion_running,
                    &mut actions.motion_check,
                );
                Self::heading(ui, "Движение корня");
                ui.checkbox(
                    &mut self.root_path.show,
                    "Показывать путь корня во вьюпорте",
                )
                .hint("Линия, по которой корень скелета (или выбранный сустав) проходит за клип.");
            }
            _ => {
                self.basic_params(ui, asset, actions);
                if let Some(asset) = asset {
                    self.about_model(ui, asset);
                }
            }
        }
    }

    /// «Параметры» · Basic.
    fn basic_params(
        &mut self,
        ui: &mut egui::Ui,
        asset: Option<&PreparedAsset>,
        actions: &mut Actions,
    ) {
        Self::heading(ui, "Сравнение");
        if ui
            .checkbox(
                &mut self.auto_compare,
                "Вторая модель открывается в Multi Compare",
            )
            .hint("Включено: модель, открытая при уже открытой, идёт в сравнение рядом. Выключено: заменяет открытую. Тот же переключатель — у кнопки Compare.")
            .changed()
        {
            actions.auto_compare_changed = true;
        }
        self.icon_heading(
            ui,
            crate::icons::Icon::TransformGizmo,
            "Гизмо модели и объекта",
        );
        super::playback_bar::gizmo_size_controls(ui, &mut self.gizmo_size);
        ui.weak("То же — в меню «Размер» на нижней панели. Заморозка выбора — кнопка со снежинкой внизу слева, рядом с лампой, или S.");
        if let Some(asset) = asset {
            self.scale_params(ui, asset, actions);
        }
        Self::heading(ui, "Находка на модели");
        ui.horizontal(|ui| {
            ui.label("Цвет подсветки");
            ui.color_edit_button_srgb(&mut self.focus_color)
                .hint("Цвет рёбер и точек находки, показанной кнопкой «Показать на модели» во вкладке «Здоровье».");
            if ui
                .add_enabled(
                    self.focus_color != super::FOCUS_COLOR,
                    egui::Button::new("Сбросить"),
                )
                .clicked()
            {
                self.focus_color = super::FOCUS_COLOR;
            }
        });
        ui.horizontal(|ui| {
            for (name, color) in [
                ("Жёлтый", super::FOCUS_COLOR),
                ("Бирюзовый", [64, 224, 255]),
                ("Пурпурный", [255, 80, 220]),
                ("Зелёный", [96, 240, 120]),
                ("Белый", [255, 255, 255]),
            ] {
                let [r, g, b] = color;
                let swatch = egui::Button::new("")
                    .fill(Color32::from_rgb(r, g, b))
                    .min_size(egui::vec2(22., 22.))
                    .selected(self.focus_color == color);
                if ui.add(swatch).hint(name).clicked() {
                    self.focus_color = color;
                }
            }
        });
        ui.weak(
            "Видна на светлых и тёмных материалах по-разному: выберите заметный для своих моделей.",
        );
    }

    /// Plan step 4 (owner 30.11): about the open model — the conclusion and
    /// recommendations from the analysis, its PBR materials and its history.
    fn about_model(&mut self, ui: &mut egui::Ui, asset: &PreparedAsset) {
        use crate::model_info;
        let document = asset.document();
        ui.add_space(8.);
        ui.separator();
        Self::heading(ui, "О модели");
        // Conclusion and recommendations.
        match asset.diagnostics() {
            Ok(report) if report.matches(document) => {
                let level = self
                    .scan
                    .as_deref()
                    .filter(|s| s.document == document.id() && s.revision == document.revision())
                    .map(|s| s.level);
                let c = model_info::conclusion(document, report, level);
                #[cfg(test)]
                {
                    self.verdict = c.verdict.clone();
                }
                let verdict = RichText::new(&c.verdict).strong().size(15.);
                ui.add(
                    egui::Label::new(if c.warning {
                        verdict.color(Color32::from_rgb(255, 190, 120))
                    } else {
                        verdict.color(crate::accent::pastel::MINT)
                    })
                    .wrap(),
                );
                ui.add_space(2.);
                for line in &c.recommendations {
                    ui.add(egui::Label::new(format!("— {line}")).wrap());
                }
            }
            Ok(_) => {
                ui.weak("Заключение появится после анализа этой правки.");
            }
            Err(error) => {
                ui.colored_label(
                    Color32::from_rgb(255, 190, 120),
                    format!("Анализ не завершён: {}", error.message),
                );
            }
        }
        ui.add_space(6.);
        // PBR materials (read from the file once per revision).
        if self
            .materials
            .as_ref()
            .is_none_or(|(tag, _)| *tag != document.tag())
        {
            self.materials = Some((document.tag(), model_info::materials(document)));
        }
        #[cfg(test)]
        self.about.clear();
        let materials = self
            .materials
            .as_ref()
            .map_or(&[][..], |(_, m)| m.as_slice());
        let icon = self.icons.image(Icon::ServiceLog, crate::flyout::MINI_ICON);
        let shown = crate::flyout::show(
            ui,
            "materials",
            &format!("Материалы PBR · {}", materials.len()),
            crate::flyout::Side::Left,
            icon,
            |ui| {
                if !materials.iter().any(model_info::Material::is_pbr) {
                    ui.weak("PBR-данных нет: у материалов только базовые цвета.");
                    ui.add_space(4.);
                }
                for (k, m) in materials.iter().enumerate() {
                    if k > 0 {
                        ui.separator();
                    }
                    ui.horizontal_wrapped(|ui| {
                        let c = m.base_color;
                        let srgb = |v: f32| {
                            let v = v.clamp(0., 1.);
                            let v = if v <= 0.003_130_8 {
                                v * 12.92
                            } else {
                                1.055 * v.powf(1. / 2.4) - 0.055
                            };
                            (v * 255.).round() as u8
                        };
                        let (swatch, _) =
                            ui.allocate_exact_size(egui::vec2(18., 18.), egui::Sense::hover());
                        ui.painter().rect_filled(
                            swatch,
                            3.,
                            Color32::from_rgb(srgb(c[0]), srgb(c[1]), srgb(c[2])),
                        );
                        ui.strong(&m.name);
                        ui.weak(format!(
                            "{} · деталей {}",
                            m.index.map_or("материала нет".into(), |i| format!(
                                "glTF materials[{i}]"
                            )),
                            m.primitives.len()
                        ));
                    });
                    let c = m.base_color;
                    ui.label(format!(
                        "Базовый цвет ({:.2}, {:.2}, {:.2}) · альфа {:.2} · металл {:.2} · шероховатость {:.2}",
                        c[0], c[1], c[2], c[3], m.metallic, m.roughness
                    ));
                    if m.textures.is_empty() {
                        ui.weak("Текстур нет.");
                    } else {
                        ui.label(format!(
                            "Текстуры: {}",
                            m.textures
                                .iter()
                                .map(|(slot, w, h)| format!("{slot} {w}×{h}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    }
                    let mut extra = Vec::new();
                    if m.textures.iter().any(|t| t.0 == "нормали") {
                        extra.push(format!("сила нормалей {:.2}", m.normal_scale));
                    }
                    if m.textures.iter().any(|t| t.0 == "затенение (AO)") {
                        extra.push(format!("сила AO {:.2}", m.occlusion));
                    }
                    if m.emissive != [0.; 3] {
                        let e = m.emissive;
                        extra.push(format!("излучение ({:.2}, {:.2}, {:.2})", e[0], e[1], e[2]));
                    }
                    extra.push(format!("прозрачность {}", m.alpha));
                    extra.push(
                        if m.double_sided {
                            "двусторонний"
                        } else {
                            "односторонний"
                        }
                        .into(),
                    );
                    ui.weak(extra.join(" · "));
                    if !m.extensions.is_empty() {
                        ui.weak(format!("Расширения: {}", m.extensions.join(", ")));
                    }
                    ui.weak(format!(
                        "Детали AD: {}",
                        m.primitives
                            .iter()
                            .map(|p| format!("#{p}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
            },
        );
        #[cfg(test)]
        self.about.push((shown.header.rect, shown.section));
        let _ = shown;
        // History of this model (from the repair history file).
        let (title, lines) = match &self.model_history {
            Ok(lines) => (format!("История модели · {}", lines.len()), Some(lines)),
            Err(_) => ("История модели".to_owned(), None),
        };
        let icon = self.icons.image(Icon::ServiceLog, crate::flyout::MINI_ICON);
        let error = self.model_history.as_ref().err().cloned();
        let shown = crate::flyout::show(
            ui,
            "model_history",
            &title,
            crate::flyout::Side::Left,
            icon,
            |ui| match (lines, error) {
                (Some(lines), _) if lines.is_empty() => {
                    ui.weak("Правок и сохранений этой модели ещё не было.");
                }
                (Some(lines), _) => {
                    ui.weak(
                        "Новые сверху; все модели — «Здоровье» → «Ремонт» → «История ремонта…».",
                    );
                    for line in lines {
                        ui.add(egui::Label::new(line).wrap());
                    }
                }
                (None, Some(error)) => {
                    ui.colored_label(Color32::from_rgb(255, 190, 120), error);
                }
                (None, None) => {}
            },
        );
        #[cfg(test)]
        self.about.push((shown.header.rect, shown.section));
        let _ = shown;
    }

    /// Owner 14.12: the repair queue lives in «Ремонт» (it was a window):
    /// what it will do, start and stop, and the last run's result.
    #[rustfmt::skip]
    fn queue_section(
        &mut self,
        ui: &mut egui::Ui,
        asset: Option<&PreparedAsset>,
        loading: bool,
        actions: &mut Actions,
    ) {
        let ready = !loading && self.edit.busy.is_none();

                    match &self.edit.queue {
                        Some(q) if q.running => {
                            ui.label(format!("Выполнено: {} · пропущено: {}",q.done.len(),q.skipped.len()));
                            if let Some(current)=&q.current {ui.label(format!("Сейчас: {current}"));}
                            actions.queue_stop|=ui.button("Остановить").hint("Текущий шаг отменяется; уже применённые ремонты остаются и отменяются через «Отменить правку».").clicked();
                        }
                        _ => {
                            if let Some(q)=&self.edit.queue {
                                ui.strong(format!("Итог: выполнено {}, пропущено {}",q.done.len(),q.skipped.len()));
                                for step in &q.done {ui.label(format!("выполнено: {step}"));}
                                for step in &q.skipped {ui.colored_label(Color32::from_rgb(255,190,120),format!("пропущено: {step}"));}
                                if let Some(reason)=&q.stop {ui.colored_label(Color32::from_rgb(255,190,120),format!("Остановлена: {reason}"));}
                                ui.separator();
                            }
                            let planned=asset.and_then(|a|a.diagnostics().as_ref().ok()).map(crate::queue::candidates).unwrap_or_default();
                            if planned.is_empty() {
                                ui.label("Ремонтируемых замечаний нет.");
                            } else {
                                ui.label("Первый проход (после каждого шага анализ повторяется и список пересчитывается):");
                                for (mesh,kind) in planned.iter().take(12) {ui.label(crate::queue::step_name(*mesh,*kind));}
                                if planned.len()>12 {ui.weak(format!("… и ещё {}",planned.len()-12));}
                            }
                            ui.weak("Каждый шаг — обычный проверенный ремонт и отдельная запись истории (Undo по шагам). Отказы пропускаются с причиной; регрессия или сбой останавливают очередь. Файл не сохраняется.");
                            let start=ui.add_enabled(ready && !planned.is_empty(),egui::Button::new("Запустить очередь"));
                            #[cfg(test)]
                            {self.queue_start_rect=start.rect;}
                            actions.queue_start|=start.clicked();
                        }
                    }
    }

    fn health_tab(
        &mut self,
        ui: &mut egui::Ui,
        asset: Option<&PreparedAsset>,
        loading: bool,
        actions: &mut Actions,
    ) {
        ui.horizontal(|ui| {
            // ADR-0068 §7: icon buttons, the name on hover.
            for (page, icon, label) in [
                (
                    HealthPage::Analysis,
                    Icon::Diagnostics,
                    "Анализ и диагностика",
                ),
                (HealthPage::Repair, Icon::Tools, "Ремонт"),
            ] {
                let selected = self.health_page == page;
                let response = match self.icons.image(icon, 28.) {
                    Some(image) => ui
                        .add(egui::Button::image(image).selected(selected))
                        .hint(label),
                    None => ui.selectable_label(selected, label),
                };
                #[cfg(test)]
                {
                    self.page_rects.push((page, response.rect));
                }
                if response.clicked() {
                    self.health_page = page;
                }
            }
        });
        ui.separator();
        // ADR-0070 §3a: each repair button asks its own rule
        // (`RepairKind::allowed_on`); triangle repairs work on deforming models.
        let can_preview = !loading && self.edit.busy.is_none();
        let mut buttons = Vec::new();
        let preview = match self.health_page {
            HealthPage::Analysis => {
                self.parts.selected = asset.and_then(|a| {
                    crate::diagnostic_ui::selected_parts(a.document(), &self.tree.all_selected())
                });
                let preview = crate::diagnostic_ui::analysis(
                    ui,
                    asset,
                    &self.icons,
                    &mut self.carousels,
                    can_preview,
                    &mut buttons,
                    &mut actions.show_finding,
                    self.scan.as_deref(),
                    self.scanning,
                    &mut actions.scan,
                    &mut self.preview_anchor,
                    &mut self.parts,
                    &mut self.picture,
                );
                actions.save_picture |= std::mem::take(&mut self.picture.save);
                // ADR-0078: the cards as files for a person or an agent.
                let ready = asset.is_some_and(|a| {
                    a.diagnostics()
                        .as_ref()
                        .is_ok_and(|r| r.matches(a.document()))
                });
                ui.add_space(4.);
                ui.horizontal(|ui| {
                    let response = ui
                        .add_enabled(
                            ready && !self.exporting && !loading,
                            egui::Button::new("Экспорт карточек…"),
                        )
                        .hint("Все находки этой правки модели — файл .cards.jsonl (карточка ad.card/1 на строку: адрес в glTF, элементы, отпечаток) и рядом .cards.txt с их текстом. Модель не изменяется.");
                    #[cfg(test)]
                    {
                        self.export_rect = response.rect;
                    }
                    if response.clicked() {
                        actions.export_cards = true;
                    }
                    if self.exporting {
                        ui.spinner();
                    }
                });
                // ADR-0082: what is shown on the model, and a way back.
                if let Some(info) = &self.focus_info {
                    ui.add_space(4.);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "На модели: {} · элементов {}{} · экземпляров {}",
                            info.title,
                            info.count,
                            if info.fetched < info.count {
                                format!(" (показано {})", info.fetched)
                            } else {
                                String::new()
                            },
                            info.instances
                        ));
                        if ui.small_button("Убрать").clicked() {
                            actions.clear_focus = true;
                        }
                    });
                }
                preview
            }
            HealthPage::Repair => {
                let preview = crate::diagnostic_ui::repairs(
                    ui,
                    asset,
                    can_preview,
                    &mut buttons,
                    &mut self.preview_anchor,
                );
                ui.separator();
                // Owner 14.12: the queue right here, not in a window.
                Self::heading(ui, "Очередь ремонтов");
                self.queue_section(ui, asset, loading, actions);
                ui.separator();
                actions.history_open |= ui
                    .button("История ремонта…")
                    .hint("Прошлые ремонты и сохранения из всех запусков программы. Это не проверка текущей модели.")
                    .clicked();
                ui.weak("Каждый ремонт сначала показывает предпросмотр; модель меняется только после «Применить». Undo/Redo — в правом нижнем углу вьюпорта.");
                preview
            }
        };
        if preview.is_some() {
            actions.preview = preview;
        }
        #[cfg(test)]
        {
            self.preview_rect = buttons.first().map_or(egui::Rect::NOTHING, |r| r.1);
            self.preview_rects = buttons;
        }
    }

    fn info_tab(&mut self, ui: &mut egui::Ui, asset: Option<&PreparedAsset>) {
        let Some(asset) = asset else {
            ui.label("Откройте модель, чтобы увидеть её состав и размеры.");
            ui.add_space(16.);
            ui.weak("Статические GLB: PNG/JPEG, цвета вершин, нормали, OPAQUE/MASK. PBR — предварительный режим. Скин и суставы — в режиме Rig, клипы, ключи и морф-цели — в режиме Animation. BLEND пока не поддерживается.");
            return;
        };
        use crate::accent::{pastel, stat};
        ui.strong(asset.document().name());
        stat(
            ui,
            "Исходный файл:",
            format!("{:.2}", asset.document().source().len() as f64 / 1048576.),
            "МиБ",
            pastel::LEMON,
        );
        stat(
            ui,
            "Узлов в документе:",
            asset.document().nodes().len().to_string(),
            "",
            pastel::LAVENDER,
        );
        let textures = asset.document().texture_stats();
        stat(
            ui,
            "Изображений материалов:",
            textures.images.to_string(),
            "",
            pastel::PEACH,
        );
        stat(
            ui,
            "RGBA с mip-уровнями:",
            format!("{:.2}", textures.mip_bytes as f64 / 1048576.),
            "МиБ",
            pastel::LEMON,
        );
        ui.add_space(12.);
        ui.strong("Отображаемая геометрия");
        stat(
            ui,
            "Вершины:",
            group_digits(asset.snapshot().positions.len()),
            "",
            pastel::SKY,
        );
        stat(
            ui,
            "Треугольники:",
            group_digits(asset.snapshot().indices.len() / 3),
            "",
            pastel::MINT,
        );
        stat(
            ui,
            "Вызовы отрисовки (примитивы с повторами):",
            group_digits(asset.snapshot().draws.len()),
            "",
            pastel::PEACH,
        );
        stat(
            ui,
            "Нормаль грани:",
            group_digits(asset.snapshot().fallback_normal_vertices),
            "вершин",
            pastel::ROSE,
        )
        .hint("Авторская нормаль отсутствует, нулевая или преобразование вырождено. Источник не исправляется.");
        if asset.snapshot().fallback_tangent_vertices > 0 {
            stat(
                ui,
                "UV-основа нормалей:",
                group_digits(asset.snapshot().fallback_tangent_vertices),
                "вершин",
                pastel::ROSE,
            )
            .hint("Нет пригодных авторских касательных. Используется основа по производным геометрии/UV; на сложных швах возможно отличие от MikkTSpace.");
        }
        ui.weak("С учётом экземпляров в сцене");
        let b = asset.snapshot().bounds;
        ui.add_space(12.);
        ui.strong("Габариты · метры");
        for (i, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
            stat(
                ui,
                axis,
                format!("{:.3}", b.max[i] - b.min[i]),
                "",
                [pastel::ROSE, pastel::MINT, pastel::SKY][i],
            );
        }
        if !self.placement.is_identity() {
            let f = crate::model_gizmo::Fields::of(self.placement, asset.snapshot().source_bounds);
            ui.add_space(12.);
            ui.strong("Положение модели");
            ui.label(format!(
                "Сдвиг: {:.3}, {:.3}, {:.3}",
                f.offset[0], f.offset[1], f.offset[2]
            ));
            ui.label(format!(
                "Поворот: Y {:.1} град., X {:.1} град.",
                f.yaw, f.pitch
            ));
            ui.label(format!("Масштаб: x{:.4}", f.scale));
        }
        let count = self.tree.all_selected().len();
        if count > 1 {
            ui.separator();
            ui.strong(format!("Выбрано объектов: {count}"));
            ui.weak("Shift + клик — добавить, Ctrl + клик — убрать, рамка — выбрать область. Ниже — последний выбранный.");
        }
        if let Some(id) = self.tree.selected
            && let Some(node) = asset.document().nodes().get(id.0)
        {
            ui.separator();
            ui.strong("Выбранный узел");
            if let Some(row) = self.tree.rows.iter().find(|row| row.id == id) {
                ui.label(&row.label);
            }
            stat(
                ui,
                "Дочерние узлы:",
                node.children.len().to_string(),
                "",
                pastel::LAVENDER,
            );
            stat(
                ui,
                "Ссылки на примитивы:",
                node.meshes.len().to_string(),
                "",
                pastel::PEACH,
            );
            crate::flyout::show(
                ui,
                "node_matrix",
                "Исходная локальная матрица",
                crate::flyout::Side::Left,
                self.icons.image(Icon::ServiceLog, crate::flyout::MINI_ICON),
                |ui| {
                    for r in 0..4 {
                        ui.monospace(format!(
                            "{:.3}  {:.3}  {:.3}  {:.3}",
                            node.local[0][r], node.local[1][r], node.local[2][r], node.local[3][r]
                        ));
                    }
                },
            );
        }
        // ADR-0077 (F5): what the file holds.
        // Owner 13.12: extra sections open beside the panel.
        crate::flyout::show(
            ui,
            "file_facts",
            "Состав файла glTF",
            crate::flyout::Side::Left,
            self.icons.image(Icon::ServiceLog, crate::flyout::MINI_ICON),
            |ui| file_facts(ui, asset.document()),
        );
        crate::flyout::show(
            ui,
            "notes",
            "Ограничения просмотра",
            crate::flyout::Side::Left,
            self.icons.image(Icon::ServiceLog, crate::flyout::MINI_ICON),
            |ui| {
                for note in asset.document().notes() {
                    ui.weak(note);
                }
            },
        );
        ui.add_space(16.);
        ui.separator();
        ui.weak("Металл и шероховатость: параметры × карты. Заполнение приблизительное. Свет окружения от панорамы (IBL) — в меню «Освещение» при показанном скайбоксе.");
        ui.weak("Статические GLB: PNG/JPEG, цвета вершин, нормали, OPAQUE/MASK. PBR — предварительный режим. Скин и суставы — в режиме Rig, клипы, ключи и морф-цели — в режиме Animation. BLEND пока не поддерживается.");
    }

    /// Right-click menu: the object under the pointer (gizmo, delete, hide,
    /// mark, find in the Work-Tree) and the view submenus. Esc or a press
    /// outside closes it.
    pub(super) fn context_menu_ui(
        &mut self,
        context: &egui::Context,
        asset: Option<&PreparedAsset>,
        actions: &mut Actions,
    ) {
        let Some((at, node)) = self.context_menu else {
            return;
        };
        if context.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.context_menu = None;
            return;
        }
        let mut close = false;
        let area = egui::Area::new(egui::Id::new("viewport_context_menu"))
            .order(egui::Order::Foreground)
            .constrain(true)
            .fixed_pos(at)
            .show(context, |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_min_width(220.);
                    if let (Some(node), Some(asset)) = (node, asset) {
                        let name = asset
                            .document()
                            .nodes()
                            .get(node.0)
                            .map_or(String::new(), |n| n.name.clone());
                        ui.label(
                            RichText::new(if name.is_empty() {
                                "Без имени"
                            } else {
                                &name
                            })
                            .strong(),
                        );
                        // ADR-0074: a joint inside a skeleton moves in the
                        // Rig mode; everything else moves here (a skinned
                        // mesh through its skeleton root).
                        let editable = asset
                            .document()
                            .motions()
                            .get(node.0)
                            .is_some_and(|m| *m != ad_document::Motion::Joint);
                        if ui
                            .add_enabled(
                                editable,
                                egui::Button::new("Gizmo: переместить, повернуть, масштаб"),
                            )
                            .clicked()
                        {
                            if !self.tree.is_selected(node) {
                                self.tree.select_only(Some(node));
                            }
                            self.object_gizmo = Some(node);
                            self.model_gizmo_on = true;
                            close = true;
                        }
                        if ui
                            .add_enabled(editable, egui::Button::new("Удалить (X)"))
                            .clicked()
                        {
                            actions.delete_object = Some(node);
                            close = true;
                        }
                        if ui
                            .button("Скрыть")
                            .hint("Только вид; вернуть — глазом в Work-Tree")
                            .clicked()
                        {
                            self.tree.hidden.insert(node.0);
                            self.tree.rev += 1;
                            close = true;
                        }
                        ui.menu_button("Пометить цветом", |ui| {
                            ui.horizontal(|ui| {
                                for color in MARK_COLORS {
                                    let (r, response) = ui.allocate_exact_size(
                                        egui::vec2(20., 20.),
                                        egui::Sense::click(),
                                    );
                                    ui.painter().rect_filled(
                                        r,
                                        3.,
                                        Color32::from_rgb(color[0], color[1], color[2]),
                                    );
                                    if response.clicked() {
                                        self.tree.tints.insert(node.0, color);
                                        self.tree.rev += 1;
                                        close = true;
                                    }
                                }
                            });
                            if ui.button("Без пометки").clicked() {
                                self.tree.tints.remove(&node.0);
                                self.tree.rev += 1;
                                close = true;
                            }
                        });
                        if ui.button("Показать в Work-Tree").clicked() {
                            self.show_tree = true;
                            close = true;
                        }
                        ui.separator();
                    }
                    if self.object_gizmo.is_some() && ui.button("Gizmo: вся модель").clicked()
                    {
                        // The gizmo follows the selection: clear it.
                        self.tree.select_only(None);
                        self.object_gizmo = None;
                        close = true;
                    }
                    if ui.button("Вписать (F)").clicked() {
                        actions.fit = true;
                        close = true;
                    }
                    ui.menu_button("Контур объектов", |ui| {
                        self.outline_controls(ui)
                    });
                    ui.separator();
                    ui.menu_button("Вид", |ui| self.view_menu(ui));
                    ui.menu_button("Сетка и помощники", |ui| self.grid_menu(ui));
                    ui.menu_button("Освещение", |ui| self.light_menu(ui));
                    ui.menu_button("Лампа", |ui| self.lamp_menu(ui, actions));
                    ui.menu_button("Окружение", |ui| self.sky_menu(ui));
                });
            });
        let rect = area.response.rect;
        let press = context.input(|i| {
            i.pointer
                .any_pressed()
                .then(|| i.pointer.interact_pos())
                .flatten()
        });
        if close
            || press.is_some_and(|pos| {
                !rect.contains(pos)
                    && !context.layer_id_at(pos).is_some_and(|layer| {
                        matches!(layer.order, egui::Order::Foreground | egui::Order::Tooltip)
                    })
            })
        {
            self.context_menu = None;
        }
    }

    /// A bug in the bottom-right corner opens the program log; amber when
    /// new warnings came since the log was last open.
    pub(super) fn bug_button(&mut self, ui: &mut egui::Ui) {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(26., 22.), egui::Sense::click());
        #[cfg(test)]
        {
            self.bug_rect = rect;
        }
        let (_, warnings) = crate::log::counts();
        let fresh = warnings > self.log_seen_warnings;
        let color = if fresh {
            Color32::from_rgb(255, 190, 90)
        } else if response.hovered() || self.show_log {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        // ADR-0068 §7: the owner's bug icon; orange with fresh warnings.
        if let Some(image) = self.icons.image(Icon::Log, 20.) {
            let tint = if fresh {
                Color32::from_rgb(255, 200, 120)
            } else if response.hovered() || self.show_log {
                Color32::WHITE
            } else {
                Color32::from_rgba_unmultiplied(200, 200, 200, 210)
            };
            image.tint(tint).paint_at(
                ui,
                egui::Rect::from_center_size(rect.center(), egui::vec2(20., 20.)),
            );
        } else {
            let painter = ui.painter();
            let c = rect.center() + egui::vec2(0., 1.);
            let stroke = egui::Stroke::new(1.3, color);
            for dy in [-3.5f32, 0., 3.5] {
                painter.line_segment(
                    [c + egui::vec2(-3., dy), c + egui::vec2(-8., dy - 2.)],
                    stroke,
                );
                painter.line_segment(
                    [c + egui::vec2(3., dy), c + egui::vec2(8., dy - 2.)],
                    stroke,
                );
            }
            painter.add(egui::Shape::ellipse_filled(
                c + egui::vec2(0., 1.),
                egui::vec2(4.5, 6.),
                color,
            ));
            painter.circle_filled(c + egui::vec2(0., -6.), 2.8, color);
            painter.line_segment(
                [c + egui::vec2(-1.5, -8.), c + egui::vec2(-4., -10.5)],
                stroke,
            );
            painter.line_segment(
                [c + egui::vec2(1.5, -8.), c + egui::vec2(4., -10.5)],
                stroke,
            );
        }
        let response = response.hint(if fresh {
            "Журнал работы программы: есть новые предупреждения"
        } else {
            "Журнал работы программы"
        });
        if response.clicked() {
            self.show_log = !self.show_log;
        }
    }

    /// The program log: every diagnostic line and status message, with a
    /// filter, copy, clear and writing to a file.
    pub(super) fn log_window(&mut self, context: &egui::Context) {
        if !self.show_log {
            return;
        }
        let (lines, total, warnings) = crate::log::snapshot();
        self.log_seen_warnings = warnings;
        let mut open = true;
        egui::Window::new("Log")
            .id(egui::Id::new("program_log"))
            .open(&mut open)
            .resizable(true)
            .default_size([760., 420.])
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    ui.label(format!("Строк: {total} · предупреждений: {warnings}"));
                    ui.separator();
                    ui.add(egui::TextEdit::singleline(&mut self.log_filter).hint_text("Фильтр").desired_width(180.));
                    ui.checkbox(&mut self.log_only_warnings, "Только предупреждения");
                });
                ui.horizontal(|ui| {
                    // ADR-0076 P9.2: logs and crash reports (20 files, 50 MB).
                    if ui
                        .button("Папка журналов")
                        .hint("Открыть папку журналов и отчётов о сбоях (хранятся последние 20 файлов, не больше 50 МБ)")
                        .clicked()
                    {
                        self.open_logs = true;
                    }
                    let before = self.log_to_file;
                    ui.checkbox(&mut self.log_to_file, "Писать в файл")
                        .hint("Каждый запуск — новый файл в папке data\\logs рядом с программой. Включение запоминается.");
                    if self.log_to_file != before {
                        let target = self.log_to_file.then(crate::log::default_folder).flatten();
                        if let Err(error) = crate::log::write_to(target) {
                            self.log_to_file = false;
                            self.set_status(format!("Журнал не пишется в файл: {error}"), true);
                        }
                    }
                    if let Some(path) = crate::log::file() {
                        ui.add(egui::Label::new(egui::RichText::new(path.display().to_string()).weak()).truncate());
                    }
                });
                let filter = self.log_filter.to_lowercase();
                let shown: Vec<&crate::log::Line> = lines
                    .iter()
                    .filter(|l| !self.log_only_warnings || l.warning)
                    .filter(|l| filter.is_empty() || l.text.to_lowercase().contains(&filter))
                    .collect();
                ui.horizontal(|ui| {
                    if ui.button("Копировать").hint("Показанные строки — в буфер обмена").clicked() {
                        let text: Vec<String> = shown.iter().map(|l| format!("{:10.3} {}", l.at, l.text)).collect();
                        ui.ctx().copy_text(text.join("\n"));
                    }
                    if ui.button("Очистить").hint("Убрать строки из окна (файл не меняется)").clicked() {
                        crate::log::clear();
                    }
                });
                ui.separator();
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show_rows(ui, 16., shown.len(), |ui, range| {
                        for line in &shown[range] {
                            let text = egui::RichText::new(format!("{:9.3}  {}", line.at, line.text)).monospace().size(12.);
                            ui.label(if line.warning { text.color(Color32::from_rgb(255, 190, 120)) } else { text });
                        }
                    });
            });
        self.show_log &= open;
    }

    /// The black «Work-Tree» button under the top bar that opens the left
    /// block, drawn in the root layer without taking room, so windows and
    /// menus always cover it; the camera ignores the pointer over it
    /// (`camera_at`). Owner 2026-12-09: no grey strip behind it any more —
    /// the status line takes that row.
    pub(super) fn work_tree_strip(&mut self, root: &mut egui::Ui, width: f32) {
        let strip = egui::Rect::from_min_size(
            egui::pos2(0., TOP_BAR),
            egui::vec2((width * 0.405).max(160.), STRIP_HEIGHT),
        );
        self.strip_rect = egui::Rect::NOTHING;
        let mut child = root.new_child(
            egui::UiBuilder::new()
                .id_salt("work_tree_strip")
                .max_rect(strip.shrink2(egui::vec2(6., 2.))),
        );
        {
            let ui = &mut child;
            {
                {
                    ui.horizontal_centered(|ui| {
                        let text = RichText::new("             Work-Tree").color(Color32::from_rgb(235, 235, 240)).size(13.);
                        let fill = if self.show_tree {
                            Color32::from_rgb(110, 36, 44)
                        } else {
                            Color32::from_rgb(18, 18, 22)
                        };
                        let response = ui.add(egui::Button::new(text).fill(fill).min_size(egui::vec2(110., STRIP_HEIGHT - 6.)));
                        triangle(
                            ui.painter(),
                            egui::pos2(response.rect.left() + 13., response.rect.center().y),
                            4.5,
                            if self.show_tree { DOWN } else { RIGHT },
                            Color32::from_rgb(235, 235, 240),
                        );
                        // ADR-0068 §7: the version-control icon after the arrow.
                        if let Some(image) = self.icons.image(Icon::VersionControl, 18.) {
                            image.paint_at(
                                ui,
                                egui::Rect::from_center_size(
                                    egui::pos2(response.rect.left() + 33., response.rect.center().y),
                                    egui::vec2(18., 18.),
                                ),
                            );
                        }
                        #[cfg(test)]
                        {
                            self.tree_rect = response.rect;
                        }
                        self.strip_rect = response.rect.expand(2.);
                        if response
                            .hint("Work-Tree: структура сцены — узлы, порядок, вложенность; скрыть объект или пометить его цветом (только вид)")
                            .clicked()
                        {
                            self.show_tree = !self.show_tree;
                        }
                    });
                }
            }
        }
    }

    /// The left block (mirror of the right one): the scene tree with hide
    /// and colour-mark switches per node. View only; children follow.
    pub(super) fn work_tree_panel(&mut self, root: &mut egui::Ui) {
        egui::Panel::left("work_tree")
            .default_size(390.)
            .min_size(330.)
            .max_size(570.)
            .show(root, |ui| {
                ui.add_space(STRIP_HEIGHT + 4.);
                ui.horizontal(|ui| {
                    ui.strong("Work-Tree");
                    ui.weak(format!("узлов: {}", self.tree.rows.len()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!self.tree.hidden.is_empty() || !self.tree.tints.is_empty(), egui::Button::new("Сбросить").small())
                            .hint("Показать всё и снять цветные пометки")
                            .clicked()
                        {
                            self.tree.hidden.clear();
                            self.tree.tints.clear();
                            self.tree.rev += 1;
                        }
                    });
                });
                ui.weak("Глаз — скрыть или показать, квадрат — цветная пометка. Вложенные узлы следуют за родителем. Только вид: в файл не попадает.");
                ui.separator();
                if self.tree.rows.is_empty() {
                    ui.label("Модель не открыта");
                }
                let rows = self.tree.rows.len();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 24., rows, |ui, range| {
                    for index in range {
                        let (id, depth, label) = {
                            let row = &self.tree.rows[index];
                            (row.id, row.depth, row.label.clone())
                        };
                        ui.horizontal(|ui| {
                            ui.set_min_height(24.);
                            ui.add_space((depth.min(12) * 12) as f32);
                            let hidden = self.tree.hidden.contains(&id.0);
                            let (eye, response) = ui.allocate_exact_size(egui::vec2(20., 20.), egui::Sense::click());
                            // ADR-0068 §7: a hidden node shows the owner's crossed eye.
                            match self.icons.image(crate::icons::Icon::Hide, 18.).filter(|_| hidden) {
                                Some(image) => image.paint_at(ui, egui::Rect::from_center_size(eye.center(), egui::vec2(18., 18.))),
                                None => paint_eye(ui.painter(), eye.center(), !hidden, if response.hovered() { ui.visuals().strong_text_color() } else { ui.visuals().text_color() }),
                            }
                            if response.hint(if hidden { "Показать" } else { "Скрыть" }).clicked() {
                                if hidden {
                                    self.tree.hidden.remove(&id.0);
                                } else {
                                    self.tree.hidden.insert(id.0);
                                }
                                self.tree.rev += 1;
                            }
                            let tint = self.tree.tints.get(&id.0).copied();
                            let (square, response) = ui.allocate_exact_size(egui::vec2(18., 18.), egui::Sense::click());
                            match tint {
                                Some([r, g, b]) => ui.painter().rect_filled(square.shrink(2.), 3., Color32::from_rgb(r, g, b)),
                                None => ui.painter().rect_stroke(square.shrink(3.), 3., egui::Stroke::new(1., ui.visuals().weak_text_color()), egui::StrokeKind::Inside),
                            };
                            let response = response.hint("Цветная пометка");
                            egui::Popup::menu(&response).show(|ui| {
                                ui.horizontal(|ui| {
                                    for color in MARK_COLORS {
                                        let (r, response) = ui.allocate_exact_size(egui::vec2(20., 20.), egui::Sense::click());
                                        ui.painter().rect_filled(r, 3., Color32::from_rgb(color[0], color[1], color[2]));
                                        if response.clicked() {
                                            self.tree.tints.insert(id.0, color);
                                            self.tree.rev += 1;
                                        }
                                    }
                                    if ui.small_button("Без пометки").clicked() {
                                        self.tree.tints.remove(&id.0);
                                        self.tree.rev += 1;
                                    }
                                });
                            });
                            let name = if label.is_empty() { "Без имени".to_string() } else { label };
                            let text = if hidden { RichText::new(&name).weak() } else { RichText::new(&name) };
                            let response = ui.add_sized(
                                [ui.available_width(), 22.],
                                egui::Button::selectable(self.tree.is_selected(id), text).truncate(),
                            );
                            if response.hint(&name).clicked() {
                                // Shift adds, Ctrl removes, a plain click selects only this node.
                                let mods = ui.input(|i| i.modifiers);
                                if mods.ctrl {
                                    self.tree.select_remove(id);
                                } else if mods.shift {
                                    self.tree.select_add(id);
                                } else {
                                    self.tree.select_only(Some(id));
                                }
                            }
                        });
                    }
                });
            });
    }

    /// Undo / Redo with half-circle arrows in the viewport's bottom-right
    /// corner; a «Панель» button brings back a hidden right block.
    pub(super) fn corner_overlay(
        &mut self,
        context: &egui::Context,
        width: f32,
        loading: bool,
        actions: &mut Actions,
    ) {
        let scene = self.scene;
        if scene.width() < 200. || scene.height() < 80. {
            return;
        }
        let idle = !loading && self.edit.busy.is_none();
        let corner = egui::Area::new(egui::Id::new("undo_redo"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .fixed_pos(scene.right_bottom() - egui::vec2(10., 10.))
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    #[cfg(test)]
                    self.view_rects.clear();
                    // ADR-0068 §7: the fixed views under the owner's icon.
                    if let Some(image) = self.icons.image(Icon::Views, 24.) {
                        ui.add(image).hint("Фиксированные виды");
                    }
                    for view in crate::camera::View::ALL {
                        let response = ui
                            .add(
                                egui::Button::new(egui::RichText::new(view.label()).size(13.))
                                    .min_size(egui::vec2(0., 32.)),
                            )
                            .hint(view.hint());
                        #[cfg(test)]
                        self.view_rects.push((view, response.rect));
                        if response.clicked() {
                            actions.camera_view = Some(view);
                        }
                    }
                    ui.add_space(8.);
                    let undo = history_button(ui, idle && self.edit.can_undo, false).hint(
                        "Undo: отменить последнюю правку · Ctrl+Z. Ревизия всё равно увеличится.",
                    );
                    let redo = history_button(ui, idle && self.edit.can_redo, true)
                        .hint("Redo: повторить отменённую правку · Ctrl+Y");
                    #[cfg(test)]
                    {
                        self.undo_rect = undo.rect;
                        self.redo_rect = redo.rect;
                    }
                    actions.undo |= undo.clicked();
                    actions.redo |= redo.clicked();
                });
            });
        self.corner_rect = corner.response.rect;
        if !self.show_summary && width >= 680. {
            egui::Area::new(egui::Id::new("show_side"))
                .order(egui::Order::Foreground)
                .pivot(egui::Align2::RIGHT_TOP)
                .fixed_pos(scene.right_top() + egui::vec2(-10., 10.))
                .show(context, |ui| {
                    if ui.button("Панель").hint("Показать правую панель").clicked()
                    {
                        self.show_summary = true;
                    }
                });
        }
    }
}

/// An icon button with a half-circle arrow: left for Undo, right (mirrored)
/// for Redo.
fn history_button(ui: &mut egui::Ui, enabled: bool, redo: bool) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new("").min_size(egui::vec2(40., 32.)),
    );
    let color = if enabled {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let painter = ui.painter();
    let icon = response.rect.center() + egui::vec2(0., 2.);
    let flip = if redo { -1. } else { 1. };
    let r = 7.;
    // Upper half circle from the far side to the near side, ending in a
    // head that points down: ↶ for Undo, ↷ for Redo.
    let points: Vec<egui::Pos2> = (0..=14)
        .map(|i| {
            let a = std::f32::consts::PI * i as f32 / 14.;
            icon + egui::vec2(a.cos() * r * flip, -a.sin() * r)
        })
        .collect();
    let end = *points.last().expect("arc points");
    painter.add(egui::Shape::line(points, egui::Stroke::new(2., color)));
    triangle(painter, end + egui::vec2(0., 2.), 4.5, DOWN, color);
    response
}

/// An eye: open (shown) or crossed out (hidden).
fn paint_eye(painter: &egui::Painter, c: egui::Pos2, open: bool, color: Color32) {
    let stroke = egui::Stroke::new(1.4, color);
    let upper: Vec<egui::Pos2> = (0..=10)
        .map(|i| {
            let t = i as f32 / 10.;
            c + egui::vec2(-7. + 14. * t, -4.5 * (std::f32::consts::PI * t).sin())
        })
        .collect();
    let lower: Vec<egui::Pos2> = upper
        .iter()
        .map(|p| egui::pos2(p.x, 2. * c.y - p.y))
        .collect();
    painter.add(egui::Shape::line(upper, stroke));
    painter.add(egui::Shape::line(lower, stroke));
    if open {
        painter.circle_filled(c, 2.2, color);
    } else {
        painter.line_segment([c + egui::vec2(-6., 5.), c + egui::vec2(6., -5.)], stroke);
    }
}

/// 1234567 → «1 234 567» (thin spaces between thousands).
fn group_digits(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{2009}');
        }
        out.push(c);
    }
    out
}

/// ADR-0077 (F5): accessors (sparse), extensions, alpha modes, morph
/// targets by mesh and clips with their lengths. Long lists show their
/// first 40 entries.
fn file_facts(ui: &mut egui::Ui, document: &ad_document::AssetDocument) {
    const SHOWN: usize = 40;
    let list = |items: &[String]| {
        if items.is_empty() {
            "нет".to_owned()
        } else if items.len() > SHOWN {
            format!(
                "{}, … (ещё {})",
                items[..SHOWN].join(", "),
                items.len() - SHOWN
            )
        } else {
            items.join(", ")
        }
    };
    if let Some(f) = document.file_facts() {
        ui.label(format!(
            "Accessors: {}{}",
            group_digits(f.accessors),
            if f.sparse_accessors > 0 {
                format!(" · из них разреженных (sparse): {}", f.sparse_accessors)
            } else {
                String::new()
            }
        ));
        ui.label(format!(
            "Материалы: {} · OPAQUE {} · MASK {} · BLEND {}",
            f.materials, f.alpha_opaque, f.alpha_mask, f.alpha_blend
        ));
        ui.label(format!("Расширения: {}", list(&f.extensions_used)));
        if !f.extensions_required.is_empty() {
            ui.label(format!(
                "Обязательные расширения: {}",
                list(&f.extensions_required)
            ));
        }
        if !f.morph_meshes.is_empty() {
            ui.label(format!("Морф-цели ({} мешей):", f.morph_meshes.len()));
            for (mesh, names) in f.morph_meshes.iter().take(SHOWN) {
                ui.weak(format!("{mesh}: {}", list(names)));
            }
        }
    }
    let clips = document.animation_clips();
    if !clips.is_empty() {
        ui.label(format!("Анимации ({}):", clips.len()));
        for clip in clips.iter().take(SHOWN) {
            ui.weak(format!("{} · {:.2} с", clip.name, clip.duration));
        }
        if clips.len() > SHOWN {
            ui.weak(format!("… ещё {}", clips.len() - SHOWN));
        }
    }
}

#[cfg(test)]
mod digit_tests {
    #[test]
    fn thousands_are_grouped() {
        assert_eq!(super::group_digits(0), "0");
        assert_eq!(super::group_digits(999), "999");
        assert_eq!(super::group_digits(4903), "4\u{2009}903");
        assert_eq!(super::group_digits(1234567), "1\u{2009}234\u{2009}567");
    }
}
