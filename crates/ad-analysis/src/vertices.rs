//! G012 (ADR-0034): exact duplicate vertices of one source primitive. Two
//! vertices are equal only when every decoded stream is bitwise equal; the
//! same order is shared with repair planning so a plan equals the finding.
//!
//! R2 (review of v2.16.1, ADR-0070): the streams include how the vertex
//! deforms — its skin influences (joint slots and weights) and its delta in
//! every morph target — so two vertices that look alike at rest but move
//! differently are not duplicates.
//!
//! R9 (review of 98326c7, ADR-0071): a morph target with TANGENT deltas is
//! not read, so vertices of its primitive cannot be compared exactly; G012
//! skips that primitive with its reason and the weld refuses it.
use crate::{
    AssetResult, Cancellation, Code, DocumentView, Element, LimitReason, Limits, MeshId, Report,
    Tally,
};
use ad_document::{AssetDocument, Influence, MeshPrimitive, MorphPrimitive};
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

/// Why the vertices of a primitive cannot be compared exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamGap {
    /// Deformation data does not cover every vertex.
    Uncovered,
    /// R9: a morph target moves TANGENT, which is not read.
    MorphTangents,
}
impl StreamGap {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Uncovered => "данные деформации не покрывают вершины",
            Self::MorphTangents => {
                "у морф-цели есть дельты касательных (TANGENT), их программа пока не читает"
            }
        }
    }
}

impl<'a> VertexStreams<'a> {
    /// The primitive's streams with its deformation data, or why they cannot
    /// be compared exactly.
    pub fn new(
        mesh: &'a MeshPrimitive,
        influences: Option<&'a [Influence]>,
        morph: Option<&'a MorphPrimitive>,
    ) -> Result<Self, StreamGap> {
        let n = mesh.positions.len();
        let fits = influences.is_none_or(|v| v.len() == n)
            && morph.is_none_or(|m| {
                m.targets.iter().all(|t| {
                    t.positions.len() == n && t.normals.as_ref().is_none_or(|v| v.len() == n)
                })
            });
        if !fits {
            return Err(StreamGap::Uncovered);
        }
        if morph.is_some_and(|m| m.targets.iter().any(|t| t.tangents)) {
            return Err(StreamGap::MorphTangents);
        }
        Ok(Self {
            mesh,
            influences,
            morph,
        })
    }
    /// The document's own primitive `id` with its deformation data (None:
    /// no such primitive).
    pub fn of(document: &'a AssetDocument, id: MeshId) -> Option<Result<Self, StreamGap>> {
        let view = document.view();
        if id.0 >= view.primitives().len() {
            return None;
        }
        Some(Self::new(
            view.primitive(id),
            view.influences(id),
            view.morph(id),
        ))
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
    for (i, mesh) in view.primitives().iter().enumerate() {
        cancel.check()?;
        if limits.only.is_some_and(|only| only.0 != i) {
            continue;
        }
        let id = MeshId(i);
        let n = mesh.positions.len();
        // ADR-0070 3b: a candidate's own influences and targets.
        let streams = match VertexStreams::new(mesh, view.influences(id), view.morph(id)) {
            Ok(streams) => streams,
            // No exact comparison is possible, so no G012 for this
            // primitive, with the reason in its coverage.
            Err(gap) => {
                let reason = match gap {
                    StreamGap::Uncovered => LimitReason::Unsupported,
                    StreamGap::MorphTangents => LimitReason::MorphTangents,
                };
                report.omit(Code::DuplicateVertex, id, reason);
                continue;
            }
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
        let mut tally = Tally::with_cap(limits.samples);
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
