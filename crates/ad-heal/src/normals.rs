//! ADR-0037: area-weighted normals for G004/G005 (REPAIR-03).
use super::{
    DuplicatePlan, DuplicatePreview, PlanLimits, RepairKind, budget, reserve, source_references,
};
use ad_document::{
    AssetDocument, AssetError, AssetResult, Cancellation, DocumentTag, ErrorCode, MeshId,
};

/// Per-vertex sums of face cross products (area weighted), by vertex index.
pub(crate) fn face_sums(
    positions: &[[f32; 3]],
    indices: &[u32],
    scratch_bytes: usize,
    mut cancel: impl FnMut() -> AssetResult<()>,
) -> AssetResult<Vec<[f64; 3]>> {
    let mut sums = reserve::<[f64; 3]>(positions.len(), scratch_bytes)?;
    sums.resize(positions.len(), [0.; 3]);
    for (i, face) in indices.as_chunks::<3>().0.iter().enumerate() {
        if i % 4096 == 0 {
            cancel()?;
        }
        let p = |k: usize| positions[face[k] as usize].map(f64::from);
        let (a, b, c) = (p(0), p(1), p(2));
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        for &vertex in face {
            let s = &mut sums[vertex as usize];
            for axis in 0..3 {
                s[axis] += n[axis];
            }
        }
    }
    cancel()?;
    Ok(sums)
}
/// Unit f32 normal of a sum, or None when the sum is zero.
pub(crate) fn unit(sum: [f64; 3]) -> Option<[f32; 3]> {
    let length = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
    (length > 0. && length.is_finite()).then(|| sum.map(|v| (v / length) as f32))
}

/// Complete read-only G004/G005 plan for one source primitive (ADR-0037).
/// G004 creates every normal; G005 replaces only zero normals. Refused when
/// the primitive has tangents or a target vertex has no non-degenerate face.
/// ADR-0070 §5.3: on the unchanged topology, the normal of each target's
/// shape (positions + deltas) by the same area-weighted rule; the delta is
/// that normal minus the new base normal, so base + delta is the shape's
/// normal at weight 1 (glTF blends targets linearly: at mixed weights the
/// normal is the blend). Masked vertices only — every vertex for G004, the
/// zero ones for G005; the others keep their authored delta (zero without
/// any). Refused with the reason: a target with TANGENT (R9); G004 when a
/// target already has NORMAL deltas; G005 when a masked vertex has an
/// authored non-zero delta (a NORMAL-only / shading target — a zero
/// position delta does not prove a zero normal delta); a masked vertex with
/// no face of non-zero area in a target's shape.
pub(crate) fn target_deltas(
    primitive: &ad_document::MeshPrimitive,
    morph: &ad_document::MorphPrimitive,
    base: &[[f32; 3]],
    kind: RepairKind,
    limits: PlanLimits,
    cancel: &Cancellation,
) -> AssetResult<Vec<Vec<[f32; 3]>>> {
    let unsupported = |m: String| AssetError::new(ErrorCode::Unsupported, m);
    let keep = kind == RepairKind::ZeroNormals;
    let masked = |v: usize| !keep || primitive.normals.as_ref().is_some_and(|n| n[v] == [0.; 3]);
    let name = |t: usize| {
        morph
            .names
            .get(t)
            .filter(|n| !n.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("Цель {}", t + 1))
    };
    let mut out = Vec::new();
    out.try_reserve_exact(morph.targets.len())
        .map_err(|_| budget())?;
    for (t, target) in morph.targets.iter().enumerate() {
        cancel.check()?;
        if target.tangents {
            return Err(unsupported(format!(
                "Нормали не пересчитываются: у цели «{}» есть дельты касательных (TANGENT)",
                name(t)
            )));
        }
        if !keep && target.normals.is_some() {
            return Err(unsupported(format!(
                "G004 отклонён: у цели «{}» уже есть дельты нормалей, а у базы нормалей нет — какую нормаль формы они задают, неизвестно",
                name(t)
            )));
        }
        let mut shape = reserve::<[f32; 3]>(primitive.positions.len(), limits.scratch_bytes)?;
        shape.extend(
            primitive
                .positions
                .iter()
                .zip(&target.positions)
                .map(|(p, d)| [p[0] + d[0], p[1] + d[1], p[2] + d[2]]),
        );
        let sums = face_sums(&shape, &primitive.indices, limits.scratch_bytes, || {
            cancel.check()
        })?;
        let mut deltas = reserve::<[f32; 3]>(primitive.positions.len(), limits.result_bytes)?;
        for (v, sum) in sums.iter().enumerate() {
            if v % 4096 == 0 {
                cancel.check()?;
            }
            let authored = target.normals.as_ref().map_or([0.; 3], |d| d[v]);
            if !masked(v) {
                deltas.push(authored);
                continue;
            }
            if authored != [0.; 3] {
                return Err(unsupported(format!(
                    "G005 отклонён: цель «{}» задаёт свою дельту нормали у вершины {v} с нулевой нормалью (цель только для освещения?) — пересчёт её бы стёр",
                    name(t)
                )));
            }
            let Some(n) = unit(*sum) else {
                return Err(unsupported(format!(
                    "Нормаль формы «{}» у вершины {v} не вычисляется: в этой форме у неё нет граней с ненулевой площадью",
                    name(t)
                )));
            };
            let b = base[v];
            deltas.push([n[0] - b[0], n[1] - b[1], n[2] - b[2]]);
        }
        out.push(deltas);
    }
    Ok(out)
}

pub fn plan_normals(
    document: &AssetDocument,
    expected: DocumentTag,
    mesh: MeshId,
    kind: RepairKind,
    limits: PlanLimits,
    cancel: &Cancellation,
) -> AssetResult<DuplicatePlan> {
    document.verify_tag(expected, cancel)?;
    let unsupported = |m: String| AssetError::new(ErrorCode::Unsupported, m);
    let primitive = document.primitives().get(mesh.0).ok_or_else(|| {
        AssetError::new(
            ErrorCode::InvalidGeometry,
            "Unknown normals source primitive",
        )
    })?;
    match (kind, &primitive.normals) {
        (RepairKind::MissingNormals, None) | (RepairKind::ZeroNormals, Some(_)) => {}
        (RepairKind::MissingNormals, Some(_)) => {
            return Err(unsupported(
                "The primitive already has normals (G004 does not apply)".into(),
            ));
        }
        (RepairKind::ZeroNormals, None) => {
            return Err(unsupported(
                "The primitive has no normals (use the G004 repair)".into(),
            ));
        }
        _ => return Err(unsupported("Not a normals repair".into())),
    }
    if primitive.tangents.is_some() {
        return Err(unsupported(
            "Normals are not recomputed for a primitive with tangents: the tangent basis would become stale".into(),
        ));
    }
    if primitive.indices.len() / 3 > limits.triangles {
        return Err(budget());
    }
    let sums = face_sums(
        &primitive.positions,
        &primitive.indices,
        limits.scratch_bytes,
        || cancel.check(),
    )?;
    let mut used = reserve::<bool>(primitive.positions.len(), limits.scratch_bytes)?;
    used.resize(primitive.positions.len(), false);
    for &i in &primitive.indices {
        used[i as usize] = true;
    }
    let mut normals = reserve::<[f32; 3]>(primitive.positions.len(), limits.result_bytes)?;
    let mut changed = 0usize;
    for (v, sum) in sums.iter().enumerate() {
        if v % 4096 == 0 {
            cancel.check()?;
        }
        let current = primitive.normals.as_ref().map(|n| n[v]);
        if current.is_some_and(|n| n != [0.; 3]) {
            normals.push(current.expect("checked"));
            continue;
        }
        let Some(normal) = unit(*sum) else {
            // Distinguish why the sum is zero: unused, only zero-area faces,
            // or opposite-facing triangles that cancel each other out.
            let faces_with_area = primitive.indices.as_chunks::<3>().0.iter().any(|f| {
                f.contains(&(v as u32))
                    && !ad_analysis::zero_area(
                        primitive.positions[f[0] as usize],
                        primitive.positions[f[1] as usize],
                        primitive.positions[f[2] as usize],
                    )
            });
            return Err(unsupported(format!(
                "The normal of vertex {v} cannot be computed: {}",
                if !used[v] {
                    "no triangle uses it; remove unused vertices (G003) first"
                } else if faces_with_area {
                    "its triangles face opposite directions and cancel out (e.g. a double-sided face); fix the geometry or keep authored normals"
                } else {
                    "it has only zero-area triangles; remove them (G001) first"
                }
            )));
        };
        normals.push(normal);
        changed += 1;
    }
    drop(sums);
    // ADR-0070 3c: the NORMAL deltas of every morph target.
    let target_normals = match document.view().morph(mesh) {
        None => None,
        Some(morph) => Some(target_deltas(
            primitive, morph, &normals, kind, limits, cancel,
        )?),
    };
    let references = source_references(document, mesh, limits.scratch_bytes, || cancel.check())?;
    cancel.check()?;
    let triangles = primitive.indices.len() / 3;
    let count = primitive.positions.len();
    Ok(DuplicatePlan {
        stamp: document.stamp(),
        preview: DuplicatePreview {
            tag: expected,
            mesh,
            before_triangles: triangles,
            after_triangles: triangles,
            before_vertices: count,
            after_vertices: count,
            changed_normals: changed,
            source_node_references: references,
        },
        removed: Vec::new(),
        targets: Vec::new(),
        normals,
        target_normals,
        kind,
    })
}
