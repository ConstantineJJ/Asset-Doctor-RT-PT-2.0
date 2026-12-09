//! Rebuild verification data from source/candidate, not planner working records.
use super::{VerificationLimits, budget, mismatch, reserve};
use ad_document::{AssetResult, Influence, MaterialKey, MeshPrimitive, MorphPrimitive};

fn bits<const N: usize>(v: &[f32; N]) -> [u32; N] {
    v.map(f32::to_bits)
}
/// Everything except the vertex/index streams must be the source's own.
/// The material itself compares by the one definition, `MaterialKey` (R4).
fn same_material(a: &MeshPrimitive, b: &MeshPrimitive) -> bool {
    MaterialKey::of_primitive(a) == MaterialKey::of_primitive(b)
        && a.normals.is_some() == b.normals.is_some()
        && a.tangents.is_some() == b.tangents.is_some()
        && a.colors.is_some() == b.colors.is_some()
        && a.uv_channels.len() == b.uv_channels.len()
        && a.uv_channels
            .iter()
            .zip(&b.uv_channels)
            .all(|(a, b)| a.set == b.set)
}
/// Bitwise equality of every decoded stream at source vertex `v` and
/// candidate vertex `k`.
fn same_vertex(s: &MeshPrimitive, v: usize, c: &MeshPrimitive, k: usize) -> bool {
    fn at<const N: usize>(values: &Option<Vec<[f32; N]>>, i: usize) -> Option<[u32; N]> {
        values.as_ref().and_then(|v| v.get(i)).map(bits)
    }
    s.positions.get(v).map(bits) == c.positions.get(k).map(bits)
        && at(&s.normals, v) == at(&c.normals, k)
        && at(&s.tangents, v) == at(&c.tangents, k)
        && at(&s.colors, v) == at(&c.colors, k)
        && s.uv_channels.iter().zip(&c.uv_channels).all(|(a, b)| {
            a.values.get(v).map(bits).is_some()
                && a.values.get(v).map(bits) == b.values.get(k).map(bits)
        })
}

/// ADR-0033 postcheck. Streams the source once: removed vertices must be
/// exactly the vertices no source index uses; every other vertex equals the
/// next candidate vertex on all decoded streams and source-map entries; every
/// candidate index equals the rank of the source index; no candidate vertex
/// is unused. Material fields and texture identities are unchanged.
pub(crate) fn check_unused(
    source: &MeshPrimitive,
    source_map: Option<&[u32]>,
    removed: &[u32],
    candidate: &MeshPrimitive,
    candidate_map: Option<&[u32]>,
    limits: VerificationLimits,
    cancel: impl FnMut() -> AssetResult<()>,
) -> AssetResult<()> {
    check_remap(
        source,
        source_map,
        removed,
        None,
        candidate,
        candidate_map,
        limits,
        cancel,
    )
}
/// ADR-0034 postcheck for a merge: like [`check_unused`], but every removed
/// vertex must be bitwise equal to its earlier, kept `targets` twin and its
/// indices must point at that twin's rank. Unused vertices are not required
/// to disappear; G012 completeness comes from complete candidate analysis.
/// ADR-0037 postcheck: recomputes the area-weighted normals independently of
/// the plan and compares the candidate bit for bit; with `keep_authored`
/// every non-zero source normal must be unchanged.
pub(crate) fn check_normals(
    source: &MeshPrimitive,
    candidate: &[[f32; 3]],
    keep_authored: bool,
    mut cancel: impl FnMut() -> AssetResult<()>,
) -> AssetResult<()> {
    cancel()?;
    if candidate.len() != source.positions.len() {
        return Err(mismatch());
    }
    let sums =
        crate::normals::face_sums(&source.positions, &source.indices, usize::MAX, &mut cancel)?;
    for (v, (sum, got)) in sums.iter().zip(candidate).enumerate() {
        if v % 4096 == 0 {
            cancel()?;
        }
        let authored = source
            .normals
            .as_ref()
            .map(|n| n[v])
            .filter(|n| *n != [0.; 3] && keep_authored);
        let expected = match authored {
            Some(n) => n,
            None => crate::normals::unit(*sum).ok_or_else(mismatch)?,
        };
        if bits(&expected) != bits(got) {
            return Err(mismatch());
        }
    }
    cancel()
}
/// ADR-0070 3c postcheck: every target's NORMAL delta of the candidate is
/// the shape's normal (recomputed here from positions + deltas) minus the
/// candidate's base normal at the repaired vertices, and the source's own
/// delta (zero without any) everywhere else; positions and weights of the
/// targets are unchanged.
pub(crate) fn check_target_normals(
    source: &MeshPrimitive,
    before: Option<&MorphPrimitive>,
    base: &[[f32; 3]],
    after: Option<&MorphPrimitive>,
    keep_authored: bool,
    mut cancel: impl FnMut() -> AssetResult<()>,
) -> AssetResult<()> {
    let (before, after) = match (before, after) {
        (None, None) => return Ok(()),
        (Some(a), Some(b)) => (a, b),
        _ => return Err(mismatch()),
    };
    if before.targets.len() != after.targets.len() || before.weights != after.weights {
        return Err(mismatch());
    }
    for (old, new) in before.targets.iter().zip(&after.targets) {
        cancel()?;
        let deltas = new.normals.as_deref().ok_or_else(mismatch)?;
        if old.positions != new.positions || deltas.len() != base.len() {
            return Err(mismatch());
        }
        let shape: Vec<[f32; 3]> = source
            .positions
            .iter()
            .zip(&old.positions)
            .map(|(p, d)| [p[0] + d[0], p[1] + d[1], p[2] + d[2]])
            .collect();
        let sums = crate::normals::face_sums(&shape, &source.indices, usize::MAX, &mut cancel)?;
        for (v, (sum, got)) in sums.iter().zip(deltas).enumerate() {
            if v % 4096 == 0 {
                cancel()?;
            }
            let masked = !keep_authored || source.normals.as_ref().is_some_and(|n| n[v] == [0.; 3]);
            let expected = if masked {
                let n = crate::normals::unit(*sum).ok_or_else(mismatch)?;
                [n[0] - base[v][0], n[1] - base[v][1], n[2] - base[v][2]]
            } else {
                old.normals.as_ref().map_or([0.; 3], |d| d[v])
            };
            if bits(&expected) != bits(got) {
                return Err(mismatch());
            }
        }
    }
    cancel()
}
/// ADR-0070 3b postcheck, independent of the document's gather: every kept
/// source vertex carries its own influence and its own delta in every
/// target into its candidate rank, bit for bit; a merged vertex deformed
/// exactly like its twin. Presence of influences and of each target's
/// NORMAL deltas is unchanged.
pub(crate) fn check_deformation(
    source: (Option<&[Influence]>, Option<&MorphPrimitive>),
    (removed, targets): (&[u32], Option<&[u32]>),
    candidate: (Option<&[Influence]>, Option<&MorphPrimitive>),
    mut cancel: impl FnMut() -> AssetResult<()>,
) -> AssetResult<()> {
    let influence =
        |v: &[Influence], i: usize| v.get(i).map(|x| (x.joints, x.weights.map(f32::to_bits)));
    let delta = |v: &[[f32; 3]], i: usize| v.get(i).map(|x| x.map(f32::to_bits));
    let same_source = |a: usize, b: usize| {
        source
            .0
            .is_none_or(|v| influence(v, a).is_some() && influence(v, a) == influence(v, b))
            && source.1.is_none_or(|m| {
                m.targets.iter().all(|t| {
                    delta(&t.positions, a) == delta(&t.positions, b)
                        && t.normals
                            .as_deref()
                            .is_none_or(|n| delta(n, a) == delta(n, b))
                })
            })
    };
    match (source, candidate) {
        ((None, None), (None, None)) => return Ok(()),
        ((a, b), (c, d)) if a.is_some() != c.is_some() || b.is_some() != d.is_some() => {
            return Err(mismatch());
        }
        _ => {}
    }
    if let (Some(a), Some(b)) = (source.1, candidate.1)
        && (a.targets.len() != b.targets.len()
            || a.weights != b.weights
            || a.targets.iter().zip(&b.targets).any(|(x, y)| {
                x.normals.is_some() != y.normals.is_some() || x.tangents || y.tangents
            }))
    {
        return Err(mismatch());
    }
    if let Some(targets) = targets {
        for (i, (&r, &t)) in removed.iter().zip(targets).enumerate() {
            if i % 4096 == 0 {
                cancel()?;
            }
            if !same_source(r as usize, t as usize) {
                return Err(mismatch());
            }
        }
    }
    let n = source
        .0
        .map(<[Influence]>::len)
        .or_else(|| {
            source
                .1
                .and_then(|m| m.targets.first())
                .map(|t| t.positions.len())
        })
        .unwrap_or(0);
    let mut next = 0usize;
    let mut k = 0usize;
    for v in 0..n {
        if v % 4096 == 0 {
            cancel()?;
        }
        if removed.get(next) == Some(&(v as u32)) {
            next += 1;
            continue;
        }
        let ok = match (source.0, candidate.0) {
            (Some(a), Some(b)) => influence(a, v).is_some() && influence(a, v) == influence(b, k),
            _ => true,
        } && match (source.1, candidate.1) {
            (Some(a), Some(b)) => a.targets.iter().zip(&b.targets).all(|(x, y)| {
                delta(&x.positions, v).is_some()
                    && delta(&x.positions, v) == delta(&y.positions, k)
                    && match (&x.normals, &y.normals) {
                        (Some(p), Some(q)) => delta(p, v) == delta(q, k),
                        _ => true,
                    }
            }),
            _ => true,
        };
        if !ok {
            return Err(mismatch());
        }
        k += 1;
    }
    let len = |c: (Option<&[Influence]>, Option<&MorphPrimitive>)| {
        c.0.map(<[Influence]>::len).or_else(|| {
            c.1.and_then(|m| m.targets.first())
                .map(|t| t.positions.len())
        })
    };
    if len(candidate).is_some_and(|l| l != k) {
        return Err(mismatch());
    }
    cancel()
}
/// `merge` is (removed vertices, their earlier twins), index-aligned.
pub(crate) fn check_merge(
    source: &MeshPrimitive,
    source_map: Option<&[u32]>,
    (removed, targets): (&[u32], &[u32]),
    candidate: &MeshPrimitive,
    candidate_map: Option<&[u32]>,
    limits: VerificationLimits,
    cancel: impl FnMut() -> AssetResult<()>,
) -> AssetResult<()> {
    if targets.len() != removed.len() {
        return Err(mismatch());
    }
    check_remap(
        source,
        source_map,
        removed,
        Some(targets),
        candidate,
        candidate_map,
        limits,
        cancel,
    )
}
#[allow(clippy::too_many_arguments)]
fn check_remap(
    source: &MeshPrimitive,
    source_map: Option<&[u32]>,
    removed: &[u32],
    targets: Option<&[u32]>,
    candidate: &MeshPrimitive,
    candidate_map: Option<&[u32]>,
    limits: VerificationLimits,
    mut cancel: impl FnMut() -> AssetResult<()>,
) -> AssetResult<()> {
    cancel()?;
    let n = source.positions.len();
    let kept = n.checked_sub(removed.len()).ok_or_else(mismatch)?;
    if n > u32::MAX as usize {
        return Err(budget());
    }
    if candidate.positions.len() != kept
        || candidate.indices.len() != source.indices.len()
        || candidate_map.is_some_and(|m| m.len() != kept)
        || source_map.is_some_and(|m| m.len() != n)
        || !same_material(source, candidate)
    {
        return Err(mismatch());
    }
    for (i, &r) in removed.iter().enumerate() {
        if i % 4096 == 0 {
            cancel()?;
        }
        if r as usize >= n || i > 0 && removed[i - 1] >= r {
            return Err(mismatch());
        }
        // A merged vertex must equal an earlier vertex that survives.
        if let Some(t) = targets.map(|t| t[i])
            && (t >= r
                || removed.binary_search(&t).is_ok()
                || !same_vertex(source, t as usize, source, r as usize))
        {
            return Err(mismatch());
        }
    }
    let mut next_removed = 0usize;
    let mut k = 0usize;
    for v in 0..n {
        if v % 4096 == 0 {
            cancel()?;
        }
        if removed.get(next_removed) == Some(&(v as u32)) {
            next_removed += 1;
            continue;
        }
        let expected = source_map.map_or(v as u32, |m| m[v]);
        if !same_vertex(source, v, candidate, k)
            || candidate_map.map_or(k as u32, |m| m[k]) != expected
        {
            return Err(mismatch());
        }
        k += 1;
    }
    if k != kept || next_removed != removed.len() {
        return Err(mismatch());
    }
    // Every source index maps to the rank of its surviving (or twin) vertex.
    let mut used = reserve::<bool>(kept, limits.scratch_bytes)?;
    used.resize(kept, false);
    for (i, (&s, &c)) in source.indices.iter().zip(&candidate.indices).enumerate() {
        if i % 4096 == 0 {
            cancel()?;
        }
        let s = match (removed.binary_search(&s), targets) {
            (Ok(k), Some(targets)) => targets[k],
            (Ok(_), None) => return Err(mismatch()),
            (Err(_), _) => s,
        };
        let below = removed.partition_point(|&r| r < s);
        if c as usize != s as usize - below || c as usize >= kept {
            return Err(mismatch());
        }
        used[c as usize] = true;
    }
    cancel()?;
    // Completeness for G003: the removed set is the whole unused set.
    if targets.is_none() && used.iter().any(|u| !u) {
        return Err(mismatch());
    }
    Ok(())
}

fn key(face: &[u32; 3]) -> [u32; 3] {
    (0..3)
        .map(|start| std::array::from_fn(|i| face[(i + start) % 3]))
        .min()
        .expect("three rotations")
}
pub(crate) fn check(
    before: &[u32],
    removed: &[u32],
    after: &[u32],
    limits: VerificationLimits,
    mut cancel: impl FnMut() -> AssetResult<()>,
) -> AssetResult<()> {
    cancel()?;
    if removed.is_empty() && std::ptr::eq(before, after) {
        return Ok(());
    }
    if !before.len().is_multiple_of(3)
        || !after.len().is_multiple_of(3)
        || removed
            .len()
            .checked_mul(3)
            .and_then(|n| before.len().checked_sub(n))
            != Some(after.len())
    {
        return Err(mismatch());
    }
    let before_count = before.len() / 3;
    if before_count > u32::MAX as usize {
        return Err(budget());
    }
    for (i, &r) in removed.iter().enumerate() {
        if i % 1024 == 0 {
            cancel()?;
        }
        if r as usize >= before_count || i > 0 && removed[i - 1] >= r {
            return Err(mismatch());
        }
    }
    let mut next = 0;
    let mut read = 0;
    for (i, face) in before.as_chunks::<3>().0.iter().enumerate() {
        if i % 1024 == 0 {
            cancel()?;
        }
        if removed.get(next).is_some_and(|&r| r as usize == i) {
            next += 1;
        } else {
            if after.get(read..read + 3) != Some(face.as_slice()) {
                return Err(mismatch());
            }
            read += 3;
        }
    }
    if next != removed.len() || read != after.len() {
        return Err(mismatch());
    }
    // Both arrays are live together, with independent key reconstruction.
    let after_bytes = (after.len() / 3).checked_mul(12).ok_or_else(budget)?;
    let source_budget = limits
        .scratch_bytes
        .checked_sub(after_bytes)
        .ok_or_else(budget)?;
    let mut source = reserve::<([u32; 3], u32)>(before_count, source_budget)?;
    let source_bytes = source.capacity().checked_mul(16).ok_or_else(budget)?;
    let mut candidate = reserve::<[u32; 3]>(
        after.len() / 3,
        limits
            .scratch_bytes
            .checked_sub(source_bytes)
            .ok_or_else(budget)?,
    )?;
    for (i, face) in before.as_chunks::<3>().0.iter().enumerate() {
        if i % 1024 == 0 {
            cancel()?;
        }
        source.push((key(face), i as u32));
    }
    for (i, face) in after.as_chunks::<3>().0.iter().enumerate() {
        if i % 1024 == 0 {
            cancel()?;
        }
        candidate.push(key(face));
    }
    cancel()?;
    source.sort_unstable();
    cancel()?;
    candidate.sort_unstable();
    cancel()?;
    let mut groups = 0;
    let mut previous = None;
    for (i, &(k, ordinal)) in source.iter().enumerate() {
        if i % 1024 == 0 {
            cancel()?;
        }
        if previous == Some(k) {
            continue;
        }
        // Sorting by key then ordinal selects the earliest original survivor.
        if removed.binary_search(&ordinal).is_ok() || candidate.get(groups) != Some(&k) {
            return Err(mismatch());
        }
        groups += 1;
        previous = Some(k);
    }
    // Equality with source unique groups simultaneously proves coverage and
    // no extra duplicate candidate keys; a duplicate shifts the following key.
    if groups != candidate.len() || before_count - groups != removed.len() {
        return Err(mismatch());
    }
    cancel()?;
    Ok(())
}

/// ADR-0032 postcheck in one streaming pass without scratch memory: every
/// source face is either zero-area, listed in `removed` and absent from the
/// candidate, or non-zero and equal to the next candidate face (same order and
/// winding). The candidate must be fully consumed.
///
/// ADR-0071 (R6): with `repeated_only` (a deforming primitive) the removable
/// faces are exactly those that repeat an index; a zero-area face of three
/// distinct vertices must survive.
pub(crate) fn check_degenerate(
    positions: &[[f32; 3]],
    before: &[u32],
    removed: &[u32],
    after: &[u32],
    repeated_only: bool,
    mut cancel: impl FnMut() -> AssetResult<()>,
) -> AssetResult<()> {
    cancel()?;
    if !before.len().is_multiple_of(3) || !after.len().is_multiple_of(3) {
        return Err(mismatch());
    }
    let survivors = after.as_chunks::<3>().0;
    let mut next_survivor = 0usize;
    let mut next_removed = 0usize;
    for (ordinal, face) in before.as_chunks::<3>().0.iter().enumerate() {
        if ordinal % 1024 == 0 {
            cancel()?;
        }
        let point = |i: u32| positions.get(i as usize).copied().ok_or_else(mismatch);
        let area_zero = ad_analysis::zero_area(point(face[0])?, point(face[1])?, point(face[2])?);
        let zero = if repeated_only {
            crate::repeats_index(face)
        } else {
            area_zero
        };
        let listed = removed.get(next_removed) == Some(&(ordinal as u32));
        match (zero, listed) {
            (true, true) => next_removed += 1,
            (false, false) => {
                if survivors.get(next_survivor) != Some(face) {
                    return Err(mismatch());
                }
                next_survivor += 1;
            }
            _ => return Err(mismatch()),
        }
    }
    cancel()?;
    if next_removed != removed.len() || next_survivor != survivors.len() {
        return Err(mismatch());
    }
    Ok(())
}
