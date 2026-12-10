//! ADR-0048 object edits: a scene node gets a new local transform (move,
//! turn, scale by the object gizmo or a left-button drag) or is taken out of
//! the scene (delete). The document keeps the whole edit state; each edit
//! publishes a new state and Undo restores the previous one. Primitive data,
//! names and the node list never change; a taken-out node stays in the file
//! as an unused node.
use crate::{
    AssetDocument, AssetError, AssetResult, Cancellation, DocumentTag, ErrorCode, MeshId, NodeId,
    PreparedRemoval, RemovalPreview, indices::Alternate,
};
use std::collections::{BTreeMap, BTreeSet};

/// One object edit.
#[derive(Clone, Debug, PartialEq)]
pub enum NodeOp {
    /// Replace the node's local transform (column-major matrix).
    Local(NodeId, [[f32; 4]; 4]),
    /// Take the node (and so everything under it) out of the scene.
    Detach(NodeId),
    /// Several of the above as one edit (multi-selection move or delete):
    /// one Undo step.
    Many(std::sync::Arc<[NodeOp]>),
}

impl NodeOp {
    /// The moves of this edit, and whether it takes anything out.
    fn flatten(&self, locals: &mut Vec<(NodeId, [[f32; 4]; 4])>, detached: &mut bool) {
        match self {
            Self::Local(node, matrix) => locals.push((*node, NodeEdits::affine(*matrix))),
            Self::Detach(_) => *detached = true,
            Self::Many(ops) => ops.iter().for_each(|op| op.flatten(locals, detached)),
        }
    }
    /// Every node this edit moves or takes out.
    pub fn nodes(&self) -> Box<dyn Iterator<Item = NodeId> + '_> {
        match self {
            Self::Local(node, _) | Self::Detach(node) => Box::new(std::iter::once(*node)),
            Self::Many(ops) => Box::new(ops.iter().flat_map(NodeOp::nodes)),
        }
    }
}

/// ADR-0074: how a node moves in Basic (see `AssetDocument::motions`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// By its own transform (ADR-0048).
    Free,
    /// With the keys of its clips (a clip drives it, or the skeleton's root).
    Keyed,
    /// A joint inside a skeleton: moved in the Rig mode.
    Joint,
    /// Holds a skinned mesh: moved through its skeleton root.
    Skinned,
}

/// All object edits of a document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeEdits {
    pub locals: BTreeMap<usize, [[f32; 4]; 4]>,
    pub detached: BTreeSet<usize>,
}
impl NodeEdits {
    pub fn is_empty(&self) -> bool {
        self.locals.is_empty() && self.detached.is_empty()
    }
    /// Effective local transform of a node.
    pub fn local(&self, document: &AssetDocument, node: NodeId) -> [[f32; 4]; 4] {
        self.locals
            .get(&node.0)
            .copied()
            .unwrap_or(document.parts.nodes[node.0].local)
    }
    pub fn is_detached(&self, node: NodeId) -> bool {
        self.detached.contains(&node.0)
    }
    /// A local computed as P⁻¹·D·P·L carries float error in its bottom row
    /// (owner 2026-12-10: parts under a moved group of a diorama were
    /// refused); within 1e-5 the row is set to exactly (0, 0, 0, 1), as an
    /// affine matrix has it. Farther off it stays and `valid_local` refuses.
    pub fn affine(mut matrix: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
        let row = [matrix[0][3], matrix[1][3], matrix[2][3], matrix[3][3] - 1.];
        if row.iter().all(|v| v.abs() <= 1e-5) {
            matrix[0][3] = 0.;
            matrix[1][3] = 0.;
            matrix[2][3] = 0.;
            matrix[3][3] = 1.;
        }
        matrix
    }
    /// A local transform the file can store: finite and decomposable into
    /// translation, rotation and positive scale without shear.
    pub fn valid_local(matrix: [[f32; 4]; 4]) -> bool {
        let m = glam::Mat4::from_cols_array_2d(&matrix);
        if !m.is_finite() || m.row(3) != glam::Vec4::W {
            return false;
        }
        let (scale, rotation, translation) = m.to_scale_rotation_translation();
        if scale.min_element().is_nan() || scale.min_element() <= 1e-8 || !rotation.is_finite() {
            return false;
        }
        let back = glam::Mat4::from_scale_rotation_translation(scale, rotation, translation);
        let size = m.abs().to_cols_array().into_iter().fold(1f32, f32::max);
        m.abs_diff_eq(back, 1e-4 * size)
    }
    pub(crate) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.locals.len() * 96 + self.detached.len() * 32
    }
}

impl AssetDocument {
    /// ADR-0074 (owner 2026-12-09: «двигать любую модель»): how each node
    /// moves in Basic. A joint inside a skeleton moves in the Rig mode; a
    /// skinned-mesh node is moved through its skeleton root (glTF ignores
    /// its own transform); a node a clip drives in TRS — or the one root
    /// joint of its skeletons — moves with its keys; everything else, the
    /// skeleton's ancestors included, moves by its own transform.
    pub fn motions(&self) -> Vec<Motion> {
        let nodes = self.nodes();
        let mut motion = vec![Motion::Free; nodes.len()];
        for (node, animated) in self.trs_targets().into_iter().enumerate() {
            if animated {
                motion[node] = Motion::Keyed;
            }
        }
        let Some(rig) = self.rig() else {
            return motion;
        };
        for (index, skin) in rig.node_skins.iter().enumerate() {
            if skin.is_some()
                && let Some(slot) = motion.get_mut(index)
            {
                *slot = Motion::Skinned;
            }
        }
        let parents = parents(nodes);
        for skin in &rig.skins {
            // The joint every other joint hangs under carries the whole
            // skeleton (files may leave non-deforming bones out of the
            // joint list, so "parent is not a joint" is not enough).
            let root = common_ancestor(&parents, &skin.joints);
            for j in &skin.joints {
                if let Some(slot) = motion.get_mut(j.0) {
                    *slot = if Some(j.0) == root && *slot != Motion::Joint {
                        Motion::Keyed
                    } else {
                        Motion::Joint
                    };
                }
            }
        }
        motion
    }
    /// ADR-0074: the node that moves a skinned mesh — the lowest common
    /// ancestor of its skin's joints (None: not a skinned-mesh node, or the
    /// joints have no common ancestor).
    pub fn skeleton_root(&self, node: NodeId) -> Option<NodeId> {
        let rig = self.rig()?;
        let skin = rig.skins.get((*rig.node_skins.get(node.0)?)?)?;
        common_ancestor(&parents(self.nodes()), &skin.joints).map(NodeId)
    }
    /// Nodes a clip animates in translation, rotation or scale.
    pub(crate) fn trs_targets(&self) -> Vec<bool> {
        let mut marked = vec![false; self.nodes().len()];
        for clip in self.animation_clips() {
            for track in clip.tracks() {
                if let Some(slot) = marked.get_mut(track.node().0) {
                    *slot = true;
                }
            }
        }
        marked
    }
    pub fn node_edits(&self) -> &NodeEdits {
        &self.node_edits
    }
    /// Scene roots, without nodes taken out by object edits.
    pub fn scene_roots(&self) -> Vec<NodeId> {
        self.parts
            .roots
            .iter()
            .copied()
            .filter(|n| !self.node_edits.is_detached(*n))
            .collect()
    }
    /// Children of a node, without nodes taken out by object edits.
    pub fn scene_children(&self, node: NodeId) -> Vec<NodeId> {
        self.parts.nodes[node.0]
            .children
            .iter()
            .copied()
            .filter(|n| !self.node_edits.is_detached(*n))
            .collect()
    }
    /// ADR-0048: proposal for one object edit on top of the current edits.
    /// A transform equal to the current one is a verified no-op; an unknown
    /// node, a matrix the file cannot store or taking out the last visible
    /// node are refused.
    pub fn prepare_node_op(
        &self,
        expected: DocumentTag,
        op: NodeOp,
        cancel: &Cancellation,
    ) -> AssetResult<PreparedRemoval> {
        self.verify_tag(expected, cancel)?;
        let refused = |m: &str| AssetError::new(ErrorCode::Unsupported, m.to_string());
        // ADR-0074: joints move in the Rig mode; a skinned mesh through its
        // skeleton root; nodes with keys (and a skeleton root) move with
        // their keys.
        let motion = self.motions();
        let of = |node: NodeId| motion.get(node.0).copied().unwrap_or(Motion::Free);
        if op.nodes().any(|n| of(n) == Motion::Joint) {
            return Err(refused(
                "Отдельный сустав двигается в режиме Rig; здесь скелет двигается целиком за его корень.",
            ));
        }
        let mut locals = Vec::new();
        let mut detached = false;
        op.flatten(&mut locals, &mut detached);
        if locals.iter().any(|(n, _)| of(*n) == Motion::Skinned) {
            return Err(refused(
                "Узел скин-меша сам не двигает сетку (так устроен glTF): двигайте корень его скелета.",
            ));
        }
        if detached
            && op.nodes().any(|n| {
                of(n) == Motion::Keyed
                    && self
                        .rig()
                        .is_some_and(|r| r.skins.iter().any(|s| s.joints.contains(&n)))
            })
        {
            return Err(refused(
                "Корень скелета не удаляется: на нём держится скин.",
            ));
        }
        if locals.iter().any(|(n, _)| of(*n) == Motion::Keyed) {
            if detached {
                return Err(refused(
                    "Объект с анимацией двигается отдельной правкой: удаление и перемещение — по очереди.",
                ));
            }
            let moves: Vec<(NodeId, glam::Mat4)> = locals
                .iter()
                .map(|(n, m)| (*n, glam::Mat4::from_cols_array_2d(m)))
                .collect();
            return self.prepare_keyed_move(expected, &moves, cancel);
        }
        let mut edits = self.node_edits.clone();
        self.apply_node_op(&mut edits, &op, 0, cancel)?;
        // Something must stay in the scene.
        if !Self::shallow_edits(self, &edits).iter().any(|shown| *shown) {
            return Err(refused("The last object of the scene cannot be deleted"));
        }
        let first = self
            .parts
            .meshes
            .first()
            .ok_or_else(|| refused("A model without primitives has no objects to edit"))?;
        let triangles = first.indices.len() / 3;
        let bytes = edits.bytes();
        let replacement = (edits != self.node_edits).then(|| Alternate::Nodes(Box::new(edits)));
        Ok(PreparedRemoval::new(
            RemovalPreview {
                tag: expected,
                mesh: MeshId(0),
                before_triangles: triangles,
                after_triangles: triangles,
                before_vertices: first.positions.len(),
                after_vertices: first.positions.len(),
            },
            self.origin.clone(),
            replacement,
            bytes,
        ))
    }
    fn apply_node_op(
        &self,
        edits: &mut NodeEdits,
        op: &NodeOp,
        depth: usize,
        cancel: &Cancellation,
    ) -> AssetResult<()> {
        let refused = |m: &str| AssetError::new(ErrorCode::Unsupported, m.to_string());
        cancel.check()?;
        match op {
            NodeOp::Local(node, matrix) => {
                if node.0 >= self.parts.nodes.len() {
                    return Err(refused("Unknown object"));
                }
                let matrix = &NodeEdits::affine(*matrix);
                if !NodeEdits::valid_local(*matrix) {
                    return Err(refused(
                        "The new object transform cannot be stored (shear or invalid scale)",
                    ));
                }
                if *matrix == self.parts.nodes[node.0].local {
                    edits.locals.remove(&node.0);
                } else {
                    edits.locals.insert(node.0, *matrix);
                }
            }
            NodeOp::Detach(node) => {
                if node.0 >= self.parts.nodes.len() {
                    return Err(refused("Unknown object"));
                }
                edits.detached.insert(node.0);
            }
            NodeOp::Many(ops) => {
                if depth > 0 || ops.is_empty() || ops.len() > self.parts.nodes.len() * 2 {
                    return Err(refused("Invalid group of object edits"));
                }
                for op in ops.iter() {
                    self.apply_node_op(edits, op, depth + 1, cancel)?;
                }
            }
        }
        Ok(())
    }
    /// For each node: does it reach a primitive in the scene with `edits`?
    fn shallow_edits(document: &AssetDocument, edits: &NodeEdits) -> Vec<bool> {
        let nodes = &document.parts.nodes;
        let mut shown = vec![false; nodes.len()];
        let mut seen = vec![false; nodes.len()];
        let mut pending: Vec<usize> = document
            .parts
            .roots
            .iter()
            .map(|n| n.0)
            .filter(|n| !edits.detached.contains(n))
            .collect();
        while let Some(n) = pending.pop() {
            if n >= nodes.len() || seen[n] {
                continue;
            }
            seen[n] = true;
            shown[n] = !nodes[n].meshes.is_empty();
            pending.extend(
                nodes[n]
                    .children
                    .iter()
                    .map(|c| c.0)
                    .filter(|c| !edits.detached.contains(c)),
            );
        }
        shown
    }
}

/// Lowest common ancestor (or self) of `nodes`; None without one.
fn common_ancestor(parents: &[Option<usize>], nodes: &[NodeId]) -> Option<usize> {
    let chain = |mut n: usize| {
        let mut chain = vec![n];
        while let Some(p) = parents.get(n).copied().flatten() {
            if chain.len() > parents.len() {
                break;
            }
            chain.push(p);
            n = p;
        }
        chain
    };
    let mut common = chain(nodes.first()?.0);
    for node in &nodes[1..] {
        let other = chain(node.0);
        common.retain(|n| other.contains(n));
    }
    common.first().copied()
}

/// Parent of each node (the first one, if a malformed file has two).
fn parents(nodes: &[crate::Node]) -> Vec<Option<usize>> {
    let mut parents = vec![None; nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        for child in &node.children {
            if let Some(slot) = parents.get_mut(child.0) {
                slot.get_or_insert(index);
            }
        }
    }
    parents
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locals_must_be_storable_transforms() {
        let trs = glam::Mat4::from_scale_rotation_translation(
            glam::Vec3::new(1., 2., 3.),
            glam::Quat::from_rotation_y(0.7),
            glam::Vec3::new(4., 5., 6.),
        );
        assert!(NodeEdits::valid_local(trs.to_cols_array_2d()));
        let shear = glam::Mat4::from_cols_array_2d(&[
            [1., 0.5, 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ]);
        assert!(!NodeEdits::valid_local(shear.to_cols_array_2d()));
        let mut bad = glam::Mat4::IDENTITY.to_cols_array_2d();
        bad[0][0] = f32::NAN;
        assert!(!NodeEdits::valid_local(bad));
        assert!(!NodeEdits::valid_local(glam::Mat4::ZERO.to_cols_array_2d()));
        let mut projective = glam::Mat4::IDENTITY.to_cols_array_2d();
        projective[0][3] = 0.5;
        assert!(!NodeEdits::valid_local(projective));
        // Owner 2026-12-10: float error in the bottom row is set exact,
        // a real projective row is not.
        let mut noisy = trs.to_cols_array_2d();
        noisy[1][3] = 3e-9;
        noisy[3][3] = 1. - 6e-8;
        assert!(!NodeEdits::valid_local(noisy));
        assert!(NodeEdits::valid_local(NodeEdits::affine(noisy)));
        assert_eq!(NodeEdits::affine(projective), projective);
    }
}
