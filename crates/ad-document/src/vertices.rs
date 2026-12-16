//! ADR-0033: removing unused vertices of one primitive. The command publishes a
//! complete replacement primitive (streams compacted, indices renumbered,
//! material fields shared) together with its source-vertex map.
use crate::{
    AssetDocument, AssetError, AssetResult, Cancellation, DocumentTag, ImportLimits, MeshId,
    MeshPrimitive, PreparedRemoval, RemovalPreview, UvChannel,
    indices::{Alternate, budget},
};
use std::mem::size_of;
use std::sync::Arc;

fn invalid() -> AssetError {
    AssetError::new(
        crate::ErrorCode::InvalidGeometry,
        "Vertex removals must be sorted, unique, in range and unused by every triangle",
    )
}

/// Retained heap bytes of one primitive's vertex/index streams and source map
/// (capacity based), plus the boxed primitive header kept by history.
pub(crate) fn primitive_bytes(mesh: &MeshPrimitive, map: Option<&Vec<u32>>) -> AssetResult<usize> {
    let parts = [
        mesh.positions.capacity().checked_mul(12),
        mesh.normals
            .as_ref()
            .map_or(Some(0), |v| v.capacity().checked_mul(12)),
        mesh.tangents
            .as_ref()
            .map_or(Some(0), |v| v.capacity().checked_mul(16)),
        mesh.colors
            .as_ref()
            .map_or(Some(0), |v| v.capacity().checked_mul(16)),
        mesh.indices.capacity().checked_mul(4),
        map.map_or(Some(0), |v| v.capacity().checked_mul(4)),
        mesh.uv_channels
            .capacity()
            .checked_mul(size_of::<UvChannel>()),
        Some(size_of::<MeshPrimitive>()),
    ];
    let mut total = 0usize;
    for part in parts {
        total = part.and_then(|p| total.checked_add(p)).ok_or_else(budget)?;
    }
    for channel in &mesh.uv_channels {
        total = channel
            .values
            .capacity()
            .checked_mul(8)
            .and_then(|p| total.checked_add(p))
            .ok_or_else(budget)?;
    }
    Ok(total)
}

/// Keeps the values whose rank is not `u32::MAX`, in order.
fn gather<T: Copy>(
    values: &[T],
    rank: &[u32],
    kept: usize,
    cancel: &Cancellation,
) -> AssetResult<Vec<T>> {
    let mut result = Vec::new();
    result.try_reserve_exact(kept).map_err(|_| budget())?;
    for (i, (value, &r)) in values.iter().zip(rank).enumerate() {
        if i % 4096 == 0 {
            cancel.check()?;
        }
        if r != u32::MAX {
            result.push(*value);
        }
    }
    Ok(result)
}

/// Document-level guard for merges: every decoded stream bitwise equal.
fn same_streams(mesh: &MeshPrimitive, a: u32, b: u32) -> bool {
    fn bits<const N: usize>(v: &[[f32; N]], i: u32) -> Option<[u32; N]> {
        v.get(i as usize).map(|x| x.map(f32::to_bits))
    }
    fn optional<const N: usize>(v: &Option<Vec<[f32; N]>>, a: u32, b: u32) -> bool {
        v.as_deref().is_none_or(|v| bits(v, a) == bits(v, b))
    }
    bits(&mesh.positions, a).is_some()
        && bits(&mesh.positions, a) == bits(&mesh.positions, b)
        && optional(&mesh.normals, a, b)
        && optional(&mesh.tangents, a, b)
        && optional(&mesh.colors, a, b)
        && mesh
            .uv_channels
            .iter()
            .all(|c| bits(&c.values, a) == bits(&c.values, b))
}

/// ADR-0070 3b: the two vertices deform alike — the same joint slots and
/// weight bits, and bitwise the same POSITION / NORMAL delta in every
/// target.
fn same_deformation(
    influences: Option<&[crate::Influence]>,
    morph: Option<&crate::MorphPrimitive>,
    a: u32,
    b: u32,
) -> bool {
    let (a, b) = (a as usize, b as usize);
    let bits3 = |v: &[[f32; 3]], i: usize| v.get(i).map(|x| x.map(f32::to_bits));
    influences.is_none_or(|v| match (v.get(a), v.get(b)) {
        (Some(x), Some(y)) => {
            x.joints == y.joints && x.weights.map(f32::to_bits) == y.weights.map(f32::to_bits)
        }
        _ => false,
    }) && morph.is_none_or(|m| {
        m.targets.iter().all(|t| {
            bits3(&t.positions, a).is_some()
                && bits3(&t.positions, a) == bits3(&t.positions, b)
                && t.normals
                    .as_deref()
                    .is_none_or(|n| bits3(n, a) == bits3(n, b))
        })
    })
}

fn gather_optional<T: Copy>(
    values: &Option<Vec<T>>,
    rank: &[u32],
    kept: usize,
    cancel: &Cancellation,
) -> AssetResult<Option<Vec<T>>> {
    values
        .as_deref()
        .map(|v| gather(v, rank, kept, cancel))
        .transpose()
}

impl AssetDocument {
    /// Map from current vertices of a primitive to its original source
    /// vertices; `None` is the identity (ADR-0033).
    pub fn source_vertices(&self, mesh: MeshId) -> Option<&[u32]> {
        self.vertex_maps.get(mesh.0)?.as_deref()
    }
    /// Lower bound for a history reservation of a whole-primitive command:
    /// its streams and map and (ADR-0070 3b) its deformation data.
    pub fn primitive_capacity_bytes(&self, mesh: MeshId) -> AssetResult<usize> {
        let primitive = self.parts.meshes.get(mesh.0).ok_or_else(invalid)?;
        let view = self.view();
        // The same measure as `Deform::bytes`.
        let influences = view.influences(mesh).map_or(0, |v| v.len() * 24);
        let morph = view.morph(mesh).map_or(0, |m| {
            m.targets
                .iter()
                .map(|t| t.positions.len() * 12 + t.normals.as_ref().map_or(0, |n| n.len() * 12))
                .sum()
        });
        Ok(
            primitive_bytes(primitive, self.vertex_maps[mesh.0].as_ref())?
                + influences
                + morph
                + view.merged(mesh).len() * 8,
        )
    }
    /// Prepares removal of the listed vertices (sorted current ordinals, each
    /// unused by this primitive's indices). Never mutates the document; an
    /// empty list is a verified no-op. Application history must admit before
    /// committing.
    pub fn prepare_vertex_removal(
        &self,
        expected: DocumentTag,
        mesh: MeshId,
        removed: &[u32],
        limits: ImportLimits,
        cancel: &Cancellation,
    ) -> AssetResult<PreparedRemoval> {
        self.prepare_vertex_remap(expected, mesh, removed, None, limits, cancel)
    }
    /// ADR-0034: merges each `[removed, kept]` pair (sorted by removed vertex)
    /// by pointing every index of the removed vertex at its earlier, kept twin,
    /// then compacting. Refused unless the twin is earlier, itself kept and
    /// bitwise equal on every decoded stream. Never mutates the document.
    pub fn prepare_vertex_merge(
        &self,
        expected: DocumentTag,
        mesh: MeshId,
        pairs: &[[u32; 2]],
        limits: ImportLimits,
        cancel: &Cancellation,
    ) -> AssetResult<PreparedRemoval> {
        let mut removed = Vec::new();
        let mut targets = Vec::new();
        removed
            .try_reserve_exact(pairs.len())
            .and_then(|_| targets.try_reserve_exact(pairs.len()))
            .map_err(|_| budget())?;
        for pair in pairs {
            removed.push(pair[0]);
            targets.push(pair[1]);
        }
        self.prepare_vertex_remap(expected, mesh, &removed, Some(&targets), limits, cancel)
    }
    fn prepare_vertex_remap(
        &self,
        expected: DocumentTag,
        mesh: MeshId,
        removed: &[u32],
        targets: Option<&[u32]>,
        limits: ImportLimits,
        cancel: &Cancellation,
    ) -> AssetResult<PreparedRemoval> {
        // ADR-0070 3b: models with a skin, clips or morph targets allow it
        // too — the influences and every target delta move with the vertices.
        self.verify_tag(expected, cancel)?;
        let current = self.parts.meshes.get(mesh.0).ok_or_else(invalid)?;
        let view = self.view();
        let influences = view.influences(mesh);
        let morph = view.morph(mesh);
        // Inventory: a stream this step cannot move refuses the primitive.
        if morph.is_some_and(|m| m.targets.iter().any(|t| t.tangents)) {
            return Err(AssetError::new(
                crate::ErrorCode::Unsupported,
                "Правка вершин отклонена: у морф-цели есть дельты касательных (TANGENT), их программа пока не читает",
            ));
        }
        let count = current.positions.len();
        let triangles = current.indices.len() / 3;
        let mut previous = None;
        for (i, &v) in removed.iter().enumerate() {
            if i % 4096 == 0 {
                cancel.check()?;
            }
            if v as usize >= count || previous.is_some_and(|p| p >= v) {
                return Err(invalid());
            }
            previous = Some(v);
        }
        if let Some(targets) = targets {
            for (i, (&r, &t)) in removed.iter().zip(targets).enumerate() {
                if i % 4096 == 0 {
                    cancel.check()?;
                }
                if t >= r
                    || removed.binary_search(&t).is_ok()
                    || !same_streams(current, t, r)
                    || !same_deformation(influences, morph, t, r)
                {
                    return Err(invalid());
                }
            }
        }
        let preview = RemovalPreview {
            tag: expected,
            mesh,
            before_triangles: triangles,
            after_triangles: triangles,
            before_vertices: count,
            after_vertices: count - removed.len(),
        };
        if removed.is_empty() {
            cancel.check()?;
            return Ok(PreparedRemoval::new(preview, self.origin.clone(), None, 0));
        }
        let kept = count - removed.len();
        let mut rank = Vec::new();
        rank.try_reserve_exact(count).map_err(|_| budget())?;
        let mut next = removed.iter().peekable();
        let mut ordinal = 0u32;
        for v in 0..count {
            if v % 4096 == 0 {
                cancel.check()?;
            }
            if next.peek().is_some_and(|&&r| r as usize == v) {
                next.next();
                rank.push(u32::MAX);
            } else {
                rank.push(ordinal);
                ordinal += 1;
            }
        }
        let mut indices = Vec::new();
        indices
            .try_reserve_exact(current.indices.len())
            .map_err(|_| budget())?;
        for (i, &index) in current.indices.iter().enumerate() {
            if i % 4096 == 0 {
                cancel.check()?;
            }
            let r = match (rank[index as usize], targets) {
                (u32::MAX, Some(targets)) => removed
                    .binary_search(&index)
                    .map(|k| rank[targets[k] as usize])
                    .map_err(|_| invalid())?,
                (u32::MAX, None) => return Err(invalid()),
                (r, _) => r,
            };
            indices.push(r);
        }
        self.check_index_budget(
            mesh,
            (kept, current.uv_channels.len(), indices.len()),
            limits,
            cancel,
        )?;
        let mut uv_channels = Vec::new();
        uv_channels
            .try_reserve_exact(current.uv_channels.len())
            .map_err(|_| budget())?;
        for channel in &current.uv_channels {
            uv_channels.push(UvChannel {
                set: channel.set,
                values: gather(&channel.values, &rank, kept, cancel)?,
            });
        }
        let old_map = self.vertex_maps[mesh.0].as_deref();
        let mut map = Vec::new();
        map.try_reserve_exact(kept).map_err(|_| budget())?;
        for (v, &r) in rank.iter().enumerate() {
            if v % 4096 == 0 {
                cancel.check()?;
            }
            if r != u32::MAX {
                map.push(old_map.map_or(v as u32, |m| m[v]));
            }
        }
        let primitive = MeshPrimitive {
            uv_channels,
            uv_bindings: current.uv_bindings,
            positions: gather(&current.positions, &rank, kept, cancel)?,
            normals: gather_optional(&current.normals, &rank, kept, cancel)?,
            tangents: gather_optional(&current.tangents, &rank, kept, cancel)?,
            normal_texture: current.normal_texture.clone(),
            normal_scale: current.normal_scale,
            occlusion_texture: current.occlusion_texture.clone(),
            occlusion_strength: current.occlusion_strength,
            emissive_factor: current.emissive_factor,
            emissive_texture: current.emissive_texture.clone(),
            metallic_roughness: current.metallic_roughness,
            indices,
            base_color: current.base_color,
            colors: gather_optional(&current.colors, &rank, kept, cancel)?,
            color_texture: current.color_texture.clone(),
            metallic_roughness_texture: current.metallic_roughness_texture.clone(),
            alpha_cutoff: current.alpha_cutoff,
            blend: current.blend,
        };
        // ADR-0070 3b: influences and every target delta, gathered by the
        // same rank; merged source pairs accumulate (RIG-06 checks them).
        // ADR-0081 (А4): a merge on any primitive keeps its pairs too, so a
        // kept vertex can name every file vertex it stands for.
        let deform = if influences.is_some() || morph.is_some() || targets.is_some() {
            let influences = match influences {
                Some(values) => {
                    let mut out = Vec::new();
                    out.try_reserve_exact(kept).map_err(|_| budget())?;
                    for (v, &r) in rank.iter().enumerate() {
                        if v % 4096 == 0 {
                            cancel.check()?;
                        }
                        if r != u32::MAX {
                            out.push(values.get(v).ok_or_else(invalid)?.clone());
                        }
                    }
                    Some(Arc::from(out))
                }
                None => None,
            };
            let morph = match morph {
                Some(m) => {
                    let mut targets = Vec::new();
                    targets
                        .try_reserve_exact(m.targets.len())
                        .map_err(|_| budget())?;
                    for t in &m.targets {
                        targets.push(crate::MorphTarget {
                            positions: gather(&t.positions, &rank, kept, cancel)?,
                            normals: gather_optional(&t.normals, &rank, kept, cancel)?,
                            tangents: false,
                        });
                    }
                    Some(Arc::new(crate::MorphPrimitive {
                        targets,
                        weights: m.weights.clone(),
                        names: m.names.clone(),
                    }))
                }
                None => None,
            };
            let before = view.merged(mesh);
            let merged = match targets {
                Some(targets) => {
                    let source = |v: u32| old_map.map_or(v, |m| m[v as usize]);
                    let mut pairs = Vec::new();
                    pairs
                        .try_reserve_exact(before.len() + removed.len())
                        .map_err(|_| budget())?;
                    pairs.extend_from_slice(before);
                    pairs.extend(
                        removed
                            .iter()
                            .zip(targets)
                            .map(|(&r, &t)| [source(r), source(t)]),
                    );
                    Some(Arc::from(pairs))
                }
                None => self.merged[mesh.0].clone(),
            };
            Some(Box::new(crate::indices::Deform {
                influences,
                morph,
                merged,
            }))
        } else {
            None
        };
        let retained = (primitive_bytes(&primitive, Some(&map))?
            + deform.as_ref().map_or(0, |d| d.bytes()))
        .max(self.primitive_capacity_bytes(mesh)?);
        cancel.check()?;
        Ok(PreparedRemoval::new(
            preview,
            self.origin.clone(),
            Some(Alternate::Primitive(
                Box::new(primitive),
                Some(map),
                self.normals_changed[mesh.0],
                deform,
            )),
            retained,
        ))
    }
}

impl AssetDocument {
    /// True when the primitive's NORMAL values were rewritten (ADR-0036/0037).
    pub fn normals_changed(&self, mesh: MeshId) -> bool {
        self.normals_changed.get(mesh.0).copied().unwrap_or(false)
    }
    /// ADR-0037: replaces the NORMAL stream of one primitive. Accepted only
    /// without tangents, with one finite unit-length normal per vertex and, when
    /// `keep_authored`, every current non-zero normal unchanged bit for bit.
    /// Never mutates the document; identical normals are a verified no-op.
    pub fn prepare_normals(
        &self,
        expected: DocumentTag,
        mesh: MeshId,
        normals: Vec<[f32; 3]>,
        keep_authored: bool,
        limits: ImportLimits,
        cancel: &Cancellation,
    ) -> AssetResult<PreparedRemoval> {
        self.prepare_normals_with_targets(
            expected,
            mesh,
            normals,
            keep_authored,
            None,
            limits,
            cancel,
        )
    }
    /// ADR-0070 3c: the same, with the NORMAL deltas of every morph target
    /// of the primitive (one per vertex, per target) — required when it has
    /// targets, so the shapes' normals follow the new base. Authored normals
    /// (`keep_authored`, G005) keep their deltas bit for bit; G004 (no base
    /// NORMAL) is refused when a target already has NORMAL deltas.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_normals_with_targets(
        &self,
        expected: DocumentTag,
        mesh: MeshId,
        normals: Vec<[f32; 3]>,
        keep_authored: bool,
        target_normals: Option<Vec<Vec<[f32; 3]>>>,
        limits: ImportLimits,
        cancel: &Cancellation,
    ) -> AssetResult<PreparedRemoval> {
        // ADR-0070 3c: models with a skin, clips or morph targets allow it;
        // normals are rest-pose data, the influences stay as they are.
        self.verify_tag(expected, cancel)?;
        let current = self.parts.meshes.get(mesh.0).ok_or_else(invalid)?;
        let view = self.view();
        let morph = view.morph(mesh);
        let refused = |m: &str| AssetError::new(crate::ErrorCode::Unsupported, m);
        let new_targets = match (morph, target_normals) {
            (None, None) => None,
            (None, Some(_)) => return Err(invalid()),
            (Some(_), None) => {
                return Err(refused(
                    "Normals of a primitive with morph targets are recomputed with their deltas",
                ));
            }
            (Some(m), Some(t)) => {
                if m.targets.iter().any(|t| t.tangents) {
                    return Err(refused(
                        "Нормали не пересчитываются: у морф-цели есть дельты касательных (TANGENT)",
                    ));
                }
                if t.len() != m.targets.len() {
                    return Err(invalid());
                }
                for (old, new) in m.targets.iter().zip(&t) {
                    cancel.check()?;
                    if new.len() != current.positions.len()
                        || new.iter().flatten().any(|v| !v.is_finite())
                    {
                        return Err(invalid());
                    }
                    if !keep_authored && old.normals.is_some() {
                        return Err(refused(
                            "G004 отклонён: у морф-цели уже есть дельты нормалей, а у базы нормалей нет",
                        ));
                    }
                    // Authored normals keep their deltas (zero without any).
                    if keep_authored && let Some(base) = &current.normals {
                        for (v, n) in base.iter().enumerate() {
                            if *n == [0.; 3] {
                                continue;
                            }
                            let before = old.normals.as_ref().map_or([0.; 3], |d| d[v]);
                            if before.map(f32::to_bits) != new[v].map(f32::to_bits) {
                                return Err(invalid());
                            }
                        }
                    }
                }
                Some((m, t))
            }
        };
        if current.tangents.is_some() {
            return Err(AssetError::new(
                crate::ErrorCode::Unsupported,
                "Normals of a primitive with tangents are not recomputed: the tangent basis would become stale",
            ));
        }
        let bad = || {
            AssetError::new(
                crate::ErrorCode::InvalidGeometry,
                "Replacement normals must be finite unit vectors, one per vertex, keeping authored normals",
            )
        };
        if normals.len() != current.positions.len() {
            return Err(bad());
        }
        for (i, n) in normals.iter().enumerate() {
            if i % 4096 == 0 {
                cancel.check()?;
            }
            let length = n
                .iter()
                .map(|&v| f64::from(v) * f64::from(v))
                .sum::<f64>()
                .sqrt();
            let authored = current
                .normals
                .as_ref()
                .map(|v| v[i])
                .filter(|v| *v != [0.; 3]);
            if n.iter().any(|v| !v.is_finite())
                || (length - 1.).abs() > 1e-5
                || (keep_authored
                    && authored.is_some_and(|a| a.map(f32::to_bits) != n.map(f32::to_bits)))
            {
                return Err(bad());
            }
        }
        let triangles = current.indices.len() / 3;
        let preview = RemovalPreview {
            tag: expected,
            mesh,
            before_triangles: triangles,
            after_triangles: triangles,
            before_vertices: current.positions.len(),
            after_vertices: current.positions.len(),
        };
        let same = current.normals.as_ref().is_some_and(|c| {
            c.iter()
                .zip(&normals)
                .all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits))
        });
        if same {
            cancel.check()?;
            return Ok(PreparedRemoval::new(preview, self.origin.clone(), None, 0));
        }
        self.check_index_budget(
            mesh,
            (
                current.positions.len(),
                current.uv_channels.len(),
                current.indices.len(),
            ),
            limits,
            cancel,
        )?;
        let copy = |v: &[[f32; 2]]| -> AssetResult<Vec<[f32; 2]>> {
            let mut out = Vec::new();
            out.try_reserve_exact(v.len()).map_err(|_| budget())?;
            out.extend_from_slice(v);
            Ok(out)
        };
        let mut uv_channels = Vec::new();
        uv_channels
            .try_reserve_exact(current.uv_channels.len())
            .map_err(|_| budget())?;
        for channel in &current.uv_channels {
            uv_channels.push(UvChannel {
                set: channel.set,
                values: copy(&channel.values)?,
            });
        }
        let mut positions = Vec::new();
        positions
            .try_reserve_exact(current.positions.len())
            .map_err(|_| budget())?;
        positions.extend_from_slice(&current.positions);
        let mut indices = Vec::new();
        indices
            .try_reserve_exact(current.indices.len())
            .map_err(|_| budget())?;
        indices.extend_from_slice(&current.indices);
        let colors = match &current.colors {
            Some(c) => {
                let mut out = Vec::new();
                out.try_reserve_exact(c.len()).map_err(|_| budget())?;
                out.extend_from_slice(c);
                Some(out)
            }
            None => None,
        };
        let map = match self.vertex_maps[mesh.0].as_ref() {
            Some(m) => {
                let mut out = Vec::new();
                out.try_reserve_exact(m.len()).map_err(|_| budget())?;
                out.extend_from_slice(m);
                Some(out)
            }
            None => None,
        };
        let primitive = MeshPrimitive {
            uv_channels,
            uv_bindings: current.uv_bindings,
            positions,
            normals: Some(normals),
            tangents: None,
            normal_texture: current.normal_texture.clone(),
            normal_scale: current.normal_scale,
            occlusion_texture: current.occlusion_texture.clone(),
            occlusion_strength: current.occlusion_strength,
            emissive_factor: current.emissive_factor,
            emissive_texture: current.emissive_texture.clone(),
            metallic_roughness: current.metallic_roughness,
            indices,
            base_color: current.base_color,
            colors,
            color_texture: current.color_texture.clone(),
            metallic_roughness_texture: current.metallic_roughness_texture.clone(),
            alpha_cutoff: current.alpha_cutoff,
            blend: current.blend,
        };
        // ADR-0070 3c: the targets get their new NORMAL deltas; influences
        // and merged pairs stay as they are.
        let deform = match new_targets {
            None => None,
            Some((m, deltas)) => {
                let mut targets = Vec::new();
                targets
                    .try_reserve_exact(m.targets.len())
                    .map_err(|_| budget())?;
                for (old, normals) in m.targets.iter().zip(deltas) {
                    let mut positions = Vec::new();
                    positions
                        .try_reserve_exact(old.positions.len())
                        .map_err(|_| budget())?;
                    positions.extend_from_slice(&old.positions);
                    targets.push(crate::MorphTarget {
                        positions,
                        normals: Some(normals),
                        tangents: false,
                    });
                }
                Some(Box::new(crate::indices::Deform {
                    influences: view.influences(mesh).map(Arc::from),
                    morph: Some(Arc::new(crate::MorphPrimitive {
                        targets,
                        weights: m.weights.clone(),
                        names: m.names.clone(),
                    })),
                    merged: self.merged[mesh.0].clone(),
                }))
            }
        };
        let retained = (primitive_bytes(&primitive, map.as_ref())?
            + deform.as_ref().map_or(0, |d| d.bytes()))
        .max(self.primitive_capacity_bytes(mesh)?);
        cancel.check()?;
        Ok(PreparedRemoval::new(
            preview,
            self.origin.clone(),
            Some(Alternate::Primitive(Box::new(primitive), map, true, deform)),
            retained,
        ))
    }
}
