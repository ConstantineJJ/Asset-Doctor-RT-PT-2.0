//! Bounded read-only diagnostics over immutable source primitives, never GPU data.
pub mod body;
pub mod bones;
mod components;
mod coverage;
mod edges;
mod identity;
pub mod mechanism;
pub mod motion;
mod uv;
mod vertices;
use ad_document::{
    AssetDocument, AssetError, AssetResult, Cancellation, DocumentId, DocumentView, ErrorCode,
    MeshId,
};
pub use coverage::{Coverage, LimitReason};
pub use identity::{SetDigest, detail, fingerprint};
pub use vertices::{StreamGap, VertexStreams};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Code {
    ZeroArea = 0,
    DuplicateTriangle = 1,
    UnusedVertex = 2,
    MissingNormals = 3,
    ZeroNormal = 4,
    BoundaryEdge = 5,
    HighIncidenceEdge = 6,
    DisconnectedComponents = 7,
    MissingUv0 = 8,
    ZeroUvArea = 9,
    OutsideUnitUv = 10,
    /// G012 (ADR-0034): a vertex bitwise equal to an earlier one on every stream.
    DuplicateVertex = 11,
}
impl Code {
    pub const ALL: [Self; 12] = [
        Self::ZeroArea,
        Self::DuplicateTriangle,
        Self::UnusedVertex,
        Self::MissingNormals,
        Self::ZeroNormal,
        Self::BoundaryEdge,
        Self::HighIncidenceEdge,
        Self::DisconnectedComponents,
        Self::MissingUv0,
        Self::ZeroUvArea,
        Self::OutsideUnitUv,
        Self::DuplicateVertex,
    ];
}
/// 7: G012 compares skin influences and morph deltas too (R2, ADR-0070).
/// 8: G012 skips primitives whose morph targets move TANGENT (R9, ADR-0071).
pub const ALGORITHM_VERSION: u32 = 8;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Information,
    Warning,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Element {
    Vertex,
    Triangle,
}
/// Edge evidence uses vertex pairs and cannot be confused with scalar offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Samples {
    Indices {
        element: Element,
        indices: Vec<u32>,
    },
    Edges(Vec<[u32; 2]>),
    Components(Vec<ComponentSample>),
    MissingUv {
        set: u32,
    },
    Uv {
        set: u32,
        element: Element,
        indices: Vec<u32>,
    },
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ComponentSample {
    pub representative_vertex: u32,
    pub vertices: u32,
    pub triangles: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub code: Code,
    pub severity: Severity,
    pub mesh: MeshId,
    pub count: usize,
    pub samples: Samples,
    /// ADR-0079 (А2): the digest of the full element set (all `count`
    /// elements, not only the samples).
    pub set: SetDigest,
}
pub struct Report {
    pub document_id: DocumentId,
    pub revision: u64,
    pub algorithm: u32,
    pub primitives: usize,
    pub triangles: usize,
    pub findings: Vec<Finding>,
    pub coverage: [Coverage; 12],
}
impl Report {
    pub fn matches(&self, document: &AssetDocument) -> bool {
        self.document_id == document.id()
            && self.revision == document.revision()
            && self.algorithm == ALGORITHM_VERSION
    }
}
#[derive(Clone, Copy)]
pub struct Limits {
    pub triangles: usize,
    pub scratch_bytes: usize,
    pub findings: usize,
    /// Samples kept per finding: the lowest 16 by default; above 16 (ADR-0082,
    /// point diagnostics) the first `samples` observed, sorted.
    pub samples: usize,
    /// Only this primitive (ADR-0082): the rest are not checked.
    pub only: Option<MeshId>,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            triangles: 16_000_000,
            scratch_bytes: 512 << 20,
            findings: 4096,
            samples: 16,
            only: None,
        }
    }
}
fn budget() -> AssetError {
    AssetError::new(
        ErrorCode::ResourceLimit,
        "Geometry analysis exceeds its working/result budget",
    )
}

fn eligible_triangle(face: &[u32; 3]) -> bool {
    face[0] != face[1] && face[0] != face[2] && face[1] != face[2]
}

struct Tally {
    count: usize,
    samples: Vec<u32>,
    cap: usize,
    set: SetDigest,
}
impl Default for Tally {
    fn default() -> Self {
        Self::with_cap(16)
    }
}
impl Tally {
    fn with_cap(cap: usize) -> Self {
        Self {
            count: 0,
            samples: Vec::new(),
            cap,
            set: SetDigest::default(),
        }
    }
    fn observe(&mut self, index: u32) {
        self.count += 1;
        self.set.add(u64::from(index));
        if self.cap <= 16 {
            // The lowest `cap` ordinals, kept sorted.
            let position = self.samples.partition_point(|&v| v < index);
            if position < self.cap {
                if self.samples.len() == self.cap {
                    self.samples.pop();
                }
                self.samples.insert(position, index);
            }
        } else if self.samples.len() < self.cap {
            self.samples.push(index);
        }
    }
    /// The kept samples, ascending.
    fn sorted(&self) -> AssetResult<Vec<u32>> {
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(self.samples.len())
            .map_err(|_| budget())?;
        samples.extend_from_slice(&self.samples);
        samples.sort_unstable();
        Ok(samples)
    }
    fn finding(self, mesh: MeshId, code: Code, element: Element) -> AssetResult<Finding> {
        let samples = self.sorted()?;
        Ok(Finding {
            code,
            mesh,
            count: self.count,
            samples: Samples::Indices {
                element,
                indices: samples,
            },
            set: self.set,
            severity: if code == Code::MissingNormals {
                Severity::Information
            } else {
                Severity::Warning
            },
        })
    }
}

/// Exact G001 predicate: true when all three coordinate projections are
/// collinear. Source f32 converts exactly to f64; adaptive predicates avoid
/// cancellation false positives in a plain cross product. Shared with repair
/// planning (ADR-0032) so a plan always equals the complete G001 set.
pub fn zero_area(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> bool {
    [(0, 1), (1, 2), (2, 0)].into_iter().all(|(x, y)| {
        let point = |v: [f32; 3]| robust::Coord { x: v[x], y: v[y] };
        robust::orient2d(point(a), point(b), point(c)) == 0.
    })
}

pub fn analyze(
    document: &AssetDocument,
    limits: Limits,
    cancel: &Cancellation,
) -> AssetResult<Report> {
    analyze_view(&document.view(), limits, cancel)
}

/// Analyzes the current document or a candidate view (ADR-0031). A candidate
/// report carries the future tag and matches the document only after the
/// same change is published.
pub fn analyze_view(
    view: &DocumentView,
    limits: Limits,
    cancel: &Cancellation,
) -> AssetResult<Report> {
    cancel.check()?;
    let mut triangles = 0usize;
    // Admission covers the whole scan before any working buffers are allocated.
    for (mesh_id, mesh) in view.primitives().iter().enumerate() {
        cancel.check()?;
        let count = view.indices(MeshId(mesh_id)).len() / 3;
        triangles = triangles.checked_add(count).ok_or_else(budget)?;
        let scratch = count
            .checked_mul(std::mem::size_of::<([u32; 3], u32)>())
            .and_then(|v| v.checked_add(mesh.positions.len()))
            .ok_or_else(budget)?;
        if triangles > limits.triangles
            || scratch > limits.scratch_bytes
            || count > u32::MAX as usize
            || mesh.positions.len() > u32::MAX as usize
        {
            return Err(budget());
        }
    }
    let mut report = Report {
        document_id: view.tag().document,
        revision: view.tag().revision,
        algorithm: ALGORITHM_VERSION,
        primitives: view.primitives().len(),
        triangles,
        findings: Vec::new(),
        coverage: Code::ALL.map(Coverage::new),
    };
    for (mesh_id, mesh) in view.primitives().iter().enumerate() {
        cancel.check()?;
        if limits.only.is_some_and(|only| only.0 != mesh_id) {
            continue;
        }
        let mesh_indices = view.indices(MeshId(mesh_id));
        let mut referenced = Vec::new();
        referenced
            .try_reserve_exact(mesh.positions.len())
            .map_err(|_| budget())?;
        referenced.resize(mesh.positions.len(), 0u8);
        let mut faces = Vec::new();
        faces
            .try_reserve_exact(mesh_indices.len() / 3)
            .map_err(|_| budget())?;
        let (mut zero, mut duplicate, mut unused, mut missing, mut zero_normal) = (
            Tally::with_cap(limits.samples),
            Tally::with_cap(limits.samples),
            Tally::with_cap(limits.samples),
            Tally::with_cap(limits.samples),
            Tally::with_cap(limits.samples),
        );
        for (index, face) in mesh_indices.as_chunks::<3>().0.iter().enumerate() {
            if index % 1024 == 0 {
                cancel.check()?;
            }
            let [a, b, c] = [face[0], face[1], face[2]];
            for &v in face {
                referenced[v as usize] = 1;
            }
            let key = [a, b, c].min([b, c, a]).min([c, a, b]);
            faces.push((key, index as u32));
            let pa = mesh.positions[a as usize];
            let pb = mesh.positions[b as usize];
            let pc = mesh.positions[c as usize];
            if zero_area(pa, pb, pc) {
                zero.observe(index as u32);
            }
        }
        cancel.check()?;
        faces.sort_unstable(); // Bounded in-place sort; cooperative checks surround it.
        cancel.check()?;
        for (index, pair) in faces.windows(2).enumerate() {
            if index % 1024 == 0 {
                cancel.check()?;
            }
            if pair[0].0 == pair[1].0 {
                duplicate.observe(pair[1].1);
            }
        }
        for (index, &used) in referenced.iter().enumerate() {
            if index % 1024 == 0 {
                cancel.check()?;
            }
            if used == 0 {
                unused.observe(index as u32);
            }
            match &mesh.normals {
                None => missing.observe(index as u32),
                Some(normals) if normals[index] == [0.; 3] => zero_normal.observe(index as u32),
                _ => {}
            }
        }
        for (tally, code, element) in [
            (zero, Code::ZeroArea, Element::Triangle),
            (duplicate, Code::DuplicateTriangle, Element::Triangle),
            (unused, Code::UnusedVertex, Element::Vertex),
            (missing, Code::MissingNormals, Element::Vertex),
            (zero_normal, Code::ZeroNormal, Element::Vertex),
        ] {
            report.retain(code, MeshId(mesh_id), tally.count, limits, || {
                tally.finding(MeshId(mesh_id), code, element)
            });
        }
    }
    edges::analyze(view, &mut report, limits, cancel)?;
    components::analyze(view, &mut report, limits, cancel)?;
    uv::analyze(view, &mut report, limits, cancel)?;
    vertices::analyze(view, &mut report, limits, cancel)?;
    cancel.check()?;
    Ok(report)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod uv_tests;
#[cfg(test)]
mod vertex_tests;
