//! «Здоровье» tab: analysis as swipeable finding cards and the repair list.
use crate::hint::Hint;
use crate::imports::PreparedAsset;
use egui::Color32;

/// A requested repair preview: source primitive and repair kind.
pub type PreviewRequest = (ad_document::MeshId, ad_heal::RepairKind);
/// Every visible preview button with its repair kind (used by UI tests).
pub type PreviewButtons = Vec<(ad_heal::RepairKind, egui::Rect)>;

/// Owner 14.12: where a repair preview slides out — at the height of the
/// card (or row) it was asked from, with that card's colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewAnchor {
    pub top: f32,
    pub accent: Option<Color32>,
}

/// Owner 14.12: the findings of every part, or only of the parts selected
/// in Work-Tree or on the model.
#[cfg_attr(not(test), derive(Default))]
pub struct PartFilter {
    /// The «Выбранная деталь» switch (kept while nothing is selected).
    pub on: bool,
    /// The selection this frame: its name and the primitives its nodes and
    /// their descendants draw; None when nothing is selected.
    pub selected: Option<(String, std::collections::BTreeSet<usize>)>,
    #[cfg(test)]
    pub all_rect: egui::Rect,
    #[cfg(test)]
    pub selected_rect: egui::Rect,
}
#[cfg(test)]
impl Default for PartFilter {
    fn default() -> Self {
        Self {
            on: false,
            selected: None,
            all_rect: egui::Rect::NOTHING,
            selected_rect: egui::Rect::NOTHING,
        }
    }
}
impl PartFilter {
    /// The primitives the cards are limited to, when the filter is on.
    pub fn active(&self) -> Option<&std::collections::BTreeSet<usize>> {
        self.selected
            .as_ref()
            .filter(|_| self.on)
            .map(|(_, set)| set)
    }
}

/// The name and the primitives of the selected nodes, their descendants
/// included (a selected group stands for its parts).
pub fn selected_parts(
    document: &ad_document::AssetDocument,
    nodes: &[ad_document::NodeId],
) -> Option<(String, std::collections::BTreeSet<usize>)> {
    let all = document.nodes();
    let first = nodes.iter().rev().find(|n| n.0 < all.len())?;
    let mut meshes = std::collections::BTreeSet::new();
    let mut seen = vec![false; all.len()];
    let mut pending: Vec<usize> = nodes.iter().map(|n| n.0).collect();
    while let Some(id) = pending.pop() {
        if id >= all.len() || std::mem::replace(&mut seen[id], true) {
            continue;
        }
        meshes.extend(all[id].meshes.iter().map(|m| m.0));
        pending.extend(all[id].children.iter().map(|c| c.0));
    }
    let name = &all[first.0].name;
    let name: String = if name.is_empty() {
        format!("узел #{}", first.0)
    } else {
        name.chars().filter(|c| !c.is_control()).take(40).collect()
    };
    let more = nodes.len().saturating_sub(1);
    Some((
        if more > 0 {
            format!("{name} и ещё {more}")
        } else {
            name
        },
        meshes,
    ))
}

/// «Находки: [все детали] [выбранная деталь]».
fn part_switch(ui: &mut egui::Ui, icons: &crate::icons::Icons, parts: &mut PartFilter) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Находки:");
        let active = parts.active().is_some();
        let icon = |ui: &mut egui::Ui, icon, on: bool, enabled: bool, text: &str| match icons
            .image(icon, 24.)
        {
            Some(image) => ui.add_enabled(enabled, egui::Button::image(image).selected(on)),
            None => ui.add_enabled(enabled, egui::Button::selectable(on, text)),
        };
        let all = icon(ui, crate::icons::Icon::AllParts, !active, true, "Все")
            .hint("Находки всех деталей модели");
        let selected = icon(
            ui,
            crate::icons::Icon::SelectedPart,
            active,
            parts.selected.is_some(),
            "Выбранная",
        )
        .hint(if parts.selected.is_some() {
            "Только находки выбранной детали (вложенные детали тоже). Системные карточки и итог остаются."
        } else {
            "Выберите деталь в Work-Tree или кликом по модели — тогда здесь останутся только её находки."
        });
        #[cfg(test)]
        {
            parts.all_rect = all.rect;
            parts.selected_rect = selected.rect;
        }
        if all.clicked() {
            parts.on = false;
        }
        if selected.clicked() {
            parts.on = true;
        }
        match (&parts.selected, active) {
            (Some((name, _)), true) => {
                ui.strong(name);
            }
            (None, _) if parts.on => {
                ui.weak("выберите деталь");
            }
            _ => {
                ui.weak("все детали");
            }
        }
    });
}

/// Which card's back is out (one at a time across the ribbons).
fn back_owner() -> egui::Id {
    egui::Id::new("card_back_owner")
}

/// Readable text of one finding.
pub struct Card {
    pub code: &'static str,
    pub label: &'static str,
    /// Owner 14.12: the label's first part, the card's title, and the rest,
    /// a short remark under it («могут быть намеренными»).
    pub title: &'static str,
    pub note: Option<&'static str>,
    /// Owner 14.12: how many elements, in words («1916 рёбер»).
    pub amount: String,
    pub severity: &'static str,
    pub metadata: String,
    pub samples: String,
    pub repair: Option<(ad_heal::RepairKind, &'static str)>,
}
pub fn card(finding: &ad_analysis::Finding) -> Card {
    let (code, label) = match finding.code {
        ad_analysis::Code::ZeroArea => ("G001", "Нулевая площадь треугольника"),
        ad_analysis::Code::DuplicateTriangle => ("G002", "Повторные треугольники · тот же обход"),
        ad_analysis::Code::UnusedVertex => ("G003", "Неиспользуемые вершины"),
        ad_analysis::Code::MissingNormals => (
            "G004",
            "Нормали отсутствуют · просмотр использует нормаль грани",
        ),
        ad_analysis::Code::ZeroNormal => ("G005", "Нулевые нормали"),
        ad_analysis::Code::BoundaryEdge => ("G006", "Граничные рёбра · могут быть намеренными"),
        ad_analysis::Code::HighIncidenceEdge => ("G007", "Рёбра с более чем двумя гранями"),
        ad_analysis::Code::DisconnectedComponents => (
            "G008",
            "Группы связности по индексам · могут быть намеренными",
        ),
        ad_analysis::Code::MissingUv0 => ("G009", "Исходный UV0 отсутствует"),
        ad_analysis::Code::ZeroUvArea => ("G010", "Нулевая UV-площадь"),
        ad_analysis::Code::OutsideUnitUv => ("G011", "UV вне 0…1 · могут быть намеренными"),
        ad_analysis::Code::DuplicateVertex => (
            "G012",
            "Точные дубли вершин · совпадают все атрибуты, веса костей и морфы",
        ),
    };
    let severity = if finding.severity == ad_analysis::Severity::Information {
        "Сведения"
    } else {
        "Замечание"
    };
    let repair = match finding.code {
        ad_analysis::Code::DuplicateTriangle => Some((
            ad_heal::RepairKind::DuplicateTriangles,
            "Полный расчёт удаления всех повторов этого исходного примитива. Модель не изменяется до «Применить».",
        )),
        ad_analysis::Code::ZeroArea => Some((
            ad_heal::RepairKind::DegenerateTriangles,
            "Полный расчёт удаления всех треугольников нулевой площади этого исходного примитива. Модель не изменяется до «Применить».",
        )),
        ad_analysis::Code::MissingNormals => Some((
            ad_heal::RepairKind::MissingNormals,
            "Полный расчёт нормалей для всех вершин этого исходного примитива по его граням. Модель не изменяется до «Применить».",
        )),
        ad_analysis::Code::ZeroNormal => Some((
            ad_heal::RepairKind::ZeroNormals,
            "Полный расчёт нулевых нормалей этого исходного примитива; авторские нормали сохраняются. Модель не изменяется до «Применить».",
        )),
        ad_analysis::Code::DuplicateVertex => Some((
            ad_heal::RepairKind::DuplicateVertices,
            "Полный расчёт объединения всех точных дублей вершин этого исходного примитива с проверкой топологии. Модель не изменяется до «Применить».",
        )),
        ad_analysis::Code::UnusedVertex => Some((
            ad_heal::RepairKind::UnusedVertices,
            "Полный расчёт удаления всех вершин, которые не использует ни один треугольник этого исходного примитива. Модель не изменяется до «Применить».",
        )),
        _ => None,
    };
    let samples = match &finding.samples {
        ad_analysis::Samples::Indices { element, indices } => format!(
            "{}: {indices:?} (с нуля, до 16 примеров)",
            match element {
                ad_analysis::Element::Vertex => "Вершины",
                ad_analysis::Element::Triangle => "Треугольники",
            }
        ),
        ad_analysis::Samples::Edges(pairs) => format!(
            "Рёбра: {} (пары вершин, с нуля)",
            pairs
                .iter()
                .map(|p| format!("{}–{}", p[0], p[1]))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        ad_analysis::Samples::Components(groups) => format!(
            "Группы: {}",
            groups
                .iter()
                .map(|g| format!(
                    "v{} (вершин {}, граней {})",
                    g.representative_vertex, g.vertices, g.triangles
                ))
                .collect::<Vec<_>>()
                .join("; ")
        ),
        ad_analysis::Samples::MissingUv { set } => {
            format!("Нет исходного TEXCOORD_{set}; канал материала не заменяет UV0")
        }
        ad_analysis::Samples::Uv {
            set,
            element,
            indices,
        } => format!(
            "TEXCOORD_{set} · {}: {indices:?} (с нуля)",
            match element {
                ad_analysis::Element::Vertex => "вершины",
                ad_analysis::Element::Triangle => "треугольники",
            }
        ),
    };
    let (title, note) = match label.split_once(" · ") {
        Some((title, note)) => (title, Some(note)),
        None => (label, None),
    };
    Card {
        code,
        label,
        title,
        note,
        amount: amount(finding),
        severity,
        metadata: format!(
            "Примитив #{} · количество {}",
            finding.mesh.0, finding.count
        ),
        samples,
        repair,
    }
}

/// The rule's code («G006») for file names and logs.
pub fn card_code(code: ad_analysis::Code) -> String {
    format!("G{:03}", code as usize + 1)
}

/// `n` with the Russian noun form for it: `[one, few, many]`
/// («1 ребро», «3 ребра», «11 рёбер»).
pub fn plural(n: usize, forms: [&str; 3]) -> String {
    let (ones, tens) = (n % 10, n % 100);
    let form = if ones == 1 && tens != 11 {
        forms[0]
    } else if (2..=4).contains(&ones) && !(12..=14).contains(&tens) {
        forms[1]
    } else {
        forms[2]
    };
    format!("{n} {form}")
}

/// Owner 14.12: a finding's size in words, the large line of its card.
fn amount(finding: &ad_analysis::Finding) -> String {
    const VERTICES: [&str; 3] = ["вершина", "вершины", "вершин"];
    const TRIANGLES: [&str; 3] = ["треугольник", "треугольника", "треугольников"];
    let forms = match &finding.samples {
        ad_analysis::Samples::Indices { element, .. }
        | ad_analysis::Samples::Uv { element, .. } => match element {
            ad_analysis::Element::Vertex => VERTICES,
            ad_analysis::Element::Triangle => TRIANGLES,
        },
        ad_analysis::Samples::Edges(_) => ["ребро", "ребра", "рёбер"],
        ad_analysis::Samples::Components(_) => ["группа", "группы", "групп"],
        ad_analysis::Samples::MissingUv { set } => return format!("UV{set} нет"),
    };
    plural(finding.count, forms)
}

/// State of the card carousel.
pub struct Carousel {
    /// The ribbon's place last frame (the arrows turn the hovered ribbon).
    area: egui::Rect,
    /// Owner 13.12: the number typed to go straight to a card.
    jump: String,
    #[cfg(test)]
    pub jump_rect: egui::Rect,
    #[cfg(test)]
    pub go_rect: egui::Rect,
    /// The card's rect last frame: the swipe area is registered under the
    /// card's buttons with it (ADR-0082, owner 13.12: a swipe area added
    /// after the buttons took their clicks).
    card: egui::Rect,
    pub index: usize,
    /// Horizontal drag of the current swipe, points.
    pub swipe: f32,
    #[cfg(test)]
    pub prev_rect: egui::Rect,
    #[cfg(test)]
    pub next_rect: egui::Rect,
    #[cfg(test)]
    pub card_rect: egui::Rect,
    #[cfg(test)]
    pub show_rect: egui::Rect,
    /// Owner 14.12: the «i» of the card and its back's rect when out.
    #[cfg(test)]
    pub back_rect: egui::Rect,
    #[cfg(test)]
    pub back_section: Option<egui::Rect>,
    /// Cards in the ribbon last frame (after the part filter).
    #[cfg(test)]
    pub count: usize,
}
impl Default for Carousel {
    fn default() -> Self {
        Self {
            area: egui::Rect::NOTHING,
            jump: String::new(),
            #[cfg(test)]
            jump_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            go_rect: egui::Rect::NOTHING,
            card: egui::Rect::NOTHING,
            index: 0,
            swipe: 0.,
            #[cfg(test)]
            prev_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            next_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            card_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            show_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            back_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            back_section: None,
            #[cfg(test)]
            count: 0,
        }
    }
}

/// Small filled triangle (◀ ▶ ▼) painted into `rect`; `dir` points the tip.
pub fn triangle(
    painter: &egui::Painter,
    center: egui::Pos2,
    size: f32,
    dir: egui::Vec2,
    color: Color32,
) {
    let d = dir.normalized();
    let n = egui::vec2(-d.y, d.x);
    painter.add(egui::Shape::convex_polygon(
        vec![
            center + d * size,
            center - d * size * 0.7 + n * size,
            center - d * size * 0.7 - n * size,
        ],
        color,
        egui::Stroke::NONE,
    ));
}
fn arrow_button(ui: &mut egui::Ui, enabled: bool, dir: egui::Vec2, hint: &str) -> egui::Response {
    let response = ui
        .add_enabled(
            enabled,
            egui::Button::new("").min_size(egui::vec2(34., 28.)),
        )
        .hint(hint);
    let color = if enabled {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    triangle(ui.painter(), response.rect.center(), 6., dir, color);
    response
}

/// «Анализ»: summary, coverage and one finding card at a time. Cards change
/// with the ◀ ▶ buttons, a horizontal swipe on the card, or the Left/Right
/// keys while the pointer is over the panel. Returns a requested preview.
#[allow(clippy::too_many_arguments)]
pub fn analysis(
    ui: &mut egui::Ui,
    asset: Option<&PreparedAsset>,
    icons: &crate::icons::Icons,
    carousels: &mut [Carousel; 3],
    can_preview: bool,
    buttons: &mut PreviewButtons,
    show: &mut Option<crate::scan::FindingKey>,
    scan: Option<&crate::scan::Scan>,
    scanning: Option<crate::scan::Level>,
    scan_request: &mut Option<crate::scan::Level>,
    anchor: &mut Option<PreviewAnchor>,
    parts: &mut PartFilter,
    picture: &mut crate::snapshot::CardPicture,
) -> Option<PreviewRequest> {
    let mut preview = None;
    ui.weak("Исходные примитивы, включая неактивные; каждый проверен один раз. Экземпляры и преобразования просмотра не учитываются. Ремонт не выполняется.");
    ui.separator();
    match asset.map(|a| (a.document(), a.diagnostics())) {
        None => {
            ui.label("Откройте модель для анализа.");
        }
        Some((document, Ok(report))) if report.matches(document) => {
            ui.strong(format!(
                "{} · {} примитивов · {} треугольников",
                document.name(),
                report.primitives,
                report.triangles
            ));
            if !report.is_complete() {
                ui.colored_label(
                    Color32::from_rgb(255, 190, 120),
                    "Анализ частичный. Сохранённые замечания доступны; часть проверок не завершена.",
                );
            }
            // Owner 13.12: opens beside the panel.
            crate::flyout::show(
                ui,
                "coverage",
                "Объём проверок",
                crate::flyout::Side::Left,
                icons.image(crate::icons::Icon::ServiceLog, crate::flyout::MINI_ICON),
                |ui| {
                    for c in &report.coverage {
                        let reason = match c.reason {
                            None => "завершено",
                            Some(ad_analysis::LimitReason::Findings) => "лимит результатов",
                            Some(ad_analysis::LimitReason::Scratch) => "лимит памяти",
                            Some(ad_analysis::LimitReason::Allocation) => "недостаточно памяти",
                            Some(ad_analysis::LimitReason::Unsupported) => {
                                ad_analysis::StreamGap::Uncovered.reason()
                            }
                            Some(ad_analysis::LimitReason::MorphTangents) => {
                                ad_analysis::StreamGap::MorphTangents.reason()
                            }
                        };
                        let label = coverage_text(c, report.primitives);
                        let detail = format!(
                            "{label}. Пропущенные примитивы: {:?}. Исключено граней с повторными индексами: {}. Первое ограничение: {}.",
                            c.omitted_samples().iter().map(|m| m.0).collect::<Vec<_>>(),
                            c.excluded_triangles,
                            reason
                        );
                        ui.add(egui::Label::new(label).truncate()).hint(detail);
                    }
                },
            );
            // ADR-0083: scanning by execution level, and the cards in three
            // ribbons (owner 13.12).
            level_buttons(ui, scan, scanning, scan_request);
            let Some(scan) =
                scan.filter(|s| s.document == document.id() && s.revision == document.revision())
            else {
                ui.weak("Карточки готовятся…");
                return preview;
            };
            part_switch(ui, icons, parts);
            // Owner 14.12: only the selected part's findings; cards about
            // the whole scan stay.
            let only = parts.active();
            let key = only.map(|set| set.iter().copied().collect::<Vec<_>>());
            let key_id = egui::Id::new("card_part_filter");
            if ui.ctx().data(|d| d.get_temp::<Option<Vec<usize>>>(key_id)) != Some(key.clone()) {
                for carousel in carousels.iter_mut() {
                    carousel.index = 0;
                }
                ui.ctx().data_mut(|d| d.insert_temp(key_id, key));
            }
            let ribbons = crate::scan::ribbons(scan);
            for (i, (title, all)) in [
                ("Глубокие и полные", &ribbons[0]),
                ("Быстрые и баланс", &ribbons[1]),
                ("Система", &ribbons[2]),
            ]
            .into_iter()
            .enumerate()
            {
                let cards: Vec<&crate::scan::ScanCard> = all
                    .iter()
                    .copied()
                    .filter(|c| match (only, c.finding) {
                        (Some(set), Some(key)) => set.contains(&key.mesh.0),
                        _ => true,
                    })
                    .collect();
                let carousel = &mut carousels[i];
                ui.push_id(("ribbon", i), |ui| {
                    ui.add_space(6.);
                    let findings = |cards: &[&crate::scan::ScanCard]| {
                        cards.iter().filter(|c| c.finding.is_some()).count()
                    };
                    let (kept, total) = (findings(&cards), findings(all));
                    if only.is_some() && total > 0 {
                        ui.horizontal(|ui| {
                            ui.strong(title);
                            ui.weak(format!("· находок детали {kept} из {total}"));
                        });
                    } else {
                        ui.strong(title);
                    }
                    if cards.is_empty() {
                        if only.is_some() && !all.is_empty() {
                            ui.weak("В выбранной детали находок нет.");
                        } else if i == 1 && !report.findings.is_empty() {
                            // Owner 14.12: after a deeper scan the findings
                            // were checked again and moved up.
                            ui.weak("Все находки перепроверены глубже — они в верхней ленте.");
                        } else if i == 1 {
                            // Wrapped, so a long line never widens the panel.
                            ui.horizontal_wrapped(|ui| {
                                let icon = if report.is_complete() {
                                    crate::icons::Icon::Ok
                                } else {
                                    crate::icons::Icon::Warning
                                };
                                if let Some(image) = icons.image(icon, 24.) {
                                    ui.add(image);
                                }
                                ui.label(empty_result_text(report));
                            });
                        } else {
                            ui.weak(if i == 0 {
                                "Карточек нет: запустите «Глубокий» или «Полный»."
                            } else {
                                "Системных карточек нет."
                            });
                        }
                        return;
                    }
                    if let Some(request) = ribbon(
                        ui,
                        &cards,
                        report,
                        document,
                        icons,
                        carousel,
                        can_preview,
                        buttons,
                        show,
                        anchor,
                        picture,
                    ) {
                        preview = Some(request);
                    }
                });
            }
        }
        Some((_, Err(error))) => {
            ui.colored_label(
                Color32::from_rgb(255, 190, 120),
                format!(
                    "Анализ не завершён: {}. Модель доступна для просмотра.",
                    error.message
                ),
            );
        }
        Some((_, Ok(_))) => {
            ui.label("Результат анализа устарел и скрыт.");
        }
    }
    ui.add_space(8.);
    ui.weak("Связность — по индексам, без склеивания позиций и подсчёта физических деталей. UV: наличие UV0, точная площадь, диапазон всех каналов. Перекрытия UV, ориентация, материалы и скелет не проверяются.");
    preview
}

/// ADR-0083: one ribbon of cards — arrows, a number field, swipes, the
/// card coloured by its level, «Показать на модели» and the repair preview
/// for a finding.
#[allow(clippy::too_many_arguments)]
fn ribbon(
    ui: &mut egui::Ui,
    cards: &[&crate::scan::ScanCard],
    report: &ad_analysis::Report,
    document: &ad_document::AssetDocument,
    icons: &crate::icons::Icons,
    carousel: &mut Carousel,
    can_preview: bool,
    buttons: &mut PreviewButtons,
    show: &mut Option<crate::scan::FindingKey>,
    anchor: &mut Option<PreviewAnchor>,
    picture: &mut crate::snapshot::CardPicture,
) -> Option<PreviewRequest> {
    let mut preview = None;
    let count = cards.len();
    #[cfg(test)]
    {
        carousel.count = count;
    }
    // The panel's edge, where the card's back slides out.
    let edge = ui.max_rect().left();
    carousel.index = carousel.index.min(count - 1);
    // This ribbon only (last frame's place), so the arrows turn the
    // ribbon under the pointer.
    let hovered = ui
        .ctx()
        .pointer_hover_pos()
        .is_some_and(|p| carousel.area.contains(p));
    let top = ui.cursor().top();
    ui.add_space(6.);
    ui.horizontal(|ui| {
        let prev = arrow_button(
            ui,
            carousel.index > 0,
            egui::vec2(-1., 0.),
            "Предыдущая карточка · стрелка влево или свайп вправо",
        );
        #[cfg(test)]
        {
            carousel.prev_rect = prev.rect;
        }
        if prev.clicked() {
            carousel.index -= 1;
        }
        // Owner 13.12: type a card's number and go straight to it
        // (Enter or «»»).
        ui.label("Карточка");
        let field_id = ui.id().with("card_jump");
        let editing = ui.ctx().memory(|m| m.has_focus(field_id));
        if !editing {
            carousel.jump = (carousel.index + 1).to_string();
        }
        let width = 10. + 9. * count.to_string().len() as f32;
        let field = ui
            .add(
                egui::TextEdit::singleline(&mut carousel.jump)
                    .id(field_id)
                    .desired_width(width)
                    .char_limit(7)
                    .horizontal_align(egui::Align::Center),
            )
            .hint(format!(
                "Номер карточки от 1 до {count}: впишите и нажмите Enter или «»»"
            ));
        carousel.jump.retain(|c| c.is_ascii_digit());
        ui.label(format!("из {count}"));
        let go = ui
            .add_enabled(count > 1, egui::Button::new("»"))
            .hint("Перейти к карточке с вписанным номером");
        #[cfg(test)]
        {
            carousel.jump_rect = field.rect;
            carousel.go_rect = go.rect;
        }
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (entered || go.clicked())
            && let Ok(number) = carousel.jump.parse::<usize>()
        {
            carousel.index = number.clamp(1, count) - 1;
            carousel.jump = (carousel.index + 1).to_string();
        }
        let next = arrow_button(
            ui,
            carousel.index + 1 < count,
            egui::vec2(1., 0.),
            "Следующая карточка · стрелка вправо или свайп влево",
        );
        #[cfg(test)]
        {
            carousel.next_rect = next.rect;
        }
        if next.clicked() {
            carousel.index += 1;
        }
    });
    if hovered && !ui.ctx().egui_wants_keyboard_input() {
        let (left, right) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
            )
        });
        if left && carousel.index > 0 {
            carousel.index -= 1;
        }
        if right && carousel.index + 1 < count {
            carousel.index += 1;
        }
    }
    let shown_card = cards[carousel.index];
    let finding = shown_card
        .finding
        .and_then(|key| key.find(report))
        .map(|(_, f)| f);
    let [r, g, b] = shown_card.level.color();
    let accent = Color32::from_rgb(r, g, b);
    // Swipe: a horizontal drag across the card turns it. Registered
    // before the card's widgets, so its buttons lie on top of it.
    let swipe = carousel.card.is_positive().then(|| {
        ui.interact(
            carousel.card,
            ui.id().with("card_swipe"),
            egui::Sense::drag(),
        )
    });
    let frame = egui::Frame::group(ui.style())
        .fill(ui.visuals().faint_bg_color)
        .stroke(egui::Stroke::new(1.5, accent))
        .corner_radius(8.)
        .inner_margin(12.);
    let back_id = ui.id().with("card_back");
    let owner = ui.ctx().data(|d| d.get_temp::<egui::Id>(back_owner()));
    let mut back_open = owner == Some(back_id);
    let card_top = ui.cursor().top();
    let shown = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        // Text selection would take the swipe drag.
        ui.style_mut().interaction.selectable_labels = false;
        ui.horizontal(|ui| {
            ui.colored_label(
                accent,
                egui::RichText::new(&shown_card.code).strong().size(18.),
            );
            if let Some(severity) = shown_card.severity {
                ui.label(severity);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.colored_label(
                    accent,
                    format!("{} {}", shown_card.level.mark(), shown_card.level.label()),
                )
                .hint(shown_card.level.hint());
            });
        });
        // Owner 14.12: the face reads at a glance — the title and the main
        // number large, the rest on the back.
        ui.add(
            egui::Label::new(egui::RichText::new(&shown_card.title).strong().size(16.)).wrap(),
        );
        if let Some(note) = &shown_card.note {
            ui.weak(note);
        }
        if !shown_card.headline.is_empty() {
            ui.add_space(2.);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&shown_card.headline)
                        .size(21.)
                        .strong()
                        .color(crate::accent::VALUE),
                )
                .wrap(),
            );
        }
        for line in &shown_card.front {
            if !line.is_empty() {
                ui.add(egui::Label::new(line).wrap());
            }
        }
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            // Owner 14.12: «i» at the bottom left turns the card over.
            if !shown_card.back.is_empty() {
                let hint = if back_open {
                    "Свернуть обратную сторону карточки"
                } else {
                    "Обратная сторона карточки: индексы, адрес в glTF, область в мире, отпечаток — всё полностью"
                };
                let turn = match icons.image(crate::icons::Icon::Details, 24.) {
                    Some(image) => ui.add(egui::Button::image(image).frame(false).selected(back_open)),
                    None => ui.add(egui::Button::selectable(back_open, "i")),
                }
                .hint(hint);
                #[cfg(test)]
                {
                    carousel.back_rect = turn.rect;
                }
                if turn.clicked() {
                    back_open = !back_open;
                }
            }
            // ADR-0082 (review A): every element on the model.
            if let Some(key) = shown_card.finding {
                let shown = ui
                    .button("Показать на модели")
                    .hint("Подсветить все элементы находки во всех экземплярах детали (до 200 000); камера только поворачивается к ней.");
                #[cfg(test)]
                {
                    carousel.show_rect = shown.rect;
                }
                if shown.clicked() {
                    *show = Some(key);
                }
            }
            let repair = finding.and_then(|f| card(f).repair.map(|r| (f, r)));
            if let Some((finding, (kind, hint))) = repair {
                let allowed = kind.allowed_on(document);
                let button = ui
                    .add_enabled(
                        can_preview && allowed,
                        egui::Button::new("Предпросмотр ремонта…"),
                    )
                    .hint(repair_hint(hint, allowed));
                buttons.push((kind, button.rect));
                if button.clicked() {
                    preview = Some((finding.mesh, kind));
                    *anchor = Some(PreviewAnchor {
                        top: card_top,
                        accent: Some(accent),
                    });
                    // The preview comes out where the back was.
                    back_open = false;
                }
            } else if finding.is_some() {
                ui.weak("без авто-ремонта")
                    .hint("Автоматического ремонта для этого правила нет.");
            }
        });
    });
    // Owner 14.12: the back slides out to the left, like «Объём проверок».
    let mut out = back_open && !shown_card.back.is_empty();
    let was_out = out;
    let section = crate::flyout::slide(
        ui.ctx(),
        back_id,
        crate::flyout::Place {
            edge,
            top: card_top,
            side: crate::flyout::Side::Left,
        },
        &mut out,
        &format!("{} · {}", shown_card.code, shown_card.title),
        Some(accent),
        |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    accent,
                    format!("{} {}", shown_card.level.mark(), shown_card.level.label()),
                );
                if let Some(severity) = shown_card.severity {
                    ui.label(format!("· {severity}"));
                }
            });
            ui.weak(shown_card.level.hint());
            // Plan step 4: the finding on the model, drawn without a window.
            if let Some(key) = shown_card.finding {
                picture.want = Some(key);
                ui.add_space(4.);
                let size = egui::vec2(
                    crate::snapshot::WIDTH as f32,
                    crate::snapshot::HEIGHT as f32,
                ) * (ui.available_width().min(crate::snapshot::WIDTH as f32)
                    / crate::snapshot::WIDTH as f32);
                match &picture.shown {
                    Some((shown, revision, texture))
                        if *shown == key && *revision == document.revision() =>
                    {
                        ui.add(egui::Image::new(texture).fit_to_exact_size(size))
                            .hint("Снимок без окна: деталь, элементы находки поверх в цвете подсветки; то, что закрывало находку, срезано.");
                        let save = ui
                            .button("Сохранить снимок…")
                            .hint("Записать этот снимок в файл PNG. Модель не изменяется.");
                        #[cfg(test)]
                        {
                            picture.save_rect = Some(save.rect);
                        }
                        picture.save |= save.clicked();
                    }
                    _ => {
                        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        ui.painter()
                            .rect_filled(rect, 4., ui.visuals().extreme_bg_color);
                        ui.put(rect, egui::Spinner::new());
                    }
                }
            }
            ui.add_space(4.);
            for line in &shown_card.back {
                ui.add(egui::Label::new(line).wrap());
            }
        },
    );
    #[cfg(test)]
    {
        carousel.back_section = section;
    }
    let _ = section;
    if was_out && !out {
        back_open = false;
    }
    ui.ctx().data_mut(|d| {
        if back_open {
            d.insert_temp(back_owner(), back_id);
        } else if owner == Some(back_id) {
            d.remove::<egui::Id>(back_owner());
        }
    });
    #[cfg(test)]
    {
        carousel.card_rect = shown.response.rect;
    }
    carousel.card = shown.response.rect;
    if let Some(swipe) = swipe {
        if swipe.dragged() {
            carousel.swipe += swipe.drag_delta().x;
        }
        if swipe.drag_stopped() {
            if carousel.swipe <= -60. && carousel.index + 1 < count {
                carousel.index += 1;
            } else if carousel.swipe >= 60. && carousel.index > 0 {
                carousel.index -= 1;
            }
            carousel.swipe = 0.;
        }
    }
    // Position dots (at most 15, the current one bright).
    let dots = count.min(15);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 14.), egui::Sense::hover());
    let first = carousel.index.saturating_sub(dots / 2).min(count - dots);
    for i in 0..dots {
        let x = rect.center().x + (i as f32 - (dots as f32 - 1.) / 2.) * 12.;
        let current = first + i == carousel.index;
        ui.painter().circle_filled(
            egui::pos2(x, rect.center().y),
            if current { 4. } else { 2.5 },
            if current {
                accent
            } else {
                ui.visuals().weak_text_color()
            },
        );
    }

    carousel.area = egui::Rect::from_min_max(
        egui::pos2(ui.min_rect().left(), top),
        egui::pos2(ui.max_rect().right(), ui.cursor().top()),
    );
    preview
}

/// ADR-0083: the four scan buttons, coloured by level, and what ran last.
fn level_buttons(
    ui: &mut egui::Ui,
    scan: Option<&crate::scan::Scan>,
    scanning: Option<crate::scan::Level>,
    request: &mut Option<crate::scan::Level>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Сканировать:");
        for level in crate::scan::Level::SCANS {
            let [r, g, b] = level.color();
            let color = Color32::from_rgb(r, g, b);
            let running = scanning == Some(level);
            let button = egui::Button::new(
                egui::RichText::new(format!("{} {}", level.mark(), level.label())).color(color),
            )
            .stroke(egui::Stroke::new(1.5, color))
            .selected(scan.is_some_and(|s| s.level == level));
            let response = ui
                .add_enabled(scanning.is_none(), button)
                .hint(level.hint());
            if response.clicked() {
                *request = Some(level);
            }
            if running {
                ui.spinner();
            }
        }
    });
    if let Some(scan) = scan {
        ui.weak(format!(
            "Последнее сканирование: {} {} · {} · карточек {}",
            scan.level.mark(),
            scan.level.label(),
            scan.took(),
            scan.cards.len()
        ));
    }
}

/// ADR-0070 §3a: why a repair is off on a model with a skin, clips or
/// morph targets.
fn repair_hint(hint: &str, allowed: bool) -> String {
    if allowed {
        hint.to_owned()
    } else {
        format!(
            "{hint}\n\nУ модели со скином, клипами или морф-целями пока доступны только ремонты треугольников (G001, G002): они не меняют вершины, веса и морфы."
        )
    }
}

/// «Ремонт»: every finding that has a repair, with its preview button.
pub fn repairs(
    ui: &mut egui::Ui,
    asset: Option<&PreparedAsset>,
    can_preview: bool,
    buttons: &mut PreviewButtons,
    anchor: &mut Option<PreviewAnchor>,
) -> Option<PreviewRequest> {
    let mut preview = None;
    match asset.map(|a| (a.document(), a.diagnostics())) {
        Some((document, Ok(report))) if report.matches(document) => {
            let mut any = false;
            for (i, finding) in report.findings.iter().enumerate() {
                let text = card(finding);
                let Some((kind, hint)) = text.repair else {
                    continue;
                };
                any = true;
                ui.push_id(i, |ui| {
                    egui::Frame::group(ui.style())
                        .corner_radius(6.)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("{} · {}", text.code, text.label))
                                        .strong(),
                                )
                                .truncate(),
                            );
                            ui.horizontal(|ui| {
                                ui.label(&text.metadata);
                                let allowed = kind.allowed_on(document);
                                let button = ui
                                    .add_enabled(
                                        can_preview && allowed,
                                        egui::Button::new("Предпросмотр…").small(),
                                    )
                                    .hint(repair_hint(hint, allowed));
                                buttons.push((kind, button.rect));
                                if button.clicked() {
                                    preview = Some((finding.mesh, kind));
                                    *anchor = Some(PreviewAnchor {
                                        top: button.rect.top() - 30.,
                                        accent: None,
                                    });
                                }
                            });
                        });
                });
            }
            if !any {
                ui.label("Ремонтируемых замечаний нет.");
            }
        }
        None => {
            ui.label("Откройте модель, чтобы увидеть доступные ремонты.");
        }
        _ => {
            ui.label("Список ремонтов появится после завершённого анализа.");
        }
    }
    preview
}

fn coverage_text(c: &ad_analysis::Coverage, total: usize) -> String {
    format!(
        "G{:03}: проверено {}/{} · неприменимо {} · пропущено {}",
        c.code as usize + 1,
        c.completed_primitives,
        total,
        c.not_applicable_primitives,
        c.omitted_primitives
    )
}

fn empty_result_text(report: &ad_analysis::Report) -> &'static str {
    if report.is_complete() {
        "По выполненным проверкам замечаний нет. Полная пригодность модели не оценивалась."
    } else {
        "Сохранённых замечаний нет. Часть проверок не завершена; это не оценка пригодности модели."
    }
}

#[cfg(test)]
mod tests {
    /// Owner 14.12: the card's large number reads in words.
    #[test]
    fn amounts_take_the_russian_noun_form() {
        let forms = ["ребро", "ребра", "рёбер"];
        for (n, text) in [
            (1, "1 ребро"),
            (3, "3 ребра"),
            (5, "5 рёбер"),
            (11, "11 рёбер"),
            (12, "12 рёбер"),
            (21, "21 ребро"),
            (22, "22 ребра"),
            (1916, "1916 рёбер"),
        ] {
            assert_eq!(super::plural(n, forms), text);
        }
    }
    #[test]
    fn coverage_labels_distinguish_checked_not_applicable_and_omitted_primitives() {
        let doc = ad_formats::import_glb(
            std::sync::Arc::from(
                include_bytes!("../../../tests/fixtures/UV_Checker.glb").as_slice(),
            ),
            "uv".into(),
            ad_document::DocumentId(1),
            Default::default(),
            &Default::default(),
        )
        .unwrap();
        let full = ad_analysis::analyze(&doc, Default::default(), &Default::default()).unwrap();
        let text = super::coverage_text(&full.coverage[ad_analysis::Code::ZeroUvArea as usize], 3);
        assert_eq!(text, "G010: проверено 2/3 · неприменимо 1 · пропущено 0");
        let partial = ad_analysis::analyze(
            &doc,
            ad_analysis::Limits {
                findings: 0,
                ..Default::default()
            },
            &Default::default(),
        )
        .unwrap();
        let text =
            super::coverage_text(&partial.coverage[ad_analysis::Code::ZeroUvArea as usize], 3);
        assert_eq!(text, "G010: проверено 1/3 · неприменимо 1 · пропущено 1");
    }
    #[test]
    fn missing_findings_after_result_limit_are_never_presented_as_healthy() {
        let doc = ad_formats::import_glb(
            std::sync::Arc::from(
                &include_bytes!("../../../tests/fixtures/Geometry_Findings.glb")[..],
            ),
            "test".into(),
            ad_document::DocumentId(1),
            ad_document::ImportLimits::default(),
            &ad_document::Cancellation::default(),
        )
        .unwrap();
        let report = ad_analysis::analyze(
            &doc,
            ad_analysis::Limits {
                findings: 0,
                ..Default::default()
            },
            &ad_document::Cancellation::default(),
        )
        .unwrap();
        assert!(report.findings.is_empty());
        assert!(!report.is_complete());
        assert!(super::empty_result_text(&report).contains("не завершена"));
    }
}
