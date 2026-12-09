use crate::{
    AssetDocument, AssetError, AssetResult, Cancellation, DocumentView, ErrorCode,
    GeometrySnapshot, ImportLimits, NodeId,
};
use glam::{Mat4, Quat, Vec3, Vec4};
use std::{collections::HashSet, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrackKind {
    Translation,
    Rotation,
    Scale,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Interpolation {
    Step,
    Linear,
    CubicSpline,
}

#[derive(Clone, Copy)]
pub struct Transform {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

/// ADR-0074: a move that keeps a TRS node a TRS node at every key —
/// translation, rotation and one uniform scale (no shear, no axis scale).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Similarity {
    pub offset: Vec3,
    pub rotation: Quat,
    pub scale: f32,
}
impl Similarity {
    /// `matrix` as a similarity, or None when it shears or scales the axes
    /// differently (relative tolerance 1e-4).
    pub fn of(matrix: Mat4) -> Option<Self> {
        if !matrix.is_finite() || matrix.row(3) != glam::Vec4::W {
            return None;
        }
        let (scale, rotation, offset) = matrix.to_scale_rotation_translation();
        let uniform = scale.x;
        if !(uniform.is_finite() && uniform > 1e-8)
            || (scale - Vec3::splat(uniform)).abs().max_element() > 1e-4 * uniform
            || !rotation.is_finite()
        {
            return None;
        }
        let rotation = rotation.normalize();
        let back = Mat4::from_scale_rotation_translation(Vec3::splat(uniform), rotation, offset);
        let size = matrix
            .abs()
            .to_cols_array()
            .into_iter()
            .fold(1f32, f32::max);
        matrix.abs_diff_eq(back, 1e-4 * size).then_some(Self {
            offset,
            rotation,
            scale: uniform,
        })
    }
    /// The moved rest transform (same rule as the keys).
    pub fn apply(&self, base: Transform) -> Transform {
        let t = self.offset + self.rotation * Vec3::from_array(base.translation) * self.scale;
        Transform {
            translation: t.to_array(),
            rotation: (self.rotation * Quat::from_array(base.rotation))
                .normalize()
                .to_array(),
            scale: (Vec3::from_array(base.scale) * self.scale).to_array(),
        }
    }
}

impl Transform {
    pub(crate) fn matrix(self) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            Vec3::from_array(self.scale),
            Quat::from_array(self.rotation).normalize(),
            Vec3::from_array(self.translation),
        )
    }
}

pub struct Track {
    node: NodeId,
    base: Transform,
    kind: TrackKind,
    interpolation: Interpolation,
    times: Vec<f32>,
    values: Vec<[f32; 4]>,
    source_channel: Option<usize>,
    edited: bool,
}

fn invalid(message: &str) -> AssetError {
    AssetError::new(ErrorCode::InvalidFormat, message)
}

impl Track {
    pub fn new(
        node: NodeId,
        base: Transform,
        kind: TrackKind,
        interpolation: Interpolation,
        times: Vec<f32>,
        mut values: Vec<[f32; 4]>,
        cancel: &Cancellation,
    ) -> AssetResult<Self> {
        let stride = if interpolation == Interpolation::CubicSpline {
            3
        } else {
            1
        };
        if times.is_empty() || times.len().checked_mul(stride) != Some(values.len()) {
            return Err(invalid("Animation input/output counts do not match"));
        }
        let mut last = -1.;
        for (i, &time) in times.iter().enumerate() {
            if i % 4096 == 0 {
                cancel.check()?;
            }
            if !time.is_finite() || time < 0. || time <= last {
                return Err(invalid(
                    "Animation times must be finite and strictly increasing",
                ));
            }
            last = time;
            let keys = &mut values[i * stride..(i + 1) * stride];
            if keys.iter().flatten().any(|v| !v.is_finite()) {
                return Err(invalid("Non-finite animation key or tangent"));
            }
            if kind == TrackKind::Rotation {
                let value = &mut keys[stride / 2];
                let q = Quat::from_array(*value);
                if (q.length_squared() - 1.).abs() > 0.03 {
                    return Err(invalid("Animation rotation keys must be unit quaternions"));
                }
                *value = q.normalize().to_array();
            }
        }
        Ok(Self {
            node,
            base,
            kind,
            interpolation,
            times,
            values,
            source_channel: None,
            edited: false,
        })
    }

    pub fn from_source_channel(mut self, index: usize) -> Self {
        self.source_channel = Some(index);
        self
    }

    pub fn source_channel(&self) -> Option<usize> {
        self.source_channel
    }

    pub fn is_edited(&self) -> bool {
        self.edited
    }

    pub fn node(&self) -> NodeId {
        self.node
    }

    pub fn kind(&self) -> TrackKind {
        self.kind
    }

    pub fn interpolation(&self) -> Interpolation {
        self.interpolation
    }

    pub fn times(&self) -> &[f32] {
        &self.times
    }

    pub fn values(&self) -> &[[f32; 4]] {
        &self.values
    }

    fn sample(&self, time: f32) -> AssetResult<[f32; 4]> {
        let stride = if self.interpolation == Interpolation::CubicSpline {
            3
        } else {
            1
        };
        let at = |index| self.values[index * stride + stride / 2];
        let next = self.times.partition_point(|&key| key <= time);
        if next == 0 {
            return Ok(at(0));
        }
        let prev = next - 1;
        if next == self.times.len() || self.interpolation == Interpolation::Step {
            return Ok(at(prev));
        }
        let dt = self.times[next] - self.times[prev];
        let u = (time - self.times[prev]) / dt;
        let start = at(prev);
        let end = at(next);
        if self.interpolation == Interpolation::Linear && self.kind == TrackKind::Rotation {
            return Ok(Quat::from_array(start)
                .slerp(Quat::from_array(end), u)
                .to_array());
        }
        let start = Vec4::from_array(start);
        let end = Vec4::from_array(end);
        let value = if self.interpolation == Interpolation::CubicSpline {
            let outgoing = Vec4::from_array(self.values[prev * 3 + 2]);
            let incoming = Vec4::from_array(self.values[next * 3]);
            let u2 = u * u;
            let u3 = u2 * u;
            start * (2. * u3 - 3. * u2 + 1.)
                + outgoing * ((u3 - 2. * u2 + u) * dt)
                + end * (-2. * u3 + 3. * u2)
                + incoming * ((u3 - u2) * dt)
        } else {
            start.lerp(end, u)
        };
        if self.kind == TrackKind::Rotation {
            let q = Quat::from_array(value.to_array()).normalize();
            if q.is_finite() {
                return Ok(q.to_array());
            }
            return Err(invalid("Animation produced an invalid rotation"));
        }
        Ok(value.to_array())
    }
}

#[path = "clip_edit.rs"]
mod clip_edit;
pub use clip_edit::ClipEdit;
pub(crate) use clip_edit::animation_history_bytes;

#[derive(Clone)]
pub struct AnimationClip {
    pub name: String,
    pub duration: f32,
    tracks: Vec<Arc<Track>>,
    /// ADR-0065: morph weight channels (kept as the file has them).
    weights: Vec<Arc<crate::WeightTrack>>,
    edited: bool,
    id: u64,
    source_clip: Option<usize>,
}

impl AnimationClip {
    pub fn new(
        name: String,
        tracks: Vec<Track>,
        weights: Vec<crate::WeightTrack>,
        cancel: &Cancellation,
    ) -> AssetResult<Self> {
        Self::build(
            name,
            tracks.into_iter().map(Arc::new).collect(),
            weights.into_iter().map(Arc::new).collect(),
            false,
            cancel,
        )
    }

    fn build(
        name: String,
        tracks: Vec<Arc<Track>>,
        weights: Vec<Arc<crate::WeightTrack>>,
        edited: bool,
        cancel: &Cancellation,
    ) -> AssetResult<Self> {
        if tracks.is_empty() && weights.is_empty() {
            return Err(invalid("Animation clip has no channels"));
        }
        let mut weighted = HashSet::new();
        for track in &weights {
            if !weighted.insert(track.node().0) {
                return Err(invalid(
                    "Duplicate animation channel targeting the same property",
                ));
            }
        }
        let mut targets = HashSet::new();
        let mut duration: f32 = 0.;
        for track in &tracks {
            cancel.check()?;
            if !targets.insert((track.node.0, track.kind)) {
                return Err(invalid(
                    "Duplicate animation channel targeting the same property",
                ));
            }
            duration = duration.max(track.times[track.times.len() - 1]);
        }
        for track in &weights {
            duration = duration.max(track.times()[track.times().len() - 1]);
        }
        Ok(Self {
            name,
            duration,
            tracks,
            weights,
            edited,
            id: 0,
            source_clip: None,
        })
    }
}

impl AssetDocument {
    pub fn animation_clips(&self) -> &[Arc<AnimationClip>] {
        &self.animation_clips
    }

    pub fn with_animation_clips(
        mut self,
        clips: Vec<AnimationClip>,
        bases: Vec<Option<Transform>>,
    ) -> AssetResult<Self> {
        if self.revision() != 0
            || !self.animation_clips.is_empty()
            || (!bases.is_empty() && bases.len() != self.nodes().len())
            || clips
                .iter()
                .flat_map(|clip| &clip.tracks)
                .any(|track| track.node.0 >= self.nodes().len())
            || clips
                .iter()
                .flat_map(|clip| &clip.weights)
                .any(|track| track.node().0 >= self.nodes().len())
        {
            return Err(invalid("Animation does not match the loaded document"));
        }
        self.source_clip_count = clips.len();
        self.animation_clips = clips
            .into_iter()
            .enumerate()
            .map(|(index, mut clip)| {
                clip.id = index as u64;
                clip.source_clip = Some(index);
                Arc::new(clip)
            })
            .collect();
        self.animation_bases = bases;
        Ok(self)
    }

    /// Rigged, animated and morphing documents protect vertex streams and
    /// scene transforms from edits; removing triangles (index-only edits) is
    /// open to them (ADR-0070 §3a).
    pub fn is_read_only(&self) -> bool {
        self.rig().is_some() || self.source_clip_count != 0 || self.morphs.is_some()
    }

    pub fn source_clip_count(&self) -> usize {
        self.source_clip_count
    }

    pub fn animated_snapshot(
        &self,
        clip: usize,
        time: f32,
        limits: ImportLimits,
        cancel: &Cancellation,
    ) -> AssetResult<GeometrySnapshot> {
        self.view()
            .animated_snapshot(clip, time, None, limits, cancel)
    }
}

impl DocumentView<'_> {
    pub fn animated_snapshot(
        &self,
        clip: usize,
        time: f32,
        preview: Option<ChannelValue>,
        limits: ImportLimits,
        cancel: &Cancellation,
    ) -> AssetResult<GeometrySnapshot> {
        self.preview_snapshot(Some((clip, time, preview)), None, limits, cancel)
    }

    /// ADR-0070: the scene at a clip's time (None: the authored pose) with
    /// the morph sliders' weights over it (None or empty: none moved).
    pub fn preview_snapshot(
        &self,
        clip: Option<(usize, f32, Option<ChannelValue>)>,
        morph_preview: Option<&crate::MorphPreview>,
        limits: ImportLimits,
        cancel: &Cancellation,
    ) -> AssetResult<GeometrySnapshot> {
        let morph_preview = morph_preview.filter(|p| !p.is_empty());
        match clip {
            Some((clip, time, preview)) => {
                let locals = self.pose_locals(clip, time, preview, cancel)?;
                let weights = self.pose_weights(clip, time, cancel)?;
                self.snapshot_with_pose(
                    Some(&locals),
                    Some(&weights),
                    morph_preview,
                    limits,
                    cancel,
                )
            }
            None => self.snapshot_with_pose(None, None, morph_preview, limits, cancel),
        }
    }

    /// ADR-0065: animated morph weights per node at `time` (None: not
    /// animated in this clip).
    fn pose_weights(
        &self,
        clip: usize,
        time: f32,
        cancel: &Cancellation,
    ) -> AssetResult<Vec<Option<Vec<f32>>>> {
        let clip = self
            .animation_clip(clip)
            .ok_or_else(|| invalid("Unknown animation clip"))?;
        let mut weights = vec![None; self.nodes().len()];
        for track in &clip.weights {
            cancel.check()?;
            if let Some(slot) = weights.get_mut(track.node().0) {
                *slot = Some(track.sample(time.clamp(0., clip.duration)));
            }
        }
        Ok(weights)
    }

    /// Animated local matrices of a clip at `time` (None: authored local).
    fn pose_locals(
        &self,
        clip: usize,
        time: f32,
        preview: Option<ChannelValue>,
        cancel: &Cancellation,
    ) -> AssetResult<Vec<Option<Mat4>>> {
        let clip = self
            .animation_clip(clip)
            .ok_or_else(|| invalid("Unknown animation clip"))?;
        if !time.is_finite() {
            return Err(invalid("Animation time must be finite"));
        }
        let mut pose = vec![None; self.nodes().len()];
        for track in &clip.tracks {
            cancel.check()?;
            let value = track.sample(time.clamp(0., clip.duration))?;
            let transform = pose[track.node.0].get_or_insert(track.base);
            transform.set(track.kind, value);
        }
        if let Some(preview) = preview {
            let base = self.document().animation_base(preview.node)?;
            let value = normalize_key(preview.kind, preview.value)?;
            pose[preview.node.0]
                .get_or_insert(base)
                .set(preview.kind, value);
        }
        Ok(pose
            .into_iter()
            .map(|transform| transform.map(Transform::matrix))
            .collect())
    }

    /// World matrix of every node in the scene (placement and object edits
    /// included; detached and unreachable nodes are None), in the authored
    /// pose or in `pose` = (clip, time, preview). Used for the skeleton
    /// overlay; cheap, no geometry.
    pub fn node_worlds(
        &self,
        pose: Option<(usize, f32, Option<ChannelValue>)>,
        cancel: &Cancellation,
    ) -> AssetResult<Vec<Option<[[f32; 4]; 4]>>> {
        let locals = match pose {
            Some((clip, time, preview)) => Some(self.pose_locals(clip, time, preview, cancel)?),
            None => None,
        };
        let document = self.document();
        let nodes = self.nodes();
        let edits = self.node_edits();
        let mut worlds = vec![None; nodes.len()];
        let mut pending: Vec<_> = document
            .roots()
            .iter()
            .filter(|id| !edits.is_detached(**id))
            .map(|id| (*id, self.placement().matrix()))
            .collect();
        while let Some((id, parent)) = pending.pop() {
            cancel.check()?;
            let Some(slot) = worlds.get_mut(id.0) else {
                continue;
            };
            if slot.is_some() {
                continue; // a cycle or a second parent: the snapshot refuses these
            }
            let local = locals
                .as_ref()
                .and_then(|locals| locals[id.0])
                .unwrap_or_else(|| self.local(id));
            let world = parent * local;
            *slot = Some(world.to_cols_array_2d());
            pending.extend(
                nodes[id.0]
                    .children
                    .iter()
                    .filter(|child| !edits.is_detached(**child))
                    .map(|child| (*child, world)),
            );
        }
        Ok(worlds)
    }

    /// World matrix of `node` at `samples` evenly spaced times of `clip`
    /// (first 0, last the duration), for root-motion measurement (ANIM-05).
    /// Only the node's ancestor chain is multiplied; the result matches
    /// `node_worlds` for that node. Refused when the node is not reachable
    /// from a scene root or is detached.
    pub fn node_path(
        &self,
        node: NodeId,
        clip: usize,
        samples: usize,
        cancel: &Cancellation,
    ) -> AssetResult<Vec<(f32, [[f32; 4]; 4])>> {
        let duration = self
            .animation_clip(clip)
            .ok_or_else(|| invalid("Unknown animation clip"))?
            .duration;
        let document = self.document();
        let edits = self.node_edits();
        let nodes = self.nodes();
        if node.0 >= nodes.len() {
            return Err(invalid("Unknown node"));
        }
        let mut parents = vec![None; nodes.len()];
        for (index, item) in nodes.iter().enumerate() {
            for child in &item.children {
                if let Some(slot) = parents.get_mut(child.0) {
                    *slot = Some(NodeId(index));
                }
            }
        }
        let mut chain = vec![node];
        while let Some(parent) = parents[chain[chain.len() - 1].0] {
            if chain.len() > nodes.len() {
                return Err(invalid("The node hierarchy has a cycle"));
            }
            chain.push(parent);
        }
        let top = chain[chain.len() - 1];
        if !document.roots().contains(&top) || chain.iter().any(|id| edits.is_detached(*id)) {
            return Err(invalid("The node is not in the scene"));
        }
        let samples = samples.clamp(2, 4096);
        (0..samples)
            .map(|i| {
                let time = duration * i as f32 / (samples - 1) as f32;
                let locals = self.pose_locals(clip, time, None, cancel)?;
                let mut world = self.placement().matrix();
                for id in chain.iter().rev() {
                    world *= locals[id.0].unwrap_or_else(|| self.local(*id));
                }
                Ok((time, world.to_cols_array_2d()))
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelValue {
    pub node: NodeId,
    pub kind: TrackKind,
    pub value: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimationKey {
    pub clip: usize,
    pub time: f32,
    pub channel: ChannelValue,
    pub remove: bool,
}

impl Transform {
    fn get(self, kind: TrackKind) -> [f32; 4] {
        match kind {
            TrackKind::Translation => {
                let [x, y, z] = self.translation;
                [x, y, z, 0.]
            }
            TrackKind::Rotation => self.rotation,
            TrackKind::Scale => {
                let [x, y, z] = self.scale;
                [x, y, z, 0.]
            }
        }
    }

    fn set(&mut self, kind: TrackKind, value: [f32; 4]) {
        let [x, y, z, _] = value;
        match kind {
            TrackKind::Translation => self.translation = [x, y, z],
            TrackKind::Rotation => self.rotation = value,
            TrackKind::Scale => self.scale = [x, y, z],
        }
    }
}

fn normalize_key(kind: TrackKind, mut value: [f32; 4]) -> AssetResult<[f32; 4]> {
    if value.iter().any(|v| !v.is_finite()) {
        return Err(invalid("Значение ключа должно быть конечным"));
    }
    if kind == TrackKind::Rotation {
        let q = Quat::from_array(value);
        if (q.length_squared() - 1.).abs() > 0.03 {
            return Err(invalid("Поворот ключа должен быть единичным кватернионом"));
        }
        return Ok(q.normalize().to_array());
    }
    value[3] = 0.;
    Ok(value)
}

impl AnimationClip {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn source_clip(&self) -> Option<usize> {
        self.source_clip
    }

    /// The same clip with `node`'s tracks on a new rest `base` (RIG-03:
    /// the joint's rest pose changed; keys stay, the file's channels too).
    pub(crate) fn rebased(&self, node: NodeId, base: Transform) -> Self {
        let mut clip = self.clone();
        clip.tracks = self
            .tracks
            .iter()
            .map(|track| {
                if track.node != node {
                    return track.clone();
                }
                Arc::new(Track {
                    node: track.node,
                    base,
                    kind: track.kind,
                    interpolation: track.interpolation,
                    times: track.times.clone(),
                    values: track.values.clone(),
                    source_channel: track.source_channel,
                    edited: track.edited,
                })
            })
            .collect();
        clip
    }

    /// ADR-0074: the same clip with `node` moved by a parent-space
    /// similarity M = T(offset)·R(rotation)·S(scale): M·T(t)·R(q)·S(s) =
    /// T(offset + scale·R·t)·R(R·q)·S(scale·s), so every key maps on its
    /// own and the clip plays the same motion at the new place. Cubic
    /// tangents take the linear part only; slerp and lerp commute with it.
    pub(crate) fn moved(&self, node: NodeId, base: Transform, by: &Similarity) -> Self {
        let mut clip = self.clone();
        clip.edited = true;
        clip.tracks = self
            .tracks
            .iter()
            .map(|track| {
                if track.node != node {
                    return track.clone();
                }
                let cubic = track.interpolation == Interpolation::CubicSpline;
                let values = track
                    .values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let tangent = cubic && i % 3 != 1;
                        match track.kind {
                            TrackKind::Translation => {
                                let p = by.rotation * Vec3::new(v[0], v[1], v[2]) * by.scale;
                                let p = if tangent { p } else { p + by.offset };
                                [p.x, p.y, p.z, 0.]
                            }
                            TrackKind::Rotation => {
                                let q = by.rotation * Quat::from_array(*v);
                                if tangent { q } else { q.normalize() }.to_array()
                            }
                            TrackKind::Scale => {
                                [v[0] * by.scale, v[1] * by.scale, v[2] * by.scale, 0.]
                            }
                        }
                    })
                    .collect();
                Arc::new(Track {
                    node: track.node,
                    base,
                    kind: track.kind,
                    interpolation: track.interpolation,
                    times: track.times.clone(),
                    values,
                    source_channel: track.source_channel,
                    edited: true,
                })
            })
            .collect();
        clip
    }

    pub fn tracks(&self) -> &[Arc<Track>] {
        &self.tracks
    }

    /// ADR-0065: the clip's morph weight channels.
    pub fn weights(&self) -> &[Arc<crate::WeightTrack>] {
        &self.weights
    }

    pub fn track(&self, node: NodeId, kind: TrackKind) -> Option<&Track> {
        self.tracks
            .iter()
            .map(Arc::as_ref)
            .find(|t| t.node == node && t.kind == kind)
    }

    pub fn is_edited(&self) -> bool {
        self.edited
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            + self.name.capacity()
            + self.tracks.capacity() * size_of::<Arc<Track>>()
            + self
                .tracks
                .iter()
                .map(|track| {
                    size_of::<Track>()
                        + track.times.capacity() * size_of::<f32>()
                        + track.values.capacity() * size_of::<[f32; 4]>()
                })
                .sum::<usize>()
            + self
                .weights
                .iter()
                .map(|track| track.retained_bytes())
                .sum::<usize>()
    }
}

impl AssetDocument {
    fn animation_base(&self, node: NodeId) -> AssetResult<Transform> {
        self.animation_bases
            .get(node.0)
            .copied()
            .flatten()
            .ok_or_else(|| {
                AssetError::new(
                    ErrorCode::Unsupported,
                    "У этого узла матричная трансформация",
                )
            })
    }

    /// The node's rest translation, rotation and scale (None: matrix node).
    pub fn rest_transform(&self, node: NodeId) -> Option<Transform> {
        self.animation_bases.get(node.0).copied().flatten()
    }

    pub fn can_animate_node(&self, node: NodeId) -> bool {
        self.animation_bases
            .get(node.0)
            .is_some_and(Option::is_some)
    }

    pub fn animation_value(
        &self,
        clip: usize,
        node: NodeId,
        kind: TrackKind,
        time: f32,
    ) -> AssetResult<[f32; 4]> {
        let clip = self
            .animation_clips
            .get(clip)
            .ok_or_else(|| invalid("Unknown animation clip"))?;
        match clip.track(node, kind) {
            Some(track) => track.sample(time),
            None => Ok(self.animation_base(node)?.get(kind)),
        }
    }

    pub fn prepare_animation_key(
        &self,
        expected: crate::DocumentTag,
        key: AnimationKey,
        cancel: &Cancellation,
    ) -> AssetResult<crate::PreparedRemoval> {
        use crate::indices::budget;

        self.verify_tag(expected, cancel)?;
        if !key.time.is_finite() || key.time < 0. {
            return Err(invalid(
                "Время ключа должно быть конечным и неотрицательным",
            ));
        }
        let clip = self
            .animation_clips
            .get(key.clip)
            .ok_or_else(|| invalid("Unknown animation clip"))?;
        let ChannelValue { node, kind, value } = key.channel;
        let base = self.animation_base(node)?;
        let mut tracks = Vec::new();
        tracks
            .try_reserve_exact(clip.tracks.len() + 1)
            .map_err(|_| budget())?;
        tracks.extend(clip.tracks.iter().cloned());
        let index = tracks.iter().position(|t| t.node == node && t.kind == kind);
        let changed = if let Some(index) = index {
            match tracks[index].edit_key(key, cancel)? {
                TrackEdit::Same => false,
                TrackEdit::Replace(track) => {
                    tracks[index] = Arc::new(track);
                    true
                }
                TrackEdit::Remove => {
                    tracks.remove(index);
                    true
                }
            }
        } else if key.remove {
            false
        } else {
            let mut track = Track::new(
                node,
                base,
                kind,
                Interpolation::Linear,
                vec![key.time],
                vec![normalize_key(kind, value)?],
                cancel,
            )?;
            track.edited = true;
            tracks.push(Arc::new(track));
            true
        };
        if tracks.is_empty() && clip.weights.is_empty() {
            return Err(AssetError::new(
                ErrorCode::Unsupported,
                "В клипе должен остаться хотя бы один канал",
            ));
        }
        let replacement = if changed {
            let next = clip.with_tracks(tracks, cancel)?;
            let mut clips = self.copy_clip_list(0)?;
            clips[key.clip] = Arc::new(next);
            Some(clips)
        } else {
            None
        };
        self.animation_plan(expected, replacement, cancel)
    }
}

enum TrackEdit {
    Same,
    Remove,
    Replace(Track),
}

impl Track {
    fn edit_key(&self, key: AnimationKey, cancel: &Cancellation) -> AssetResult<TrackEdit> {
        let search = self
            .times
            .binary_search_by(|time| time.partial_cmp(&key.time).expect("finite times"));
        let stride = if self.interpolation == Interpolation::CubicSpline {
            3
        } else {
            1
        };
        let mut value = key.channel.value;
        if key.remove {
            if search.is_err() {
                return Ok(TrackEdit::Same);
            }
            if self.times.len() == 1 {
                return Ok(TrackEdit::Remove);
            }
        } else {
            if let Ok(i) = search
                && self.values[i * stride + stride / 2] == value
            {
                return Ok(TrackEdit::Same);
            }
            value = normalize_key(self.kind, value)?;
            if self.kind == TrackKind::Rotation {
                let reference = match search {
                    Ok(i) => self.values[i * stride + stride / 2],
                    Err(i) => self.values[i.saturating_sub(1) * stride + stride / 2],
                };
                if Quat::from_array(reference).dot(Quat::from_array(value)) < 0. {
                    value = value.map(|v| -v);
                }
            }
            if let Ok(i) = search
                && self.values[i * stride + stride / 2] == value
            {
                return Ok(TrackEdit::Same);
            }
        }
        let mut times = Vec::new();
        let mut values = Vec::new();
        times
            .try_reserve_exact(self.times.len() + 1)
            .map_err(|_| crate::indices::budget())?;
        values
            .try_reserve_exact(self.values.len() + stride)
            .map_err(|_| crate::indices::budget())?;
        for block in self.times.chunks(4096) {
            cancel.check()?;
            times.extend_from_slice(block);
        }
        for block in self.values.chunks(4096) {
            cancel.check()?;
            values.extend_from_slice(block);
        }
        match search {
            Ok(i) if key.remove => {
                times.remove(i);
                values.drain(i * stride..(i + 1) * stride);
            }
            Ok(i) => values[i * stride + stride / 2] = value,
            Err(i) => {
                times.insert(i, key.time);
                if stride == 3 {
                    values.splice(i * stride..i * stride, [[0.; 4], value, [0.; 4]]);
                } else {
                    values.insert(i, value);
                }
            }
        }
        let interpolation = if times.len() == 1 && stride == 3 {
            let only = values[1];
            values.clear();
            values.push(only);
            Interpolation::Linear
        } else {
            self.interpolation
        };
        Ok(TrackEdit::Replace(Self {
            node: self.node,
            base: self.base,
            kind: self.kind,
            interpolation,
            times,
            values,
            source_channel: self.source_channel,
            edited: true,
        }))
    }
}
