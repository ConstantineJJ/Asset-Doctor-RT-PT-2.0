//! ADR-0083: scanning a model at an execution level (MedicBase
//! `00_Execution_Levels_and_Cards.md`, owner 2026-11-22/13.12). The level
//! is how deep a check went — its colour — not how bad a finding is (that
//! stays «Замечание» / «Сведения»).
//!
//! - Fast (1): the native analysis — counts and up to 16 examples.
//! - Balanced (2): each finding localised — its part, instances, glTF
//!   address, the world area of all its elements, its fingerprint.
//! - Deep (3): cross-checks by coinciding positions (seams versus real
//!   edges and their loops, parts by positions) and «not run» cards for the
//!   tests AD does not have yet.
//! - Full (4): everything, a second analysis compared finding by finding,
//!   and a report of what was not covered.
//! - System (0): about the analyser and the loader, never about the model.
use crate::diagnostic_ui;
use ad_analysis::{Code, Finding, Report, Samples, SetDigest};
use ad_document::{AssetDocument, AssetResult, Cancellation, DocumentId, GeometrySnapshot, MeshId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    System,
    Fast,
    Balanced,
    Deep,
    Full,
}
impl Level {
    pub const SCANS: [Level; 4] = [Level::Fast, Level::Balanced, Level::Deep, Level::Full];
    pub fn number(self) -> u8 {
        self as u8
    }
    pub fn label(self) -> &'static str {
        match self {
            Level::System => "Системный",
            Level::Fast => "Быстрый",
            // Owner 14.12: short names, so the buttons take less room.
            Level::Balanced => "Баланс",
            Level::Deep => "Глубокий",
            Level::Full => "Полный",
        }
    }
    /// The level's mark (MedicBase: `01`, lightning, scales, magnifier,
    /// clipboard).
    pub fn mark(self) -> &'static str {
        match self {
            Level::System => "01",
            Level::Fast => "⚡",
            Level::Balanced => "⚖",
            Level::Deep => "🔍",
            Level::Full => "📋",
        }
    }
    /// MedicBase's proposed tokens (system #80868B, fast #2EAD61, balanced
    /// #3E83D8, deep #E99832, full #D94C50).
    pub fn color(self) -> [u8; 3] {
        match self {
            Level::System => [0x80, 0x86, 0x8B],
            Level::Fast => [0x2E, 0xAD, 0x61],
            Level::Balanced => [0x3E, 0x83, 0xD8],
            Level::Deep => [0xE9, 0x98, 0x32],
            Level::Full => [0xD9, 0x4C, 0x50],
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Level::System => "Сведения об анализаторе и загрузчике, не о модели.",
            Level::Fast => "Первичный скрининг: все правила G001–G012, счётчики и до 16 примеров.",
            Level::Balanced => {
                "Плюс локализация каждой находки: деталь, экземпляры, адрес glTF, область всех элементов в мире, отпечаток."
            }
            Level::Deep => {
                "Плюс перекрёстные проверки по совпадающим позициям: швы и настоящие края, их контуры, детали по позициям. Тесты, которых в AD ещё нет, помечены «не выполнено»."
            }
            Level::Full => {
                "Всё, повторный анализ с поштучной сверкой находок и отчёт о непокрытом."
            }
        }
    }
}

/// A finding a card speaks about, found again in the current report by its
/// rule, primitive, UV set and element set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindingKey {
    pub code: Code,
    pub mesh: MeshId,
    pub uv: Option<u32>,
    pub set: SetDigest,
}
impl FindingKey {
    pub fn of(f: &Finding) -> Self {
        Self {
            code: f.code,
            mesh: f.mesh,
            uv: match &f.samples {
                Samples::Uv { set, .. } | Samples::MissingUv { set } => Some(*set),
                _ => None,
            },
            set: f.set,
        }
    }
    pub fn find<'a>(&self, report: &'a Report) -> Option<(usize, &'a Finding)> {
        report
            .findings
            .iter()
            .enumerate()
            .find(|(_, f)| FindingKey::of(f) == *self)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScanCard {
    pub level: Level,
    /// «G006», «SYS», «НЕ ВЫПОЛНЕНО», «СВЕРКА»…
    pub code: String,
    pub title: String,
    /// Owner 14.12: a short remark under the title («могут быть
    /// намеренными»).
    pub note: Option<String>,
    /// «Замечание» / «Сведения» for a finding; None otherwise.
    pub severity: Option<&'static str>,
    /// Owner 14.12: the main fact, drawn large («1916 рёбер»).
    pub headline: String,
    /// The face of the card: plain words about the model.
    pub front: Vec<String>,
    /// Owner 14.12: the back of the card, opened with «i» — indices,
    /// addresses, fingerprints, the world area; nothing shortened.
    pub back: Vec<String>,
    pub finding: Option<FindingKey>,
}
impl ScanCard {
    /// A card that is all face: one plain line, no back.
    fn plain(level: Level, code: &str, title: &str, line: String) -> Self {
        Self {
            level,
            code: code.into(),
            title: title.into(),
            note: None,
            severity: None,
            headline: String::new(),
            front: vec![line],
            back: Vec::new(),
            finding: None,
        }
    }
}

pub struct Scan {
    pub document: DocumentId,
    pub revision: u64,
    pub level: Level,
    pub cards: Vec<ScanCard>,
    pub millis: u128,
}

impl Scan {
    /// How long the scan took, readable at any size: "35 мс", "1.4 с".
    pub fn took(&self) -> String {
        if self.millis < 1000 {
            format!("{} мс", self.millis)
        } else {
            format!("{:.1} с", self.millis as f64 / 1000.)
        }
    }
}

fn finding_card(f: &Finding, level: Level) -> ScanCard {
    let text = diagnostic_ui::card(f);
    ScanCard {
        level,
        code: text.code.to_owned(),
        title: text.title.to_owned(),
        note: text.note.map(str::to_owned),
        severity: Some(text.severity),
        headline: text.amount,
        // Balanced names the part instead.
        front: vec![format!("Примитив #{}", f.mesh.0)],
        back: vec![
            format!("{} · {}", text.code, text.label),
            text.metadata,
            text.samples,
        ],
        finding: Some(FindingKey::of(f)),
    }
}

/// System cards: the analyser's coverage gaps and what the loader noted.
fn system_cards(document: &AssetDocument, report: &Report) -> Vec<ScanCard> {
    let mut cards = Vec::new();
    let gaps: Vec<String> = report
        .coverage
        .iter()
        .filter(|c| !c.is_complete())
        .map(|c| {
            format!(
                "G{:03}: пропущено примитивов {} · причина: {}",
                c.code as usize + 1,
                c.omitted_primitives,
                match c.reason {
                    None => "не все проверены",
                    Some(ad_analysis::LimitReason::Findings) => "лимит результатов",
                    Some(ad_analysis::LimitReason::Scratch) => "лимит памяти",
                    Some(ad_analysis::LimitReason::Allocation) => "недостаточно памяти",
                    Some(ad_analysis::LimitReason::Unsupported) => "данные нельзя сравнить",
                    Some(ad_analysis::LimitReason::MorphTangents) => "морфы двигают касательные",
                }
            )
        })
        .collect();
    if !gaps.is_empty() {
        cards.push(ScanCard {
            headline: format!("Не дошли до конца: {}", gaps.len()),
            back: gaps,
            ..ScanCard::plain(
                Level::System,
                "SYS",
                "Анализ неполный",
                "Это сведения об анализаторе, а не дефект модели: «чисто» о пропущенном не утверждается.".into(),
            )
        });
    }
    if let Some(facts) = document.file_facts() {
        if facts.sparse_accessors > 0 {
            cards.push(ScanCard {
                back: vec![format!(
                    "Accessors с sparse: {} из {}.",
                    facts.sparse_accessors, facts.accessors
                )],
                ..ScanCard::plain(
                    Level::System,
                    "SYS",
                    "Загрузчик: разреженные данные",
                    "Распакованы при загрузке; анализ видит обычные массивы.".into(),
                )
            });
        }
        let shown = [
            "KHR_lights_punctual",
            "KHR_materials_emissive_strength",
            "KHR_texture_transform",
        ];
        let unsupported: Vec<&str> = facts
            .extensions_used
            .iter()
            .map(String::as_str)
            .filter(|e| !shown.contains(e))
            .collect();
        if !unsupported.is_empty() {
            cards.push(ScanCard {
                headline: crate::diagnostic_ui::plural(
                    unsupported.len(),
                    ["расширение", "расширения", "расширений"],
                ),
                back: vec![format!("Файл использует: {}.", unsupported.join(", "))],
                ..ScanCard::plain(
                    Level::System,
                    "SYS",
                    "Загрузчик: расширения не показываются",
                    "Геометрия прочитана; эти свойства материалов вьюпорт не отображает и анализ не проверяет.".into(),
                )
            });
        }
    }
    cards
}

/// The green summary shown when there is no system card.
fn summary_card(report: &Report, level: Level) -> ScanCard {
    let warnings = report
        .findings
        .iter()
        .filter(|f| f.severity == ad_analysis::Severity::Warning)
        .count();
    ScanCard {
        headline: format!(
            "Замечаний {} · сведений {}",
            warnings,
            report.findings.len() - warnings
        ),
        back: vec![
            format!(
                "Примитивов {}, треугольников {}.",
                report.primitives, report.triangles
            ),
            format!("Карточек находок: {}.", report.findings.len()),
        ],
        ..ScanCard::plain(
            Level::Fast,
            "ИТОГ",
            "Системных замечаний нет",
            format!(
                "Сканирование «{}»: все правила дошли до конца.",
                level.label()
            ),
        )
    }
}

/// The Fast scan from the report the program already has.
pub fn fast(document: &AssetDocument, report: &Report) -> Scan {
    let mut cards: Vec<ScanCard> = report
        .findings
        .iter()
        .map(|f| finding_card(f, Level::Fast))
        .collect();
    cards.extend(system_cards(document, report));
    if !cards.iter().any(|c| c.level == Level::System) {
        cards.push(summary_card(report, Level::Fast));
    }
    Scan {
        document: document.id(),
        revision: document.revision(),
        level: Level::Fast,
        cards,
        millis: 0,
    }
}

/// Runs a scan at `level` (Fast included) on the document and its shown
/// scene.
pub fn run(
    document: &AssetDocument,
    snapshot: &GeometrySnapshot,
    level: Level,
    cancel: &Cancellation,
) -> AssetResult<Scan> {
    let started = std::time::Instant::now();
    let report = ad_analysis::analyze(document, Default::default(), cancel)?;
    let mut scan = fast(document, &report);
    scan.level = level;
    // The green summary stays in the bottom ribbon but names the scan
    // that actually ran.
    if let Some(card) = scan.cards.iter_mut().find(|c| c.code == "ИТОГ") {
        *card = summary_card(&report, level);
    }
    if level >= Level::Balanced {
        for card in scan.cards.iter_mut() {
            let Some(key) = card.finding else { continue };
            let Some((_, finding)) = key.find(&report) else {
                continue;
            };
            cancel.check()?;
            card.level = Level::Balanced;
            let (front, back) = localise(document, snapshot, finding, cancel)?;
            card.front = front;
            card.back.extend(back);
        }
    }
    if level >= Level::Deep {
        let mut checked = std::collections::HashMap::new();
        for card in scan.cards.iter_mut() {
            let Some(key) = card.finding else { continue };
            if !matches!(
                key.code,
                Code::BoundaryEdge | Code::HighIncidenceEdge | Code::DisconnectedComponents
            ) {
                continue;
            }
            cancel.check()?;
            let cross: &PositionTopology = match checked.entry(key.mesh.0) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(position_topology(document, key.mesh, cancel)?)
                }
            };
            card.level = Level::Deep;
            let (front, back) = match key.code {
                Code::BoundaryEdge => (
                    format!(
                        "Швов {} · настоящих краёв {} · контуров {}",
                        cross.seams, cross.real_edges, cross.loops
                    ),
                    "Глубокий, по совпадающим позициям: шов — граница по индексам, где поверхность замкнута (разрез по UV или нормалям); настоящий край открыт и по позициям, такие края складываются в контуры.",
                ),
                Code::HighIncidenceEdge => (
                    format!(
                        "По позициям рёбер с тремя и более гранями: {}",
                        cross.high_edges
                    ),
                    "Глубокий: рёбра сравниваются по совпадающим позициям, а не по индексам.",
                ),
                _ => (
                    format!(
                        "Деталей по позициям: {} (по индексам: {})",
                        cross.position_components, cross.index_components
                    ),
                    "Глубокий: группы, которые касаются друг друга совпадающими позициями, считаются одной деталью.",
                ),
            };
            card.front.push(front);
            card.back.push(back.into());
        }
        for (title, why) in [
            (
                "Самопересечения",
                "В AD пока нет теста самопересечений; результат не утверждается ни в какую сторону.",
            ),
            (
                "Проверка с нескольких ракурсов",
                "Снимков модели без окна и их сравнения в AD пока нет.",
            ),
            (
                "Перекрытия UV",
                "Перекрытия и плотность развёртки AD пока не проверяет.",
            ),
        ] {
            scan.cards.push(ScanCard::plain(
                Level::Deep,
                "НЕ ВЫПОЛНЕНО",
                title,
                why.into(),
            ));
        }
    }
    if level >= Level::Full {
        let again = ad_analysis::analyze(document, Default::default(), cancel)?;
        let same = report
            .findings
            .iter()
            .filter(|f| {
                again
                    .findings
                    .iter()
                    .any(|g| FindingKey::of(g) == FindingKey::of(f) && g.count == f.count)
            })
            .count();
        for card in scan.cards.iter_mut().filter(|c| c.finding.is_some()) {
            card.level = Level::Full;
        }
        scan.cards.push(ScanCard {
            headline: format!("Совпало {same} из {}", report.findings.len()),
            back: vec!["Находки сравниваются поштучно: правило, деталь, число элементов и хэш их множества.".into()],
            ..ScanCard::plain(
                Level::Full,
                "СВЕРКА",
                "Повторный анализ",
                format!(
                    "Новых во втором проходе: {}.",
                    again.findings.len().saturating_sub(same)
                ),
            )
        });
        let mut back = vec!["По правилам:".to_owned()];
        for c in &report.coverage {
            back.push(format!(
                "G{:03}: проверено {} · неприменимо {} · пропущено {}",
                c.code as usize + 1,
                c.completed_primitives,
                c.not_applicable_primitives,
                c.omitted_primitives
            ));
        }
        let gaps = report.coverage.iter().filter(|c| !c.is_complete()).count();
        scan.cards.push(ScanCard {
            headline: if gaps == 0 {
                format!("Проверены все правила: {}", report.coverage.len())
            } else {
                format!("Не до конца: правил {gaps}")
            },
            front: vec![
                format!(
                    "Примитивов {}, треугольников {}.",
                    report.primitives, report.triangles
                ),
                "Не выполнено: самопересечения, проверка с нескольких ракурсов, перекрытия UV (см. оранжевые карточки).".into(),
            ],
            back,
            ..ScanCard::plain(Level::Full, "ОХВАТ", "Что покрыто и что нет", String::new())
        });
    }
    scan.millis = started.elapsed().as_millis();
    Ok(scan)
}

/// Balanced: where a finding is — the part on the card's face; the glTF
/// address, the world area and the fingerprint on its back.
fn localise(
    document: &AssetDocument,
    snapshot: &GeometrySnapshot,
    finding: &Finding,
    cancel: &Cancellation,
) -> AssetResult<(Vec<String>, Vec<String>)> {
    let mut back = Vec::new();
    let draws: Vec<_> = snapshot
        .draws
        .iter()
        .filter(|d| d.mesh == finding.mesh)
        .collect();
    let mut names: Vec<String> = draws
        .iter()
        .filter_map(|d| document.nodes().get(d.node.0))
        .map(|n| {
            if n.name.is_empty() {
                "(без имени)".to_owned()
            } else {
                n.name
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(60)
                    .collect()
            }
        })
        .collect();
    names.dedup();
    if let Some(a) = document.file_primitive(finding.mesh) {
        back.push(format!(
            "glTF: meshes[{}].primitives[{}] (AD #{})",
            a.mesh, a.primitive, finding.mesh.0
        ));
    }
    if draws.is_empty() {
        return Ok((
            vec![format!(
                "Деталь не показана в сцене (неактивный примитив #{})",
                finding.mesh.0
            )],
            back,
        ));
    }
    let shown = names.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    let front = vec![format!(
        "Деталь: {shown}{} · экземпляров {}",
        if names.len() > 3 { ", …" } else { "" },
        draws.len()
    )];
    if names.len() > 3 {
        back.push(format!("Все детали: {}", names.join(", ")));
    }
    if let Ok(focus) = crate::finding_focus::build_on(document, snapshot, finding, cancel)
        && let Some(b) = focus.bounds
    {
        let c: [f32; 3] = std::array::from_fn(|i| (b.min[i] + b.max[i]) * 0.5);
        back.push(format!(
            "Область в мире: центр ({:.3}, {:.3}, {:.3}) м · размер {:.3} × {:.3} × {:.3} м",
            c[0],
            c[1],
            c[2],
            b.max[0] - b.min[0],
            b.max[1] - b.min[1],
            b.max[2] - b.min[2]
        ));
    }
    if let Ok(print) = ad_analysis::fingerprint(&document.view(), finding) {
        back.push(format!("Отпечаток: {print}"));
    }
    back.push(format!("Множество элементов: {}", finding.set.text()));
    Ok((front, back))
}

/// Deep: the primitive's topology with coinciding positions joined.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PositionTopology {
    /// Index-boundary edges whose positions meet another face (seams).
    pub seams: usize,
    /// Edges that stay boundary by positions, and the loops they form.
    pub real_edges: usize,
    pub loops: usize,
    /// Edges with three or more faces by positions.
    pub high_edges: usize,
    pub index_components: usize,
    pub position_components: usize,
}

pub fn position_topology(
    document: &AssetDocument,
    mesh: MeshId,
    cancel: &Cancellation,
) -> AssetResult<PositionTopology> {
    let view = document.view();
    let Some(primitive) = view.primitives().get(mesh.0) else {
        return Ok(PositionTopology::default());
    };
    let positions = &primitive.positions;
    let faces = view.indices(mesh).as_chunks::<3>().0;
    // Weld: every vertex to the smallest vertex with the same position bits.
    let mut order: Vec<u32> = (0..positions.len() as u32).collect();
    let bits = |v: u32| positions[v as usize].map(f32::to_bits);
    order.sort_unstable_by_key(|&v| (bits(v), v));
    cancel.check()?;
    let mut weld: Vec<u32> = (0..positions.len() as u32).collect();
    for pair in order.windows(2) {
        if bits(pair[0]) == bits(pair[1]) {
            weld[pair[1] as usize] = weld[pair[0] as usize];
        }
    }
    let eligible = |f: &[u32; 3]| f[0] != f[1] && f[1] != f[2] && f[0] != f[2];
    let mut index_edges = Vec::new();
    let mut weld_edges = Vec::new();
    for (i, f) in faces.iter().enumerate() {
        if i % 4096 == 0 {
            cancel.check()?;
        }
        if !eligible(f) {
            continue;
        }
        let w = f.map(|v| weld[v as usize]);
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            index_edges.push((f[a].min(f[b]), f[a].max(f[b])));
            if w[a] != w[b] {
                weld_edges.push((w[a].min(w[b]), w[a].max(w[b])));
            }
        }
    }
    index_edges.sort_unstable();
    weld_edges.sort_unstable();
    cancel.check()?;
    let count = |edges: &[(u32, u32)], e: (u32, u32)| {
        let lo = edges.partition_point(|x| *x < e);
        let hi = edges.partition_point(|x| *x <= e);
        hi - lo
    };
    let mut out = PositionTopology::default();
    // Index boundary edges: seams or real edges.
    let mut k = 0;
    while k < index_edges.len() {
        let e = index_edges[k];
        let mut n = 1;
        while k + n < index_edges.len() && index_edges[k + n] == e {
            n += 1;
        }
        if n == 1 {
            let w = (weld[e.0 as usize], weld[e.1 as usize]);
            let w = (w.0.min(w.1), w.0.max(w.1));
            if w.0 != w.1 && count(&weld_edges, w) >= 2 {
                out.seams += 1;
            }
        }
        k += n;
    }
    // Welded edges: real boundary, high incidence, and boundary loops.
    let mut boundary = Vec::new();
    let mut k = 0;
    while k < weld_edges.len() {
        let e = weld_edges[k];
        let mut n = 1;
        while k + n < weld_edges.len() && weld_edges[k + n] == e {
            n += 1;
        }
        match n {
            1 => boundary.push(e),
            2 => {}
            _ => out.high_edges += 1,
        }
        k += n;
    }
    out.real_edges = boundary.len();
    let mut forest = Forest::new(positions.len());
    for &(a, b) in &boundary {
        forest.union(a, b);
    }
    let mut roots: Vec<u32> = boundary.iter().map(|&(a, _)| forest.root(a)).collect();
    roots.sort_unstable();
    roots.dedup();
    out.loops = roots.len();
    // Parts by indices and by positions.
    let mut by_index = Forest::new(positions.len());
    let mut by_weld = Forest::new(positions.len());
    let mut used = vec![false; positions.len()];
    for (i, f) in faces.iter().enumerate() {
        if i % 4096 == 0 {
            cancel.check()?;
        }
        if !eligible(f) {
            continue;
        }
        by_index.union(f[0], f[1]);
        by_index.union(f[0], f[2]);
        let w = f.map(|v| weld[v as usize]);
        by_weld.union(w[0], w[1]);
        by_weld.union(w[0], w[2]);
        for v in f {
            used[*v as usize] = true;
        }
    }
    let mut a = Vec::new();
    let mut b = Vec::new();
    for v in 0..positions.len() as u32 {
        if used[v as usize] {
            a.push(by_index.root(v));
            b.push(by_weld.root(weld[v as usize]));
        }
    }
    a.sort_unstable();
    a.dedup();
    b.sort_unstable();
    b.dedup();
    out.index_components = a.len();
    out.position_components = b.len();
    Ok(out)
}

struct Forest(Vec<u32>);
impl Forest {
    fn new(n: usize) -> Self {
        Self((0..n as u32).collect())
    }
    fn root(&mut self, mut v: u32) -> u32 {
        while self.0[v as usize] != v {
            let up = self.0[self.0[v as usize] as usize];
            self.0[v as usize] = up;
            v = up;
        }
        v
    }
    fn union(&mut self, a: u32, b: u32) {
        let (a, b) = (self.root(a), self.root(b));
        if a != b {
            self.0[a.max(b) as usize] = a.min(b);
        }
    }
}

/// What a background scan reads: the session (its document) and the shown
/// scene of the same revision.
pub struct ScanInput {
    pub session: std::sync::Arc<ad_commands::Session>,
    pub snapshot: std::sync::Arc<GeometrySnapshot>,
    pub level: Level,
}
pub type Scans = crate::worker::Worker<ScanInput, Scan>;
pub fn new_scans() -> Scans {
    crate::worker::Worker::new(
        |request: &crate::worker::Request<ScanInput>| {
            let input = &request.input;
            run(
                input.session.document(),
                &input.snapshot,
                input.level,
                &request.cancel,
            )
        },
        "Сканирование прервано внутренней ошибкой",
    )
}

/// The three ribbons (owner 13.12): Deep/Full on top, Fast/Balanced in the
/// middle, System at the bottom (or the green summary when there is none).
pub fn ribbons(scan: &Scan) -> [Vec<&ScanCard>; 3] {
    let pick = |levels: &[Level]| {
        scan.cards
            .iter()
            .filter(|c| {
                levels.contains(&c.level) && !(c.code == "ИТОГ" && levels != [Level::System])
            })
            .collect::<Vec<_>>()
    };
    let top = pick(&[Level::Deep, Level::Full]);
    let middle = scan
        .cards
        .iter()
        .filter(|c| matches!(c.level, Level::Fast | Level::Balanced) && c.code != "ИТОГ")
        .collect();
    let mut bottom: Vec<&ScanCard> = scan
        .cards
        .iter()
        .filter(|c| c.level == Level::System)
        .collect();
    if bottom.is_empty() {
        bottom = scan.cards.iter().filter(|c| c.code == "ИТОГ").collect();
    }
    [top, middle, bottom]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> crate::imports::PreparedAsset {
        crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures")
                .join(name),
            cancel: Cancellation::default(),
        })
        .unwrap()
    }

    /// Fast: one green card per finding, a summary or system card at the
    /// bottom; the ribbons hold every card once.
    #[test]
    fn a_fast_scan_turns_findings_into_green_cards() {
        let asset = asset("Geometry_Findings.glb");
        let report = asset.diagnostics().as_ref().unwrap();
        let scan = fast(asset.document(), report);
        let findings = scan.cards.iter().filter(|c| c.finding.is_some()).count();
        assert_eq!(findings, report.findings.len());
        assert!(
            scan.cards
                .iter()
                .filter(|c| c.finding.is_some())
                .all(|c| c.level == Level::Fast)
        );
        let [top, middle, bottom] = ribbons(&scan);
        assert!(top.is_empty());
        assert_eq!(middle.len(), findings);
        assert_eq!(bottom.len(), 1, "a summary or a system card");
        // Every card finds its finding again in the report.
        for card in &middle {
            assert!(card.finding.unwrap().find(report).is_some());
        }
    }

    /// A quick scan reads in milliseconds, not «0.0 с».
    #[test]
    fn scan_time_reads_in_milliseconds_below_a_second() {
        let mut scan = Scan {
            document: asset("Edge_Topology.glb").document().id(),
            revision: 0,
            level: Level::Full,
            cards: Vec::new(),
            millis: 35,
        };
        assert_eq!(scan.took(), "35 мс");
        scan.millis = 1420;
        assert_eq!(scan.took(), "1.4 с");
    }

    /// Each level adds its own: Balanced localises, Deep cross-checks and
    /// marks what it did not run, Full compares a second analysis.
    #[test]
    fn deeper_scans_add_their_checks_and_keep_every_finding() {
        let asset = asset("Edge_Topology.glb");
        let c = Cancellation::default();
        let document = asset.document();
        let snapshot = asset.snapshot();
        let findings = asset.diagnostics().as_ref().unwrap().findings.len();
        for level in Level::SCANS {
            let scan = run(document, snapshot, level, &c).unwrap();
            assert_eq!(scan.level, level);
            // The green summary names the scan that ran (owner 14.12: it
            // said «Быстрый» after a Full scan).
            let summary = scan.cards.iter().find(|c| c.code == "ИТОГ").unwrap();
            assert!(
                summary.front[0].contains(&format!("«{}»", level.label())),
                "{:?}",
                summary.front
            );
            let cards: Vec<_> = scan.cards.iter().filter(|c| c.finding.is_some()).collect();
            assert_eq!(cards.len(), findings, "{level:?}");
            match level {
                Level::Fast => assert!(cards.iter().all(|c| c.level == Level::Fast)),
                Level::Balanced => {
                    assert!(cards.iter().all(|c| c.level == Level::Balanced));
                    assert!(
                        cards
                            .iter()
                            .all(|c| c.front.iter().any(|l| l.starts_with("Деталь")))
                    );
                    // Owner 14.12: the face is plain words; the address and
                    // the whole fingerprint are on the back.
                    for card in &cards {
                        assert!(!card.headline.is_empty());
                        assert!(
                            card.front
                                .iter()
                                .all(|l| !l.contains("sha256") && !l.contains("glTF")),
                            "{:?}",
                            card.front
                        );
                        assert!(
                            card.back.iter().any(|l| l
                                .strip_prefix("Отпечаток: sha256:")
                                .is_some_and(|hex| hex.len() == 64)),
                            "{:?}",
                            card.back
                        );
                        assert!(card.back.iter().any(|l| l.starts_with("glTF: meshes[")));
                    }
                }
                Level::Deep => {
                    assert!(scan.cards.iter().any(|c| c.code == "НЕ ВЫПОЛНЕНО"));
                    let boundary = cards
                        .iter()
                        .find(|c| c.finding.unwrap().code == Code::BoundaryEdge)
                        .expect("Edge_Topology has boundary edges");
                    assert_eq!(boundary.level, Level::Deep);
                    assert!(boundary.front.iter().any(|l| l.starts_with("Швов")));
                }
                _ => {
                    assert!(cards.iter().all(|c| c.level == Level::Full));
                    let check = scan.cards.iter().find(|c| c.code == "СВЕРКА").unwrap();
                    assert_eq!(check.headline, format!("Совпало {findings} из {findings}"));
                    assert_eq!(check.front, ["Новых во втором проходе: 0."]);
                }
            }
        }
    }

    /// A seam (coinciding positions, split indices) is not a real edge; an
    /// open strip's border is, as one loop.
    #[test]
    fn seams_are_told_from_real_edges_by_positions() {
        use ad_document::{DocumentParts, ImportLimits, MeshPrimitive, Node};
        use std::sync::Arc;
        // Two triangles sharing the edge (1,0,0)-(0,1,0) by position only:
        // vertices 3, 4 repeat 1, 2.
        let positions = vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 1., 0.],
        ];
        let primitive = MeshPrimitive {
            positions,
            normals: None,
            tangents: None,
            normal_texture: None,
            normal_scale: 1.,
            occlusion_texture: None,
            occlusion_strength: 1.,
            emissive_factor: [0.; 3],
            emissive_texture: None,
            metallic_roughness: [1.; 2],
            indices: vec![0, 1, 2, 3, 5, 4],
            uv_channels: Vec::new(),
            uv_bindings: Default::default(),
            base_color: [1.; 4],
            colors: None,
            color_texture: None,
            metallic_roughness_texture: None,
            alpha_cutoff: None,
            blend: false,
        };
        let document = AssetDocument::new(
            DocumentParts {
                id: DocumentId(3),
                name: "seam".into(),
                source: Arc::from([0u8]),
                meshes: vec![primitive],
                nodes: vec![Node {
                    name: "n".into(),
                    local: [
                        [1., 0., 0., 0.],
                        [0., 1., 0., 0.],
                        [0., 0., 1., 0.],
                        [0., 0., 0., 1.],
                    ],
                    children: Vec::new(),
                    meshes: Arc::from([MeshId(0)]),
                }],
                roots: vec![ad_document::NodeId(0)],
                notes: Vec::new(),
            },
            ImportLimits::default(),
            &Cancellation::default(),
        )
        .unwrap();
        let t = position_topology(&document, MeshId(0), &Cancellation::default()).unwrap();
        // By indices: 6 boundary edges, 2 parts. By positions: the shared
        // edge is a seam (counted once per side: 2), 4 real edges in 1 loop,
        // one part.
        assert_eq!(t.seams, 2);
        assert_eq!((t.real_edges, t.loops), (4, 1));
        assert_eq!((t.index_components, t.position_components), (2, 1));
        assert_eq!(t.high_edges, 0);
    }
}

#[cfg(test)]
mod timing {
    use super::*;
    /// Times each level on the file in `AD_SCAN_GLB` (release runs only).
    #[test]
    fn scan_levels_on_a_given_file() {
        let Ok(path) = std::env::var("AD_SCAN_GLB") else {
            return;
        };
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: path.into(),
            cancel: Cancellation::default(),
        })
        .unwrap();
        for level in Level::SCANS {
            let started = std::time::Instant::now();
            let scan = run(
                asset.document(),
                asset.snapshot(),
                level,
                &Cancellation::default(),
            )
            .unwrap();
            eprintln!(
                "level {:?}: {} cards, {} ms",
                level,
                scan.cards.len(),
                started.elapsed().as_millis()
            );
        }
    }
}
