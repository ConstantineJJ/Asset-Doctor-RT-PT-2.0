//! G012 (ADR-0034): exact duplicate vertices of one source primitive. Two
//! vertices are equal only when every decoded stream is bitwise equal; the
//! same order is shared with repair planning so a plan equals the finding.
//!
//! R2 (review of v2.16.1, ADR-0070): the streams include how the vertex
//! deforms — its skin influences (joint slots and weights) and its delta in
//! every morph target — so two vertices that look alike at rest but move
//! differently are not duplicates.
use crate::{
    AssetResult, Cancellation, Code, DocumentView, Element, LimitReason, Limits, MeshId, Report,
    Tally,
};
use ad_document::{AssetDocument, Influence, MeshPrimitive, MorphPrimitive, RigInspection};
use std::cmp::Ordering;

fn bits<const N: usize>(values: &[[f32; N]], i: u32) -> [u32; N] {
    values[i as usize].map(f32::to_bits)
}
fn optional<const N: usize>(values: &Option<Vec<[f32; N]>>, a: u32, b: u32) -> Ordering {
    values
        .as_deref()
        .map_or(Ordering::Equal, |v| bits(v, a).cmp(&bits(v, b)))
}

/// Every stream that decides how a vertex of one primitive looks and moves.
#[derive(Clone, Copy)]
pub struct VertexStreams<'a> {
    pub mesh: &'a MeshPrimitive,
    /// Skin influences, one per vertex (None: not skinned).
    pub influences: Option<&'a [Influence]>,
    /// Morph targets, each with one delta per vertex (None: no targets).
    pub morph: Option<&'a MorphPrimitive>,
}

impl<'a> VertexStreams<'a> {
    /// The primitive's streams with its deformation data; None when that
    /// data does not cover every vertex (it then cannot be compared).
    pub fn new(
        mesh: &'a MeshPrimitive,
        rig: Option<&'a RigInspection>,
        morph: Option<&'a MorphPrimitive>,
        id: MeshId,
    ) -> Option<Self> {
        let n = mesh.positions.len();
        let influences = rig.and_then(|r| r.influences(id));
        let fits = influences.is_none_or(|v| v.len() == n)
            && morph.is_none_or(|m| {
                m.targets.iter().all(|t| {
                    t.positions.len() == n && t.normals.as_ref().is_none_or(|v| v.len() == n)
                })
            });
        fits.then_some(Self {
            mesh,
            influences,
            morph,
        })
    }
    /// The document's own primitive `id` with its deformation data.
    pub fn of(document: &'a AssetDocument, id: MeshId) -> Option<Self> {
        let mesh = document.primitives().get(id.0)?;
        Self::new(
            mesh,
            document.rig(),
            document.morphs().and_then(|m| m.primitive(id)),
            id,
        )
    }
    /// Total order over the bit patterns of every stream of two vertices:
    /// position, normal, tangent, color, UV channels, skin influences, morph
    /// deltas.
    pub fn order(&self, a: u32, b: u32) -> Ordering {
        let mesh = self.mesh;
        bits(&mesh.positions, a)
            .cmp(&bits(&mesh.positions, b))
            .then_with(|| optional(&mesh.normals, a, b))
            .then_with(|| optional(&mesh.tangents, a, b))
            .then_with(|| optional(&mesh.colors, a, b))
            .then_with(|| {
                mesh.uv_channels
                    .iter()
                    .map(|c| bits(&c.values, a).cmp(&bits(&c.values, b)))
                    .find(|o| o.is_ne())
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| {
                self.influences.map_or(Ordering::Equal, |v| {
                    let (x, y) = (&v[a as usize], &v[b as usize]);
                    x.joints.cmp(&y.joints).then_with(|| {
                        x.weights
                            .map(f32::to_bits)
                            .cmp(&y.weights.map(f32::to_bits))
                    })
                })
            })
            .then_with(|| {
                self.morph.map_or(Ordering::Equal, |m| {
                    m.targets
                        .iter()
                        .map(|t| {
                            bits(&t.positions, a)
                                .cmp(&bits(&t.positions, b))
                                .then_with(|| optional(&t.normals, a, b))
                        })
                        .find(|o| o.is_ne())
                        .unwrap_or(Ordering::Equal)
                })
            })
    }
    /// True when every stream of the two vertices is bitwise equal.
    pub fn same(&self, a: u32, b: u32) -> bool {
        self.order(a, b).is_eq()
    }
}

pub(crate) fn analyze(
    view: &DocumentView,
    report: &mut Report,
    limits: Limits,
    cancel: &Cancellation,
) -> AssetResult<()> {
    let rig = view.rig();
    let morphs = view.document().morphs();
    for (i, mesh) in view.primitives().iter().enumerate() {
        cancel.check()?;
        let id = MeshId(i);
        let n = mesh.positions.len();
        let Some(streams) = VertexStreams::new(mesh, rig, morphs.and_then(|m| m.primitive(id)), id)
        else {
            // Deformation data that does not cover the vertices: no exact
            // comparison is possible, so no G012 for this primitive.
            report.omit(Code::DuplicateVertex, id, LimitReason::Unsupported);
            continue;
        };
        if n.checked_mul(4).is_none_or(|b| b > limits.scratch_bytes) {
            report.omit(Code::DuplicateVertex, id, LimitReason::Scratch);
            continue;
        }
        let mut order = Vec::new();
        if order.try_reserve_exact(n).is_err() {
            report.omit(Code::DuplicateVertex, id, LimitReason::Allocation);
            continue;
        }
        order.extend(0..n as u32);
        // Ties are broken by ordinal, so the first member of an equal group is
        // the earliest vertex and every later member is reported once.
        order.sort_unstable_by(|&a, &b| streams.order(a, b).then(a.cmp(&b)));
        cancel.check()?;
        let mut tally = Tally::default();
        for (k, pair) in order.windows(2).enumerate() {
            if k % 1024 == 0 {
                cancel.check()?;
            }
            if streams.same(pair[0], pair[1]) {
                tally.observe(pair[1]);
            }
        }
        report.retain(Code::DuplicateVertex, id, tally.count, limits, || {
            tally.finding(id, Code::DuplicateVertex, Element::Vertex)
        });
    }
    Ok(())
}
