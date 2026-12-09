//! Read-only document views: the current data, or one primitive's proposed
//! indices — or, for a vertex compaction, its whole proposed primitive — at
//! the revision a successful command would produce (ADR-0031, ADR-0033).
use crate::{
    AssetDocument, AssetError, AssetResult, Cancellation, DocumentTag, ErrorCode, MeshId,
    MeshPrimitive, PreparedRemoval,
};
use std::sync::Arc;

/// Proposed data for one primitive: new indices over the current vertex
/// streams, or a complete replacement primitive with its source-vertex map.
#[derive(Clone, Copy)]
pub(crate) enum CandidateData<'a> {
    Indices(&'a [u32]),
    Primitive(
        &'a MeshPrimitive,
        Option<&'a [u32]>,
        bool,
        Option<&'a crate::indices::Deform>,
    ),
    /// ADR-0041: a new model placement; primitives stay current.
    Placement(crate::Placement),
    /// ADR-0048: a new object edit state; primitives stay current.
    Nodes(&'a crate::NodeEdits),
    Animation(&'a [Arc<crate::AnimationClip>]),
    /// RIG-03: a new skeleton state; primitives stay current.
    Skeleton(&'a crate::joint_edit::Skeleton),
}
impl<'a> CandidateData<'a> {
    /// Proposed indices, or None when the primitive data stays current.
    fn indices(self) -> Option<&'a [u32]> {
        match self {
            Self::Indices(v) => Some(v),
            Self::Primitive(p, ..) => Some(&p.indices),
            Self::Placement(_) | Self::Nodes(_) | Self::Animation(..) | Self::Skeleton(_) => None,
        }
    }
}

/// Proposed change for one source primitive. Constructed only from guarded
/// command data; still validated again by `AssetDocument::candidate_view`.
#[derive(Clone, Copy)]
pub struct CandidateIndices<'a> {
    base: DocumentTag,
    next: DocumentTag,
    owner: &'a Arc<()>,
    mesh: MeshId,
    data: CandidateData<'a>,
}
impl<'a> CandidateIndices<'a> {
    pub(crate) fn new(
        document: &'a AssetDocument,
        mesh: MeshId,
        data: CandidateData<'a>,
    ) -> AssetResult<Self> {
        if mesh.0 >= document.parts.meshes.len() {
            return Err(invalid());
        }
        let base = document.tag();
        let revision = base.revision.checked_add(1).ok_or_else(|| {
            AssetError::new(ErrorCode::ResourceLimit, "Document revision limit reached")
        })?;
        Ok(Self {
            base,
            next: DocumentTag {
                document: base.document,
                revision,
            },
            owner: &document.origin,
            mesh,
            data,
        })
    }
    pub fn mesh(&self) -> MeshId {
        self.mesh
    }
    /// Tag the document will carry if this exact change is published.
    pub fn tag(&self) -> DocumentTag {
        self.next
    }
    /// True when publication replaces the vertex streams (ADR-0033).
    pub fn changes_vertices(&self) -> bool {
        matches!(self.data, CandidateData::Primitive(..))
    }
    /// True when publication only changes the model placement (ADR-0041).
    pub fn changes_placement(&self) -> bool {
        matches!(self.data, CandidateData::Placement(_))
    }
    /// True when publication only changes object edits (ADR-0048).
    pub fn changes_nodes(&self) -> bool {
        matches!(self.data, CandidateData::Nodes(_))
    }
    pub fn changes_animation(&self) -> bool {
        matches!(self.data, CandidateData::Animation(..))
    }
    /// True when publication changes the skeleton (RIG-03).
    pub fn changes_skeleton(&self) -> bool {
        matches!(self.data, CandidateData::Skeleton(_))
    }
}

/// Immutable view used by snapshots and analysis. A candidate view never
/// mutates the document and carries the future tag, so derived data can be
/// prepared before publication and becomes current only after it.
#[derive(Clone, Copy)]
pub struct DocumentView<'a> {
    document: &'a AssetDocument,
    tag: DocumentTag,
    candidate: Option<(MeshId, CandidateData<'a>)>,
}
impl<'a> DocumentView<'a> {
    fn animation_list(&self) -> &'a [Arc<crate::AnimationClip>] {
        match self.candidate {
            Some((_, CandidateData::Animation(clips))) => clips,
            Some((_, CandidateData::Skeleton(s))) => &s.clips,
            _ => self.document.animation_clips(),
        }
    }
    pub fn animation_clip(&self, index: usize) -> Option<&'a crate::AnimationClip> {
        self.animation_list().get(index).map(Arc::as_ref)
    }
    pub fn animation_clips(&self) -> impl ExactSizeIterator<Item = &'a crate::AnimationClip> {
        self.animation_list().iter().map(Arc::as_ref)
    }
    pub fn animations_changed(&self) -> bool {
        let clips = self.animation_list();
        clips.len() != self.document.source_clip_count()
            || clips.iter().any(|clip| clip.is_edited())
    }
    pub fn document(&self) -> &'a AssetDocument {
        self.document
    }
    /// Scene nodes as seen through this view (RIG-03 adds joints).
    pub fn nodes(&self) -> &'a [crate::Node] {
        match self.candidate {
            Some((_, CandidateData::Skeleton(s))) => &s.nodes,
            _ => self.document.nodes(),
        }
    }
    /// Skins as seen through this view.
    pub fn rig(&self) -> Option<&'a crate::RigInspection> {
        match self.candidate {
            Some((_, CandidateData::Skeleton(s))) => s.rig.as_ref(),
            _ => self.document.rig(),
        }
    }
    /// Nodes renamed since opening, as seen through this view.
    pub fn renamed(&self) -> &'a std::collections::BTreeSet<usize> {
        match self.candidate {
            Some((_, CandidateData::Skeleton(s))) => &s.renamed,
            _ => self.document.renamed_nodes(),
        }
    }
    /// Nodes with a new rest transform, as seen through this view.
    pub fn rested(&self) -> &'a std::collections::BTreeSet<usize> {
        match self.candidate {
            Some((_, CandidateData::Skeleton(s))) => &s.rested,
            _ => self.document.rested_nodes(),
        }
    }
    /// Rest TRS of a node as seen through this view (None: matrix node).
    pub fn rest_transform(&self, node: crate::NodeId) -> Option<crate::Transform> {
        match self.candidate {
            Some((_, CandidateData::Skeleton(s))) => s.bases.get(node.0).copied().flatten(),
            _ => self.document.rest_transform(node),
        }
    }
    /// The export must write nodes, names, skins or weights (RIG-03/04).
    pub fn skeleton_changed(&self) -> bool {
        let restructured = match self.candidate {
            Some((_, CandidateData::Skeleton(s))) => s.restructured,
            _ => self.document.is_restructured(),
        };
        restructured
            || self.nodes().len() != self.document.source_node_count()
            || !self.renamed().is_empty()
    }
    /// Effective local transform of a node through this view.
    pub(crate) fn local(&self, node: crate::NodeId) -> glam::Mat4 {
        glam::Mat4::from_cols_array_2d(
            self.node_edits()
                .locals
                .get(&node.0)
                .unwrap_or(&self.nodes()[node.0].local),
        )
    }
    pub fn tag(&self) -> DocumentTag {
        self.tag
    }
    pub fn is_candidate(&self) -> bool {
        self.candidate.is_some()
    }
    /// Every source primitive as seen through this view, once each.
    pub fn primitives(&self) -> Primitives<'a> {
        Primitives { view: *self }
    }
    /// One source primitive as seen through this view. For an index-only
    /// candidate the vertex streams are current; read indices via `indices`.
    pub fn primitive(&self, mesh: MeshId) -> &'a MeshPrimitive {
        match self.candidate {
            Some((id, CandidateData::Primitive(p, ..))) if id == mesh => p,
            _ => &self.document.parts.meshes[mesh.0],
        }
    }
    /// Indices of a source primitive as seen through this view.
    pub fn indices(&self, mesh: MeshId) -> &'a [u32] {
        match self
            .candidate
            .and_then(|(id, data)| (id == mesh).then(|| data.indices()))
        {
            Some(Some(indices)) => indices,
            _ => &self.document.parts.meshes[mesh.0].indices,
        }
    }
    /// Object edits as seen through this view (ADR-0048).
    pub fn node_edits(&self) -> &'a crate::NodeEdits {
        match self.candidate {
            Some((_, CandidateData::Nodes(e))) => e,
            Some((_, CandidateData::Skeleton(s))) => &s.edits,
            _ => self.document.node_edits(),
        }
    }
    /// Model placement as seen through this view (ADR-0041).
    pub fn placement(&self) -> crate::Placement {
        match self.candidate {
            Some((_, CandidateData::Placement(p))) => p,
            _ => self.document.placement(),
        }
    }
    /// Map from this view's vertices to original source vertices; `None` is
    /// the identity (ADR-0033).
    pub fn source_vertices(&self, mesh: MeshId) -> Option<&'a [u32]> {
        match self.candidate {
            Some((id, CandidateData::Primitive(_, map, ..))) if id == mesh => map,
            _ => self.document.source_vertices(mesh),
        }
    }
    /// True when this view's NORMAL stream of the primitive was rewritten
    /// (ADR-0036/0037) and must be exported from document values.
    pub fn normals_changed(&self, mesh: MeshId) -> bool {
        match self.candidate {
            Some((id, CandidateData::Primitive(_, _, normals, _))) if id == mesh => normals,
            _ => self.document.normals_changed(mesh),
        }
    }
    /// ADR-0070 3b: the primitive's skin influences as seen through this view
    /// (a vertex repair's candidate brings its own; None: not skinned).
    pub fn influences(&self, mesh: MeshId) -> Option<&'a [crate::Influence]> {
        match self.candidate {
            Some((id, CandidateData::Primitive(_, _, _, Some(d)))) if id == mesh => {
                d.influences.as_deref()
            }
            _ => self.rig()?.weights(mesh),
        }
    }
    /// ADR-0070 3b: the primitive's morph targets as seen through this view.
    pub fn morph(&self, mesh: MeshId) -> Option<&'a crate::MorphPrimitive> {
        match self.candidate {
            Some((id, CandidateData::Primitive(_, _, _, Some(d)))) if id == mesh => {
                d.morph.as_deref()
            }
            _ => self.document.morphs()?.primitive(mesh),
        }
    }
    /// ADR-0070 3b: this view's skins and influences equal `other`'s
    /// (read-back of a saved copy).
    pub fn rig_matches(
        &self,
        other: Option<&crate::RigInspection>,
        cancel: &Cancellation,
    ) -> AssetResult<bool> {
        match (self.rig(), other) {
            (None, None) => Ok(true),
            (Some(a), Some(b)) => a.matches_with(b, |mesh| self.influences(MeshId(mesh)), cancel),
            _ => Ok(false),
        }
    }
    /// ADR-0070 3b: source vertex pairs [removed, kept] merged so far.
    pub fn merged(&self, mesh: MeshId) -> &'a [[u32; 2]] {
        match self.candidate {
            Some((id, CandidateData::Primitive(_, _, _, Some(d)))) if id == mesh => {
                d.merged.as_deref().unwrap_or(&[])
            }
            _ => self.document.merged[mesh.0].as_deref().unwrap_or(&[]),
        }
    }
}

/// Source primitives through a view; a candidate primitive replaces its slot.
#[derive(Clone, Copy)]
pub struct Primitives<'a> {
    view: DocumentView<'a>,
}
impl<'a> Primitives<'a> {
    pub fn len(&self) -> usize {
        self.view.document.parts.meshes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, index: usize) -> Option<&'a MeshPrimitive> {
        (index < self.len()).then(|| self.view.primitive(MeshId(index)))
    }
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &'a MeshPrimitive> + 'a {
        let view = self.view;
        (0..self.len()).map(move |i| view.primitive(MeshId(i)))
    }
}

fn invalid() -> AssetError {
    AssetError::new(
        ErrorCode::InvalidGeometry,
        "Candidate indices must be complete in-range triangles of an existing primitive",
    )
}

impl AssetDocument {
    pub fn view(&self) -> DocumentView<'_> {
        DocumentView {
            document: self,
            tag: self.tag(),
            candidate: None,
        }
    }
    /// Validates origin, current revision and every candidate index (and, for
    /// a replacement primitive, its stream lengths) before any derived read.
    /// Refusal leaves no partial state; nothing is mutated.
    pub fn candidate_view<'a>(
        &'a self,
        candidate: CandidateIndices<'a>,
        cancel: &Cancellation,
    ) -> AssetResult<DocumentView<'a>> {
        self.verify_tag(candidate.base, cancel)?;
        if !Arc::ptr_eq(candidate.owner, &self.origin) {
            return Err(AssetError::new(
                ErrorCode::Conflict,
                "Candidate belongs to another document",
            ));
        }
        let current = self
            .parts
            .meshes
            .get(candidate.mesh.0)
            .ok_or_else(invalid)?;
        let vertices = match candidate.data {
            CandidateData::Nodes(e) => {
                if e.locals
                    .keys()
                    .chain(e.detached.iter())
                    .any(|n| *n >= self.parts.nodes.len())
                    || e.locals
                        .values()
                        .any(|m| !crate::NodeEdits::valid_local(*m))
                {
                    return Err(invalid());
                }
                cancel.check()?;
                return Ok(DocumentView {
                    document: self,
                    tag: candidate.next,
                    candidate: Some((candidate.mesh, candidate.data)),
                });
            }
            CandidateData::Placement(p) => {
                if !p.valid() {
                    return Err(invalid());
                }
                cancel.check()?;
                return Ok(DocumentView {
                    document: self,
                    tag: candidate.next,
                    candidate: Some((candidate.mesh, candidate.data)),
                });
            }
            CandidateData::Skeleton(s) => {
                crate::joint_edit::valid_skeleton(self, s)?;
                cancel.check()?;
                return Ok(DocumentView {
                    document: self,
                    tag: candidate.next,
                    candidate: Some((candidate.mesh, candidate.data)),
                });
            }
            CandidateData::Animation(_) => {
                cancel.check()?;
                return Ok(DocumentView {
                    document: self,
                    tag: candidate.next,
                    candidate: Some((candidate.mesh, candidate.data)),
                });
            }
            CandidateData::Indices(_) => current.positions.len(),
            CandidateData::Primitive(p, map, _, deform) => {
                let n = p.positions.len();
                // ADR-0070 3b: the deformation data covers the new vertices.
                if deform.is_some_and(|d| {
                    d.influences.as_ref().is_some_and(|v| v.len() != n)
                        || d.morph.as_ref().is_some_and(|m| {
                            m.targets.iter().any(|t| {
                                t.positions.len() != n
                                    || t.normals.as_ref().is_some_and(|v| v.len() != n)
                            })
                        })
                }) {
                    return Err(invalid());
                }
                let channels_match = p.uv_channels.len() == current.uv_channels.len()
                    && p.uv_channels
                        .iter()
                        .zip(&current.uv_channels)
                        .all(|(a, b)| a.set == b.set && a.values.len() == n);
                if n == 0
                    || !channels_match
                    || p.normals.as_ref().is_some_and(|v| v.len() != n)
                    || p.tangents.as_ref().is_some_and(|v| v.len() != n)
                    || p.colors.as_ref().is_some_and(|v| v.len() != n)
                    || map.is_some_and(|m| m.len() != n)
                {
                    return Err(invalid());
                }
                n
            }
        };
        let indices = candidate.data.indices().ok_or_else(invalid)?;
        if indices.is_empty() || !indices.len().is_multiple_of(3) {
            return Err(invalid());
        }
        for (i, &index) in indices.iter().enumerate() {
            if i % 4096 == 0 {
                cancel.check()?;
            }
            if index as usize >= vertices {
                return Err(invalid());
            }
        }
        cancel.check()?;
        Ok(DocumentView {
            document: self,
            tag: candidate.next,
            candidate: Some((candidate.mesh, candidate.data)),
        })
    }
}

impl PreparedRemoval {
    /// Future data of a non-empty prepared command. A no-op never changes
    /// revision, so it has no candidate to preview and is refused.
    pub fn candidate<'a>(
        &'a self,
        document: &'a AssetDocument,
        cancel: &Cancellation,
    ) -> AssetResult<CandidateIndices<'a>> {
        self.indices_after(document, cancel)?;
        let Some(data) = self.data() else {
            return Err(AssetError::new(
                ErrorCode::Unsupported,
                "A no-op command has no candidate revision",
            ));
        };
        CandidateIndices::new(document, self.preview().mesh, data)
    }
}
