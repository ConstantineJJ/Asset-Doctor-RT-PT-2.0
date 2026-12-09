use ad_document::{
    AssetDocument, AssetError, AssetResult, Cancellation, ErrorCode, Texture, TextureImage,
};
use std::sync::Arc;
pub(crate) fn mismatch() -> AssetError {
    AssetError::new(
        ErrorCode::VerificationFailed,
        "Export readback differs from the current document",
    )
}
pub(crate) fn equal<T: PartialEq>(a: &[T], b: &[T], c: &Cancellation) -> AssetResult<()> {
    if a.len() != b.len() {
        return Err(mismatch());
    }
    for (a, b) in a.chunks(4096).zip(b.chunks(4096)) {
        c.check()?;
        if a != b {
            return Err(mismatch());
        }
    }
    Ok(())
}
fn optional<T: PartialEq>(a: Option<&[T]>, b: Option<&[T]>, c: &Cancellation) -> AssetResult<()> {
    match (a, b) {
        (None, None) => Ok(()),
        (Some(a), Some(b)) => equal(a, b, c),
        _ => Err(mismatch()),
    }
}
struct Images {
    pairs: Vec<(usize, usize)>,
}
impl Images {
    fn texture(
        &mut self,
        a: Option<&Arc<Texture>>,
        b: Option<&Arc<Texture>>,
        c: &Cancellation,
    ) -> AssetResult<()> {
        let (a, b) = match (a, b) {
            (None, None) => return Ok(()),
            (Some(a), Some(b)) => (a, b),
            _ => return Err(mismatch()),
        };
        if a.sampler != b.sampler {
            return Err(mismatch());
        }
        self.image(&a.image, &b.image, c)
    }
    fn image(
        &mut self,
        a: &Arc<TextureImage>,
        b: &Arc<TextureImage>,
        c: &Cancellation,
    ) -> AssetResult<()> {
        let pair = (Arc::as_ptr(a) as usize, Arc::as_ptr(b) as usize);
        if self.pairs.contains(&pair) {
            return Ok(());
        }
        if a.width != b.width || a.height != b.height {
            return Err(mismatch());
        }
        equal(&a.rgba, &b.rgba, c)?;
        self.pairs.try_reserve(1).map_err(|_| {
            AssetError::new(
                ErrorCode::ResourceLimit,
                "Cannot retain export image checks",
            )
        })?;
        self.pairs.push(pair);
        Ok(())
    }
}
/// The document keeps only the displayed roots. Verify the unedited scene
/// entries independently against the original container, including extras.
fn check_scene_metadata(
    a: &AssetDocument,
    b: &AssetDocument,
    cancel: &Cancellation,
) -> AssetResult<()> {
    let parse = |bytes: &[u8]| {
        let glb = gltf::binary::Glb::from_slice(bytes).map_err(|_| mismatch())?;
        let (meta, _) = crate::metadata::parse(
            &glb.json,
            crate::ExportLimits::default().metadata_values,
            cancel,
        )?;
        Ok::<_, AssetError>(meta)
    };
    let mut before = parse(a.source())?;
    let mut after = parse(b.source())?;
    if before.get("scene") != after.get("scene") {
        return Err(mismatch());
    }
    let active = before
        .get("scene")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0) as usize;
    let scene_entries = |meta: &mut serde_json::Value| {
        let mut scenes = meta
            .get_mut("scenes")
            .and_then(serde_json::Value::as_array_mut)
            .map(std::mem::take)
            .ok_or_else(mismatch)?;
        scenes
            .get_mut(active)
            .and_then(serde_json::Value::as_object_mut)
            .ok_or_else(mismatch)?
            .remove("nodes");
        Ok::<_, AssetError>(scenes)
    };
    equal(
        &scene_entries(&mut before)?,
        &scene_entries(&mut after)?,
        cancel,
    )
}

/// `roots`: ADR-0041 placed root nodes and the local transform the export
/// wrote for them; every other node must be unchanged.
pub(crate) fn compare(
    a: &AssetDocument,
    b: &AssetDocument,
    roots: &[(usize, [[f32; 4]; 4])],
    c: &Cancellation,
) -> AssetResult<()> {
    compare_with_nodes(
        a,
        a.nodes(),
        &|mesh| (&a.primitives()[mesh], &a.primitives()[mesh].indices),
        (a.node_edits(), a.placement()),
        b,
        roots,
        c,
    )
}

/// `compare` against `nodes` (RIG-03: the skeleton the export wrote, which
/// may have more nodes and other names than `a` itself).
/// `primitive`: each primitive and its triangle list as expected in the
/// file (a candidate view's, ADR-0070 §3a/§3b). `edits`: the object edits
/// and placement as expected (a candidate view's, ADR-0070 §3d).
#[allow(clippy::type_complexity)]
pub(crate) fn compare_with_nodes<'a>(
    a: &'a AssetDocument,
    nodes: &[ad_document::Node],
    primitive: &dyn Fn(usize) -> (&'a ad_document::MeshPrimitive, &'a [u32]),
    (edits, placement): (&ad_document::NodeEdits, ad_document::Placement),
    b: &AssetDocument,
    roots: &[(usize, [[f32; 4]; 4])],
    c: &Cancellation,
) -> AssetResult<()> {
    c.check()?;
    if nodes.len() != b.nodes().len()
        || a.primitives().len() != b.primitives().len()
        || a.texture_stats() != b.texture_stats()
    {
        return Err(mismatch());
    }
    // ADR-0048: nodes taken out of the scene leave the lists, not the file.
    let shown = |list: &[ad_document::NodeId]| {
        list.iter()
            .copied()
            .filter(|n| !edits.is_detached(*n))
            .collect::<Vec<_>>()
    };
    equal(&shown(a.roots()), b.roots(), c)?;
    if !edits.detached.is_empty() {
        check_scene_metadata(a, b, c)?;
    }
    let expects = !placement.is_identity() || !edits.locals.is_empty();
    if b.placement() != ad_document::Placement::IDENTITY
        || !b.node_edits().is_empty()
        || roots.is_empty() == expects
    {
        return Err(mismatch());
    }
    let detached = !edits.detached.is_empty();
    for (index, (a, b)) in nodes.iter().zip(b.nodes()).enumerate() {
        c.check()?;
        let local = roots
            .iter()
            .find(|(i, _)| *i == index)
            .map_or(a.local, |(_, m)| *m);
        // A rest transform written as TRS is rebuilt by the import with its
        // own rounding: equal within 1e-6 of the matrix's size.
        let size = local.iter().flatten().fold(1f32, |m, v| m.max(v.abs()));
        let same = local
            .iter()
            .flatten()
            .zip(b.local.iter().flatten())
            .all(|(x, y)| (x - y).abs() <= 1e-6 * size);
        if a.name != b.name || !same {
            return Err(mismatch());
        }
        if detached {
            equal(&shown(&a.children), &b.children, c)?;
        } else {
            equal(&a.children, &b.children, c)?;
        }
        equal(&a.meshes, &b.meshes, c)?;
    }
    let mut images = Images { pairs: Vec::new() };
    for (mesh, b) in b.primitives().iter().enumerate() {
        c.check()?;
        let (a, indices) = primitive(mesh);
        equal(indices, &b.indices, c)?;
        equal(&a.positions, &b.positions, c)?;
        optional(a.normals.as_deref(), b.normals.as_deref(), c)?;
        optional(a.tangents.as_deref(), b.tangents.as_deref(), c)?;
        optional(a.colors.as_deref(), b.colors.as_deref(), c)?;
        if a.uv_bindings != b.uv_bindings
            || a.uv_channels.len() != b.uv_channels.len()
            || a.base_color != b.base_color
            || a.metallic_roughness != b.metallic_roughness
            || a.normal_scale != b.normal_scale
            || a.occlusion_strength != b.occlusion_strength
            || a.emissive_factor != b.emissive_factor
            || a.alpha_cutoff != b.alpha_cutoff
            || a.blend != b.blend
        {
            return Err(mismatch());
        }
        for (a, b) in a.uv_channels.iter().zip(&b.uv_channels) {
            if a.set != b.set {
                return Err(mismatch());
            }
            equal(&a.values, &b.values, c)?;
        }
        for (a, b) in [
            (&a.color_texture, &b.color_texture),
            (&a.metallic_roughness_texture, &b.metallic_roughness_texture),
            (&a.normal_texture, &b.normal_texture),
            (&a.occlusion_texture, &b.occlusion_texture),
            (&a.emissive_texture, &b.emissive_texture),
        ] {
            images.texture(a.as_ref(), b.as_ref(), c)?;
        }
    }
    c.check()
}
