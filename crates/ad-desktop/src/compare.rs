//! ADR-0068 Multi Compare: up to ten read-only models in fixed coloured
//! slots. Models here are never edited, saved or given a history; the Basic
//! model may sit in a slot too, but it stays owned by Basic.
use crate::imports::PreparedAsset;
use crate::worker::{Request, Worker};
use ad_document::{AssetResult, Bounds, geometry_bytes};
use ad_render_vulkan::renderer::ScenePlace;
use std::{collections::VecDeque, path::PathBuf};

pub const SLOTS: usize = 10;
/// Owner 2026-11-28: every slot keeps its own muted colour.
pub const SLOT_COLORS: [[u8; 3]; SLOTS] = [
    [92, 128, 170],  // steel blue
    [150, 108, 165], // mauve
    [96, 150, 112],  // sage
    [176, 128, 86],  // tan
    [84, 146, 156],  // teal
    [170, 98, 112],  // dusty rose
    [138, 138, 88],  // olive
    [112, 112, 176], // periwinkle
    [168, 146, 104], // sand
    [86, 140, 132],  // slate green
];
/// Starting CPU budget of all Compare models together (ADR-0068 §2), to be
/// tuned after measuring the owner's models.
pub const CPU_BUDGET: u64 = 16 << 30;
/// Gap between «Вьюпорты» cells, in interface points.
pub const VIEWPORT_GAP: f32 = 4.;
/// Compare documents get ids far above Basic import tickets, so a Compare
/// model never shares a document id (picking, Work-Tree, GPU scene tag)
/// with a Basic one.
const ID_BASE: u64 = 1 << 40;

/// Where a slot's model lives.
pub enum Holder {
    /// The Basic model (owned by Basic, shown read-only here).
    Basic,
    /// A Compare model; None while it is the shown model.
    Loaded(Option<Box<PreparedAsset>>),
}

pub struct Entry {
    pub name: String,
    /// Accounted CPU and GPU bytes (0 for the Basic model: Basic owns it).
    pub bytes: u64,
    pub gpu_bytes: u64,
    pub holder: Holder,
    /// The file it was opened from (it becomes the working file in Basic).
    pub path: Option<PathBuf>,
    /// ADR-0068 step 6: not drawn (hidden, or solo of another model).
    pub hidden: bool,
}

/// Compare sub-modes (owner 2026-11-28); «Свободный» comes later.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SubMode {
    /// Every model in its own viewport with its own camera.
    Viewports,
    /// Every model in one scene on a shared floor.
    #[default]
    Lineup,
    /// One scene; each model turned, moved on the floor and sized by hand.
    Free,
}

/// Points of the ring under the chosen model.
pub const RING_POINTS: usize = 64;
/// Owner 2026-12-16: the ring on the floor under a model whose box in the
/// scene (already placed) is `placed`: round its bottom centre, a little
/// wider than its footprint.
pub fn floor_ring(placed: Bounds) -> Vec<[f32; 3]> {
    let centre = [
        (placed.min[0] + placed.max[0]) / 2.,
        placed.min[1],
        (placed.min[2] + placed.max[2]) / 2.,
    ];
    let width = (placed.max[0] - placed.min[0]).max(placed.max[2] - placed.min[2]);
    let radius = (0.6 * width).max(1e-4);
    (0..RING_POINTS)
        .map(|k| {
            let angle = k as f32 * std::f32::consts::TAU / RING_POINTS as f32;
            [
                centre[0] + radius * angle.cos(),
                centre[1],
                centre[2] + radius * angle.sin(),
            ]
        })
        .collect()
}

/// «В линейку» arrangements (owner 2026-11-28).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Arrangement {
    #[default]
    Line,
    Square,
    Circle,
}

pub struct Compare {
    pub slots: Vec<Option<Entry>>,
    pub shown: Option<usize>,
    pub submode: SubMode,
    /// Viewports: every camera follows the same gestures.
    pub sync_cameras: bool,
    pub arrangement: Arrangement,
    /// Auto-height: every model scaled (view only) to the same height.
    pub same_height: bool,
    /// GPU budget of the Compare scenes (set from the device on entry).
    pub gpu_budget: u64,
    /// ADR-0068 step 6: each model's floor lit in its slot colour (Ctrl+`).
    pub highlight: bool,
    /// «Свободный»: where each slot's model stands (view only).
    pub free: Vec<Option<ScenePlace>>,
    pending: VecDeque<PathBuf>,
    loading: Option<PathBuf>,
    imports: Worker<PathBuf, PreparedAsset>,
}

/// What one poll of the import queue produced.
pub enum Polled {
    Added(usize),
    Refused(String),
}

fn prepare(request: &Request<PathBuf>) -> AssetResult<PreparedAsset> {
    crate::imports::prepare_with_id(request, ad_document::DocumentId(ID_BASE + request.ticket))
}

/// CPU bytes a model keeps while it sits in a slot: the source file, the
/// decoded geometry and its snapshot, and the decoded textures with mips.
pub fn accounted_bytes(asset: &PreparedAsset) -> u64 {
    let snapshot = asset.snapshot();
    let geometry =
        geometry_bytes(snapshot.positions.len(), snapshot.indices.len()).unwrap_or(usize::MAX);
    let textures = asset.document().texture_stats();
    [
        asset.document().source().len(),
        geometry,
        geometry,
        textures.rgba_bytes,
        textures.mip_bytes,
    ]
    .iter()
    .fold(0u64, |sum, &b| sum.saturating_add(b as u64))
}

impl Compare {
    pub fn new() -> Self {
        Self {
            slots: (0..SLOTS).map(|_| None).collect(),
            shown: None,
            submode: SubMode::Lineup,
            sync_cameras: false,
            arrangement: Arrangement::Line,
            same_height: false,
            gpu_budget: u64::MAX,
            highlight: false,
            free: vec![None; SLOTS],
            pending: VecDeque::new(),
            loading: None,
            imports: Worker::new(prepare, "Importer could not safely decode this model"),
        }
    }
    pub fn count(&self) -> usize {
        self.slots.iter().flatten().count()
    }
    /// Owner 2026-12-01: «Очистить сцену» — every slot (the Basic model's
    /// too, which Basic closes itself), the import queue and the free
    /// places go; the sub-mode and the arrangement stay.
    pub fn clear(&mut self) {
        self.cancel();
        self.slots = (0..SLOTS).map(|_| None).collect();
        self.shown = None;
        self.free = vec![None; SLOTS];
        eprintln!("compare_cleared");
    }
    pub fn is_loading(&self) -> bool {
        self.loading.is_some() || !self.pending.is_empty()
    }
    pub fn queued(&self) -> usize {
        self.pending.len() + usize::from(self.loading.is_some())
    }
    pub fn total_bytes(&self) -> u64 {
        self.slots.iter().flatten().map(|e| e.bytes).sum()
    }
    pub fn total_gpu_bytes(&self) -> u64 {
        self.slots.iter().flatten().map(|e| e.gpu_bytes).sum()
    }
    pub fn basic_slot(&self) -> Option<usize> {
        self.slots.iter().position(|e| {
            e.as_ref()
                .is_some_and(|e| matches!(e.holder, Holder::Basic))
        })
    }
    /// Puts the Basic model in the first free slot (if it is not in one).
    pub fn place_basic(&mut self, name: &str) -> Option<usize> {
        if let Some(slot) = self.basic_slot() {
            if let Some(entry) = self.slots[slot].as_mut() {
                entry.name = name.to_owned();
            }
            return Some(slot);
        }
        let slot = self.slots.iter().position(Option::is_none)?;
        self.slots[slot] = Some(Entry {
            name: name.to_owned(),
            bytes: 0,
            gpu_bytes: 0,
            holder: Holder::Basic,
            path: None,
            hidden: false,
        });
        Some(slot)
    }
    /// Queues files for the free slots; returns the names refused because
    /// all ten slots (with the files already queued) are taken.
    pub fn enqueue(&mut self, paths: Vec<PathBuf>) -> Vec<String> {
        let mut refused = Vec::new();
        for path in paths {
            if self.count() + self.queued() >= SLOTS {
                refused.push(file_name(&path));
            } else {
                self.pending.push_back(path);
            }
        }
        refused
    }
    /// Cancels the import in flight and the queue.
    pub fn cancel(&mut self) {
        self.imports.cancel();
        self.pending.clear();
        self.loading = None;
    }
    /// Starts the next queued import and collects a finished one.
    pub fn poll(&mut self) -> Option<Polled> {
        if self.loading.is_none()
            && let Some(path) = self.pending.pop_front()
        {
            eprintln!("compare_import_started name={}", file_name(&path));
            self.imports.request(path.clone());
            self.loading = Some(path);
        }
        let completion = self.imports.poll()?;
        if completion.ticket != self.imports.ticket() {
            return None;
        }
        let path = self.loading.take()?;
        let name = file_name(&path);
        Some(match completion.result {
            Err(error) => Polled::Refused(format!("{name}: {error}")),
            Ok(asset) => self.admit(name, asset, path),
        })
    }
    /// ADR-0068 §2: a model is kept only if all Compare models together stay
    /// within the CPU budget and a slot is free.
    fn admit(&mut self, name: String, asset: PreparedAsset, path: PathBuf) -> Polled {
        let bytes = accounted_bytes(&asset);
        if self.total_bytes().saturating_add(bytes) > CPU_BUDGET {
            return Polled::Refused(format!(
                "{name}: не хватит памяти сравнения ({} МБ из {} МБ уже занято); уберите модель",
                bytes >> 20,
                self.total_bytes() >> 20
            ));
        }
        let gpu_bytes = gpu_accounted_bytes(&asset);
        if self.total_gpu_bytes().saturating_add(gpu_bytes) > self.gpu_budget {
            return Polled::Refused(format!(
                "{name}: не хватит видеопамяти сравнения ({} МБ, занято {} из {} МБ); уберите модель",
                gpu_bytes >> 20,
                self.total_gpu_bytes() >> 20,
                self.gpu_budget >> 20
            ));
        }
        let Some(slot) = self.slots.iter().position(Option::is_none) else {
            return Polled::Refused(format!("{name}: все 10 мест заняты"));
        };
        eprintln!(
            "compare_model_added slot={slot} document={} bytes={bytes} total={}",
            asset.document().id().0,
            self.total_bytes() + bytes
        );
        self.slots[slot] = Some(Entry {
            name,
            bytes,
            gpu_bytes,
            holder: Holder::Loaded(Some(Box::new(asset))),
            path: Some(path),
            hidden: false,
        });
        Polled::Added(slot)
    }
    /// Removes a Compare model (never the Basic one). The shown model must
    /// be given back first.
    pub fn remove(&mut self, slot: usize) -> bool {
        let removable = self
            .slots
            .get(slot)
            .and_then(Option::as_ref)
            .is_some_and(|e| matches!(e.holder, Holder::Loaded(Some(_))));
        if removable {
            self.slots[slot] = None;
            self.free[slot] = None;
            if self.shown == Some(slot) {
                self.shown = None;
            }
        }
        removable
    }
    /// ADR-0068 step 6: «Открыть в Basic» — the slot's model becomes the
    /// Basic model (its slot is the Basic slot now) and the previous Basic
    /// model leaves Compare. Returns the model and its file.
    pub fn promote(&mut self, slot: usize) -> Option<(PreparedAsset, Option<PathBuf>)> {
        let asset = self.take(slot)?;
        if let Some(old) = self.basic_slot() {
            self.slots[old] = None;
            self.free[old] = None;
        }
        let entry = self.slots[slot].as_mut()?;
        entry.holder = Holder::Basic;
        entry.bytes = 0;
        entry.gpu_bytes = 0;
        entry.hidden = false;
        self.shown = Some(slot);
        Some((asset, entry.path.clone()))
    }
    /// Hide or show one model; `solo` shows only it; `all` shows every one.
    pub fn set_hidden(&mut self, slot: usize, hidden: bool) {
        if let Some(Some(entry)) = self.slots.get_mut(slot) {
            entry.hidden = hidden;
        }
    }
    pub fn solo(&mut self, slot: usize) {
        for (s, entry) in self.slots.iter_mut().enumerate() {
            if let Some(entry) = entry {
                entry.hidden = s != slot;
            }
        }
    }
    pub fn show_all(&mut self) {
        for entry in self.slots.iter_mut().flatten() {
            entry.hidden = false;
        }
    }
    /// Takes a Compare model out of its slot to show it.
    pub fn take(&mut self, slot: usize) -> Option<PreparedAsset> {
        match self.slots.get_mut(slot)?.as_mut()?.holder {
            Holder::Loaded(ref mut asset) => asset.take().map(|a| *a),
            Holder::Basic => None,
        }
    }
    /// Gives a shown Compare model back to its slot.
    pub fn give_back(&mut self, slot: usize, asset: PreparedAsset) {
        if let Some(Some(Entry {
            holder: Holder::Loaded(held),
            ..
        })) = self.slots.get_mut(slot)
            && held.is_none()
        {
            *held = Some(Box::new(asset));
        }
    }
}

/// GPU bytes of a Compare scene: its geometry buffers and textures with mips.
pub fn gpu_accounted_bytes(asset: &PreparedAsset) -> u64 {
    let snapshot = asset.snapshot();
    let geometry =
        geometry_bytes(snapshot.positions.len(), snapshot.indices.len()).unwrap_or(usize::MAX);
    let textures = asset.document().texture_stats();
    (geometry as u64).saturating_add(textures.mip_bytes.max(textures.rgba_bytes) as u64)
}

/// ADR-0068 «В линейку»: where each model stands (view only). Every model
/// is put with its bottom centre on the floor point of its place; with
/// `same_height` all get the mean height. Input order is kept.
pub fn arrange(bounds: &[Bounds], arrangement: Arrangement, same_height: bool) -> Vec<ScenePlace> {
    let scales = scales(bounds, same_height);
    // Footprint after scaling (X width, Z depth) and a gap between models.
    let sizes: Vec<(f32, f32)> = bounds
        .iter()
        .zip(&scales)
        .map(|(b, s)| {
            let w = ((b.max[0] - b.min[0]) * s).max(0.);
            let d = ((b.max[2] - b.min[2]) * s).max(0.);
            (
                if w.is_finite() { w } else { 0. },
                if d.is_finite() { d } else { 0. },
            )
        })
        .collect();
    let largest = sizes
        .iter()
        .map(|(w, d)| w.max(*d))
        .fold(0f32, f32::max)
        .max(1e-3);
    let gap = largest * 0.25;
    let n = bounds.len();
    let spots: Vec<[f32; 2]> = match arrangement {
        Arrangement::Line => {
            let total: f32 =
                sizes.iter().map(|(w, _)| w).sum::<f32>() + gap * n.saturating_sub(1) as f32;
            let mut x = -total / 2.;
            sizes
                .iter()
                .map(|(w, _)| {
                    let centre = x + w / 2.;
                    x += w + gap;
                    [centre, 0.]
                })
                .collect()
        }
        Arrangement::Square => {
            let columns = (n as f32).sqrt().ceil().max(1.) as usize;
            let rows = n.div_ceil(columns);
            let cell = largest + gap;
            (0..n)
                .map(|i| {
                    let (row, column) = (i / columns, i % columns);
                    [
                        (column as f32 - (columns - 1) as f32 / 2.) * cell,
                        (row as f32 - (rows - 1) as f32 / 2.) * cell,
                    ]
                })
                .collect()
        }
        Arrangement::Circle => {
            if n <= 1 {
                vec![[0., 0.]; n]
            } else {
                let cell = largest + gap;
                // Neighbours on the circle stay a cell apart.
                let radius = cell / (2. * (std::f32::consts::PI / n as f32).sin());
                (0..n)
                    .map(|i| {
                        let a = i as f32 * std::f32::consts::TAU / n as f32;
                        [radius * a.sin(), radius * a.cos()]
                    })
                    .collect()
            }
        }
    };
    stand(bounds, &scales, &spots)
}

/// ADR-0068 «Вьюпорты»: every model alone, its bottom centre at the origin
/// (with «Одна высота» the same scale as in the lineup).
pub fn arrange_apart(bounds: &[Bounds], same_height: bool) -> Vec<ScenePlace> {
    let scales = scales(bounds, same_height);
    stand(bounds, &scales, &vec![[0., 0.]; bounds.len()])
}

/// Each model's bottom centre on its floor spot, scaled.
fn stand(bounds: &[Bounds], scales: &[f32], spots: &[[f32; 2]]) -> Vec<ScenePlace> {
    bounds
        .iter()
        .zip(scales)
        .zip(spots)
        .map(|((b, &s), &[x, z])| {
            let bottom = [
                (b.min[0] + b.max[0]) / 2.,
                b.min[1],
                (b.min[2] + b.max[2]) / 2.,
            ];
            let offset = [x - bottom[0] * s, -bottom[1] * s, z - bottom[2] * s];
            if offset.iter().all(|v| v.is_finite()) {
                ScenePlace {
                    offset,
                    scale: s,
                    yaw: 0.,
                }
            } else {
                ScenePlace::default()
            }
        })
        .collect()
}

/// «Одна высота»: every model scaled to the mean height (flat ones keep 1).
fn scales(bounds: &[Bounds], same_height: bool) -> Vec<f32> {
    let heights: Vec<f32> = bounds.iter().map(|b| b.max[1] - b.min[1]).collect();
    let usable: Vec<f32> = heights
        .iter()
        .copied()
        .filter(|h| h.is_finite() && *h > 1e-6)
        .collect();
    let target = if usable.is_empty() {
        1.
    } else {
        usable.iter().sum::<f32>() / usable.len() as f32
    };
    heights
        .iter()
        .map(|&h| {
            if same_height && h.is_finite() && h > 1e-6 {
                target / h
            } else {
                1.
            }
        })
        .collect()
}

/// ADR-0068 «Вьюпорты»: cells for `n` models in `rect` (x, y, width,
/// height): one row up to three models, then two rows (2 → halves,
/// 4 → quarters, 6 → 3 × 2, 10 → 5 × 2); a short last row is centred.
pub fn viewport_grid(n: usize, rect: [f32; 4], gap: f32) -> Vec<[f32; 4]> {
    if n == 0 {
        return Vec::new();
    }
    let rows = if n <= 3 { 1 } else { 2 };
    let columns = n.div_ceil(rows);
    let width = ((rect[2] - gap * (columns - 1) as f32) / columns as f32).max(1.);
    let height = ((rect[3] - gap * (rows - 1) as f32) / rows as f32).max(1.);
    (0..n)
        .map(|i| {
            let (row, column) = (i / columns, i % columns);
            let in_row = (n - row * columns).min(columns);
            let shift = (columns - in_row) as f32 * (width + gap) / 2.;
            [
                rect[0] + shift + column as f32 * (width + gap),
                rect[1] + row as f32 * (height + gap),
                width,
                height,
            ]
        })
        .collect()
}

/// Smallest and largest size a model can be given in «Свободный».
pub const FREE_SCALE: std::ops::RangeInclusive<f32> = 1e-3..=1e3;

/// ADR-0068 «Свободный»: a model's place after a gizmo drag — scaled by
/// `factor` and turned by `turn` radians about +Y around `pivot` (its bottom
/// centre where it stands), then moved by `offset` along the floor. The
/// height above the floor never changes.
pub fn compose(
    place: ScenePlace,
    pivot: [f32; 3],
    factor: f32,
    turn: f32,
    offset: [f32; 3],
) -> ScenePlace {
    let scale = (place.scale * factor).clamp(*FREE_SCALE.start(), *FREE_SCALE.end());
    let factor = scale / place.scale;
    let (s, c) = turn.sin_cos();
    let v = [0, 1, 2].map(|k| place.offset[k] - pivot[k]);
    let turned = [c * v[0] + s * v[2], v[1], -s * v[0] + c * v[2]];
    let moved = [offset[0], 0., offset[2]];
    let result = ScenePlace {
        offset: [0, 1, 2].map(|k| factor * turned[k] + pivot[k] + moved[k]),
        scale,
        yaw: (place.yaw + turn) % std::f32::consts::TAU,
    };
    if result.offset.iter().all(|v| v.is_finite()) && result.yaw.is_finite() {
        result
    } else {
        place
    }
}

/// «Свободный» gizmo: only the Y arrow (size), the floor square (move) and
/// the Y ring (turn about the model's own axis).
pub fn free_handles(mut gizmo: crate::viewer_ui::ModelGizmo) -> crate::viewer_ui::ModelGizmo {
    for axis in [0, 2] {
        gizmo.ends[axis] = None;
        gizmo.knobs[axis] = None;
        gizmo.rings[axis] = [None; crate::model_gizmo::RING_POINTS];
    }
    for plane in [0, 1] {
        gizmo.planes[plane] = [None; 4];
    }
    gizmo
}

/// Bounds of a model where it is drawn (its eight corners placed).
pub fn placed_bounds(bounds: &Bounds, place: &ScenePlace) -> Bounds {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for i in 0..8 {
        let corner = [0, 1, 2].map(|k| {
            if i >> k & 1 == 0 {
                bounds.min[k]
            } else {
                bounds.max[k]
            }
        });
        let p = place.apply(corner);
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    Bounds { min, max }
}

/// The smallest box around all given boxes (None if there are none).
pub fn union(boxes: impl IntoIterator<Item = Bounds>) -> Option<Bounds> {
    boxes.into_iter().reduce(|a, b| Bounds {
        min: [0, 1, 2].map(|k| a.min[k].min(b.min[k])),
        max: [0, 1, 2].map(|k| a.max[k].max(b.max[k])),
    })
}

pub fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(128)
        .collect()
}

/// ADR-0068 step 7: what the comparison table and charts show of a model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelStats {
    pub slot: usize,
    pub name: String,
    pub file_bytes: u64,
    pub vertices: usize,
    pub triangles: usize,
    pub draw_calls: usize,
    pub primitives: usize,
    pub nodes: usize,
    /// Distinct effective material sets among the draws (R4: everything the
    /// renderer draws with — factors, normal scale, AO strength, alpha,
    /// textures and their UV sets; `ad_document::MaterialKey`).
    pub materials: usize,
    pub textures: usize,
    pub texture_bytes: u64,
    /// Width, height and depth of the model as imported.
    pub size: [f32; 3],
    pub joints: usize,
    pub clips: usize,
    pub morph_targets: usize,
    /// Draws blended with alpha (glTF BLEND).
    pub blended: usize,
    /// Findings of «Здоровье» (None: the analysis did not run).
    pub findings: Option<usize>,
    pub complete: bool,
}

pub fn stats(slot: usize, asset: &PreparedAsset) -> ModelStats {
    let document = asset.document();
    let snapshot = asset.snapshot();
    let materials: std::collections::HashSet<_> = snapshot
        .draws
        .iter()
        .map(ad_document::MaterialKey::of_draw)
        .collect();
    let joints = document.rig().map_or(0, |rig| {
        let mut joints: Vec<usize> = rig
            .skins
            .iter()
            .flat_map(|s| s.joints.iter().map(|j| j.0))
            .collect();
        joints.sort_unstable();
        joints.dedup();
        joints.len()
    });
    let morph_targets = document.morphs().map_or(0, |m| {
        m.primitives.iter().flatten().map(|p| p.targets.len()).sum()
    });
    let textures = document.texture_stats();
    let report = asset.diagnostics().as_ref().ok();
    ModelStats {
        slot,
        name: document.name().to_owned(),
        file_bytes: document.source().len() as u64,
        vertices: snapshot.positions.len(),
        triangles: snapshot.indices.len() / 3,
        draw_calls: snapshot.draws.len(),
        primitives: document.primitives().len(),
        nodes: document.nodes().len(),
        materials: materials.len(),
        textures: textures.textures,
        texture_bytes: textures.mip_bytes.max(textures.rgba_bytes) as u64,
        size: size(&snapshot.bounds),
        joints,
        clips: document.animation_clips().len(),
        morph_targets,
        blended: snapshot.draws.iter().filter(|d| d.blend).count(),
        findings: report.map(|r| r.findings.len()),
        complete: report.is_some_and(ad_analysis::Report::is_complete),
    }
}

/// R5 (review of v2.16.1): the table's statistics per slot, computed once
/// per model state — its document, revision and diagnostics — instead of
/// every frame. The size is read from the snapshot each time (a pose moves
/// it); the slot number is the asking slot's.
#[derive(Default)]
pub struct StatsCache {
    entries: Vec<Option<(StatsKey, ModelStats)>>,
    /// Statistics computed (not taken from the cache), for tests and logs.
    pub computed: usize,
    /// Owner 2026-12-08: per slot, the size of the pose shown last time.
    poses: Vec<Option<PoseSize>>,
    /// Posed sizes computed (a CPU pose each), for tests and logs.
    pub posed_computed: usize,
}
/// Owner 2026-12-08: the curtain's «Высота» and «Ш × Г» — the model at rest
/// (as imported) or in the pose it shows now (a clip playing or paused in
/// Compare; a model with no shown pose stays at rest).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SizeMode {
    #[default]
    Rest,
    Pose,
}
/// A playing clip's size is measured at most this often (a CPU pose).
const POSE_SIZE_EVERY: std::time::Duration = std::time::Duration::from_millis(250);
type PoseKey = (ad_document::DocumentId, u64, usize, u32);
struct PoseSize {
    key: PoseKey,
    size: [f32; 3],
    at: std::time::Instant,
}
type StatsKey = (ad_document::DocumentId, u64, Option<usize>, bool);

fn stats_key(asset: &PreparedAsset) -> StatsKey {
    let report = asset.diagnostics().as_ref().ok();
    (
        asset.document().id(),
        asset.document().revision(),
        report.map(|r| r.findings.len()),
        report.is_some_and(ad_analysis::Report::is_complete),
    )
}

impl StatsCache {
    pub fn get(&mut self, slot: usize, asset: &PreparedAsset) -> ModelStats {
        if self.entries.len() <= slot {
            self.entries.resize_with(slot + 1, || None);
        }
        let key = stats_key(asset);
        let entry = &mut self.entries[slot];
        let mut stats = match entry {
            Some((cached, stats)) if *cached == key => stats.clone(),
            _ => {
                self.computed += 1;
                let stats = stats(slot, asset);
                *entry = Some((key, stats.clone()));
                stats
            }
        };
        stats.slot = slot;
        stats.size = size(&asset.snapshot().bounds);
        stats
    }
    /// The statistics with the size of `pose` (clip, time) when given —
    /// the pose the model shows — else at rest.
    pub fn get_posed(
        &mut self,
        slot: usize,
        asset: &PreparedAsset,
        pose: Option<(usize, f32)>,
    ) -> ModelStats {
        let mut stats = self.get(slot, asset);
        if let Some((clip, time)) = pose {
            stats.size = self.pose_size(slot, asset, clip, time);
        }
        stats
    }
    fn pose_size(
        &mut self,
        slot: usize,
        asset: &PreparedAsset,
        clip: usize,
        time: f32,
    ) -> [f32; 3] {
        if self.poses.len() <= slot {
            self.poses.resize_with(slot + 1, || None);
        }
        let document = asset.document();
        let key = (document.id(), document.revision(), clip, time.to_bits());
        if let Some(last) = &self.poses[slot] {
            let same_clip = (last.key.0, last.key.1, last.key.2) == (key.0, key.1, key.2);
            if last.key == key || (same_clip && last.at.elapsed() < POSE_SIZE_EVERY) {
                return last.size;
            }
        }
        self.posed_computed += 1;
        let measured = document
            .view()
            .animated_snapshot(
                clip,
                time,
                None,
                ad_document::ImportLimits::default(),
                &ad_document::Cancellation::default(),
            )
            .map(|posed| size(&posed.bounds))
            .unwrap_or_else(|_| size(&asset.snapshot().bounds));
        self.poses[slot] = Some(PoseSize {
            key,
            size: measured,
            at: std::time::Instant::now(),
        });
        measured
    }
}

fn size(b: &Bounds) -> [f32; 3] {
    [0, 1, 2].map(|k| (b.max[k] - b.min[k]).max(0.))
}

/// What the interface shows of Compare (built each frame).
#[derive(Clone, Default)]
pub struct View {
    pub slots: Vec<Option<SlotView>>,
    pub shown: Option<usize>,
    pub queued: usize,
    pub submode: SubMode,
    pub sync_cameras: bool,
    pub arrangement: Arrangement,
    pub same_height: bool,
    pub highlight: bool,
    /// ADR-0068 step 7: the table and charts (models in slot order).
    pub stats: Vec<ModelStats>,
    /// Owner 2026-12-16: «В линейку» — a white ring on the floor under the
    /// chosen model (viewport 0..1, y down; None behind the camera).
    pub chosen_ring: Vec<Option<[f32; 2]>>,
}
#[derive(Clone, Default)]
pub struct SlotView {
    pub name: String,
    pub basic: bool,
    /// ADR-0068 step 6: not drawn now.
    pub hidden: bool,
    /// ADR-0068 step 5: the model's clips, the chosen one and whether it plays.
    pub clips: usize,
    pub clip: Option<String>,
    pub playing: bool,
}

impl Compare {
    pub fn view(&self) -> View {
        View {
            slots: self
                .slots
                .iter()
                .map(|e| {
                    e.as_ref().map(|e| SlotView {
                        name: e.name.clone(),
                        basic: matches!(e.holder, Holder::Basic),
                        hidden: e.hidden,
                        ..SlotView::default()
                    })
                })
                .collect(),
            shown: self.shown,
            queued: self.queued(),
            submode: self.submode,
            sync_cameras: self.sync_cameras,
            arrangement: self.arrangement,
            same_height: self.same_height,
            highlight: self.highlight,
            stats: Vec::new(),
            chosen_ring: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_ring_lies_on_the_floor_round_the_model_and_wider_than_it() {
        let bounds = Bounds {
            min: [-1., 0.5, -2.],
            max: [1., 3., 2.],
        };
        let place = ScenePlace {
            offset: [5., -1., 0.],
            scale: 2.,
            yaw: 0.,
        };
        // The box as the layout gives it: already placed.
        let ring = floor_ring(placed_bounds(&bounds, &place));
        assert_eq!(ring.len(), RING_POINTS);
        let centre = place.apply([0., 0.5, 0.]);
        for p in &ring {
            assert!((p[1] - centre[1]).abs() < 1e-5);
            let r = ((p[0] - centre[0]).powi(2) + (p[2] - centre[2]).powi(2)).sqrt();
            // Footprint half-width 2 × scale 2 = 4; the ring is 0.6 × 4 × 2.
            assert!((r - 4.8).abs() < 1e-4, "{r}");
        }
    }

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../tests/fixtures/{name}"))
    }
    fn wait(compare: &mut Compare) -> Polled {
        let started = std::time::Instant::now();
        loop {
            if let Some(polled) = compare.poll() {
                return polled;
            }
            assert!(started.elapsed().as_secs() < 30, "import timed out");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn cube(min: [f32; 3], size: f32, height: f32) -> Bounds {
        Bounds {
            min,
            max: [min[0] + size, min[1] + height, min[2] + size],
        }
    }

    #[test]
    fn line_stands_models_on_the_floor_side_by_side_without_overlap() {
        let boxes = [
            cube([5., 2., 5.], 1., 1.),
            cube([-3., -1., 0.], 2., 4.),
            cube([0., 0., 0.], 1., 2.),
        ];
        let places = arrange(&boxes, Arrangement::Line, false);
        let placed: Vec<Bounds> = boxes
            .iter()
            .zip(&places)
            .map(|(b, p)| placed_bounds(b, p))
            .collect();
        for b in &placed {
            assert!(b.min[1].abs() < 1e-5, "on the floor: {b:?}");
            assert!(
                ((b.min[2] + b.max[2]) / 2.).abs() < 1e-5,
                "on the line: {b:?}"
            );
        }
        for pair in placed.windows(2) {
            assert!(pair[0].max[0] < pair[1].min[0], "kept apart in order");
        }
        // The line is centred on the origin.
        let all = union(placed.iter().copied()).unwrap();
        assert!((all.min[0] + all.max[0]).abs() < 1e-4);
        // Sizes are untouched without auto-height.
        assert!(places.iter().all(|p| p.scale == 1.));
    }

    #[test]
    fn same_height_gives_every_model_the_mean_height() {
        let boxes = [cube([0.; 3], 1., 1.), cube([0.; 3], 1., 3.)];
        let places = arrange(&boxes, Arrangement::Square, true);
        for (b, p) in boxes.iter().zip(&places) {
            let placed = placed_bounds(b, p);
            assert!((placed.max[1] - placed.min[1] - 2.).abs() < 1e-5);
        }
        // A flat model keeps its size.
        let flat = arrange(&[cube([0.; 3], 1., 0.)], Arrangement::Line, true);
        assert_eq!(flat[0].scale, 1.);
    }

    #[test]
    fn square_and_circle_keep_neighbours_apart() {
        let boxes: Vec<Bounds> = (0..7).map(|_| cube([0.; 3], 1., 1.)).collect();
        for arrangement in [Arrangement::Square, Arrangement::Circle] {
            let places = arrange(&boxes, arrangement, false);
            let centres: Vec<[f32; 3]> = boxes
                .iter()
                .zip(&places)
                .map(|(b, p)| {
                    let q = placed_bounds(b, p);
                    [0, 1, 2].map(|k| (q.min[k] + q.max[k]) / 2.)
                })
                .collect();
            for (i, a) in centres.iter().enumerate() {
                for b in &centres[i + 1..] {
                    let d = ((a[0] - b[0]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
                    assert!(d >= 1.2, "{arrangement:?} too close: {d}");
                }
            }
        }
        // One model stands at the origin in a circle.
        let one = arrange(&boxes[..1], Arrangement::Circle, false);
        let q = placed_bounds(&boxes[0], &one[0]);
        assert!(((q.min[0] + q.max[0]) / 2.).abs() < 1e-5);
    }

    #[test]
    fn viewport_grid_splits_like_the_owner_described() {
        let rect = [0., 0., 1000., 600.];
        let shape = |n: usize| {
            let cells = viewport_grid(n, rect, 0.);
            let rows: std::collections::BTreeSet<i32> = cells.iter().map(|c| c[1] as i32).collect();
            (rows.len(), cells.iter().filter(|c| c[1] == 0.).count())
        };
        assert_eq!(shape(1), (1, 1));
        assert_eq!(shape(2), (1, 2), "two: side by side");
        assert_eq!(shape(4), (2, 2), "four: quarters");
        assert_eq!(shape(6), (2, 3));
        assert_eq!(shape(10), (2, 5));
        // Every cell inside the rectangle, none overlapping; a short last
        // row is centred.
        for n in 1..=10 {
            let cells = viewport_grid(n, [10., 20., 1000., 600.], 4.);
            assert_eq!(cells.len(), n);
            for (i, a) in cells.iter().enumerate() {
                assert!(a[0] >= 10. - 1e-3 && a[0] + a[2] <= 1010. + 1e-3);
                assert!(a[1] >= 20. - 1e-3 && a[1] + a[3] <= 620. + 1e-3);
                for b in &cells[i + 1..] {
                    let apart = a[0] + a[2] <= b[0] + 1e-3
                        || b[0] + b[2] <= a[0] + 1e-3
                        || a[1] + a[3] <= b[1] + 1e-3
                        || b[1] + b[3] <= a[1] + 1e-3;
                    assert!(apart, "{n}: {a:?} {b:?}");
                }
            }
        }
        let five = viewport_grid(5, rect, 0.);
        assert!((five[3][0] - 1000. / 6.).abs() < 1e-3, "{five:?}");
    }

    #[test]
    fn apart_puts_every_model_on_the_origin() {
        let boxes = [cube([5., 2., 5.], 1., 1.), cube([-3., -1., 0.], 2., 3.)];
        for (b, p) in boxes.iter().zip(arrange_apart(&boxes, true)) {
            let q = placed_bounds(b, &p);
            assert!(q.min[1].abs() < 1e-5);
            assert!(((q.min[0] + q.max[0]) / 2.).abs() < 1e-5);
            assert!((q.max[1] - q.min[1] - 2.).abs() < 1e-5, "one height");
        }
    }

    #[test]
    fn free_drag_turns_moves_on_the_floor_and_sizes_about_the_base() {
        let model = cube([-1., 0., -1.], 2., 2.);
        let place = ScenePlace {
            offset: [5., 0., 0.],
            scale: 1.,
            yaw: 0.,
        };
        let before = placed_bounds(&model, &place);
        let pivot = [
            (before.min[0] + before.max[0]) / 2.,
            before.min[1],
            (before.min[2] + before.max[2]) / 2.,
        ];
        // Twice the size, a quarter turn, moved along the floor; the
        // requested height change is ignored.
        let after = compose(place, pivot, 2., std::f32::consts::FRAC_PI_2, [1., 3., -2.]);
        let q = placed_bounds(&model, &after);
        assert!(q.min[1].abs() < 1e-4, "still on the floor: {q:?}");
        assert!((q.max[1] - q.min[1] - 4.).abs() < 1e-4, "twice as tall");
        let centre = [(q.min[0] + q.max[0]) / 2., (q.min[2] + q.max[2]) / 2.];
        assert!(
            (centre[0] - 6.).abs() < 1e-4 && (centre[1] + 2.).abs() < 1e-4,
            "{centre:?}"
        );
        assert!((after.yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        // Sizes stay within the limits.
        let tiny = compose(place, pivot, 1e-9, 0., [0.; 3]);
        assert_eq!(tiny.scale, *FREE_SCALE.start());
    }

    #[test]
    fn colours_are_unique() {
        for (i, a) in SLOT_COLORS.iter().enumerate() {
            assert!(SLOT_COLORS[i + 1..].iter().all(|b| a != b));
        }
    }

    #[test]
    fn queue_fills_free_slots_and_refuses_the_eleventh() {
        let mut compare = Compare::new();
        assert_eq!(compare.place_basic("Basic.glb"), Some(0));
        // The Basic model keeps its slot and is not counted twice.
        assert_eq!(compare.place_basic("Renamed.glb"), Some(0));
        let refused = compare.enqueue((0..10).map(|_| fixture("Twin_Cubes.glb")).collect());
        assert_eq!(refused.len(), 1, "nine free slots for ten files");
        let Polled::Added(slot) = wait(&mut compare) else {
            panic!("fixture refused");
        };
        assert_eq!(slot, 1);
        compare.cancel();
        assert!(!compare.is_loading());
        // Ids never collide with Basic import tickets.
        let asset = compare.take(1).unwrap();
        assert!(asset.document().id().0 > ID_BASE);
        assert!(accounted_bytes(&asset) > 0);
        assert_eq!(compare.total_bytes(), accounted_bytes(&asset));
        compare.give_back(1, asset);
        // The Basic slot cannot be removed or taken; a Compare one can.
        assert!(compare.take(0).is_none());
        assert!(!compare.remove(0));
        // Hidden, solo, all again.
        compare.solo(1);
        assert!(compare.slots[0].as_ref().unwrap().hidden);
        assert!(!compare.slots[1].as_ref().unwrap().hidden);
        compare.show_all();
        assert!(compare.slots.iter().flatten().all(|e| !e.hidden));
        assert!(compare.remove(1));
        assert_eq!(compare.total_bytes(), 0);
        assert_eq!(compare.count(), 1);
    }

    #[test]
    fn open_in_basic_moves_the_model_into_the_basic_slot() {
        let mut compare = Compare::new();
        assert_eq!(compare.place_basic("Old.glb"), Some(0));
        compare.enqueue(vec![fixture("Twin_Cubes.glb")]);
        assert!(matches!(wait(&mut compare), Polled::Added(1)));
        let (asset, path) = compare.promote(1).expect("Model promoted");
        assert!(asset.document().id().0 > ID_BASE);
        assert!(path.is_some_and(|p| p.ends_with("Twin_Cubes.glb")));
        // The old Basic model left; the slot is the Basic slot now and
        // owns no Compare bytes.
        assert!(compare.slots[0].is_none());
        assert_eq!(compare.basic_slot(), Some(1));
        assert_eq!(compare.total_bytes(), 0);
        assert!(
            compare.promote(1).is_none(),
            "the Basic slot cannot be promoted"
        );
    }

    #[test]
    fn stats_count_what_the_table_shows() {
        let mut compare = Compare::new();
        compare.enqueue(vec![
            fixture("Twin_Cubes.glb"),
            fixture("Animation_Checker.glb"),
        ]);
        assert!(matches!(wait(&mut compare), Polled::Added(0)));
        assert!(matches!(wait(&mut compare), Polled::Added(1)));
        let cubes = compare.take(0).unwrap();
        let s = stats(0, &cubes);
        assert_eq!(s.slot, 0);
        assert_eq!(s.name, "Twin_Cubes.glb");
        assert_eq!(s.vertices, cubes.snapshot().positions.len());
        assert_eq!(s.triangles * 3, cubes.snapshot().indices.len());
        assert_eq!(s.draw_calls, cubes.snapshot().draws.len());
        assert!(s.file_bytes > 0 && s.materials >= 1 && s.materials <= s.draw_calls);
        assert!(s.size.iter().all(|v| *v > 0.));
        assert_eq!((s.clips, s.joints, s.morph_targets), (0, 0, 0));
        assert!(s.findings.is_some() && s.complete);
        let animated = compare.take(1).unwrap();
        let a = stats(1, &animated);
        assert!(a.clips > 0, "the animated fixture has clips");
    }

    #[test]
    fn stats_are_computed_once_per_model_state() {
        let mut compare = Compare::new();
        compare.enqueue(vec![
            fixture("Twin_Cubes.glb"),
            fixture("Animation_Checker.glb"),
        ]);
        assert!(matches!(wait(&mut compare), Polled::Added(0)));
        assert!(matches!(wait(&mut compare), Polled::Added(1)));
        let cubes = compare.take(0).unwrap();
        let animated = compare.take(1).unwrap();
        let mut cache = StatsCache::default();
        let first = cache.get(0, &cubes);
        assert_eq!(first, stats(0, &cubes));
        for _ in 0..5 {
            assert_eq!(cache.get(0, &cubes), first);
        }
        assert_eq!(cache.computed, 1, "same model: taken from the cache");
        // Another model in the slot (promote, reopen): computed again.
        let other = cache.get(0, &animated);
        assert_eq!(cache.computed, 2);
        assert_eq!(
            (other.slot, other.name.as_str()),
            (0, "Animation_Checker.glb")
        );
        // The same model asked for another slot keeps that slot's number.
        assert_eq!(cache.get(3, &cubes).slot, 3);
    }

    #[test]
    fn the_posed_size_follows_the_shown_pose_and_rest_stays_authored() {
        // Owner 2026-12-08: «В покое» / «В позе». Deforming_Heal is flat at
        // rest (depth 0); at the end of «Bend» the target lifts a vertex.
        let mut compare = Compare::new();
        compare.enqueue(vec![fixture("Deforming_Heal.glb")]);
        assert!(matches!(wait(&mut compare), Polled::Added(0)));
        let model = compare.take(0).unwrap();
        let mut cache = StatsCache::default();
        let rest = cache.get_posed(0, &model, None);
        assert_eq!(rest.size[2], 0.);
        let posed = cache.get_posed(0, &model, Some((0, 1.)));
        assert!(posed.size[2] > 0.5, "posed depth {}", posed.size[2]);
        assert_eq!(cache.posed_computed, 1);
        // The same pose again (a paused clip): no new CPU pose.
        assert_eq!(cache.get_posed(0, &model, Some((0, 1.))), posed);
        assert_eq!(cache.posed_computed, 1);
        // Rest is still the authored size; the other statistics are shared.
        assert_eq!(cache.get_posed(0, &model, None), rest);
        assert_eq!(cache.computed, 1);
    }

    #[test]
    fn a_broken_file_is_refused_and_nothing_is_added() {
        let mut compare = Compare::new();
        compare.enqueue(vec![fixture("Bad_Truncated.glb")]);
        assert!(matches!(wait(&mut compare), Polled::Refused(_)));
        assert_eq!(compare.count(), 0);
        assert!(!compare.is_loading());
    }
}
