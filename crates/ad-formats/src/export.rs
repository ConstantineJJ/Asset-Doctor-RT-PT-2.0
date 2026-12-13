#[path = "rig_export.rs"]
mod rig_export;
pub(crate) use rig_export::compare as compare_rig_readback;
pub use rig_export::verify_animation_export;

use crate::{metadata, roundtrip, source};
use ad_document::{
    AssetDocument, AssetError, AssetResult, Cancellation, DocumentStamp, DocumentTag, DocumentView,
    ErrorCode, ImportLimits, MeshId,
};
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    sync::Arc,
};

#[derive(Clone, Copy)]
pub struct ExportLimits {
    pub output_bytes: usize,
    pub json_bytes: usize,
    pub metadata_values: usize,
    pub changed_primitives: usize,
}
impl Default for ExportLimits {
    fn default() -> Self {
        Self {
            output_bytes: 1 << 30,
            json_bytes: 64 << 20,
            metadata_values: 1_000_000,
            changed_primitives: 16_384,
        }
    }
}
/// Reimported and compared bytes, not a confirmed saved file.
pub struct VerifiedGlb {
    stamp: DocumentStamp,
    bytes: Arc<[u8]>,
}
impl VerifiedGlb {
    pub fn tag(&self) -> DocumentTag {
        self.stamp.tag()
    }
    pub fn bytes(&self) -> &Arc<[u8]> {
        &self.bytes
    }
    pub fn is_current(&self, doc: &AssetDocument) -> bool {
        self.stamp.is_current(doc)
    }
    pub fn verify_current(&self, doc: &AssetDocument, cancel: &Cancellation) -> AssetResult<()> {
        cancel.check()?;
        if !self.is_current(doc) {
            return Err(AssetError::new(
                ErrorCode::Conflict,
                "Verified export no longer belongs to the current document version",
            ));
        }
        Ok(())
    }
}
fn budget() -> AssetError {
    AssetError::new(
        ErrorCode::ResourceLimit,
        "Export exceeds encoded output or metadata limits",
    )
}
fn invalid() -> AssetError {
    AssetError::new(
        ErrorCode::InvalidFormat,
        "Cannot bind source GLB primitives for export",
    )
}
struct Binding {
    mesh: usize,
    primitive: usize,
    current: usize,
    /// ADR-0033: vertex streams were compacted; every attribute is gathered.
    vertices: bool,
    /// ADR-0036: NORMAL values were rewritten; written from the document.
    normals: bool,
    /// ADR-0073: the triangle list differs from the file's.
    indices_changed: bool,
}
/// One gathered vertex attribute of a compacted primitive (ADR-0033): the
/// source accessor's elements, tightly packed with a 4-byte element stride.
struct Gather {
    key: String,
    accessor: Value,
    /// ADR-0077: a sparse accessor's elements, densified (read from here
    /// instead of the BIN, at offset 0 and stride = element).
    dense: Option<std::sync::Arc<[u8]>>,
    source_offset: usize,
    source_stride: usize,
    element: usize,
    stride: usize,
}
fn padded(element: usize) -> usize {
    element.div_ceil(4) * 4
}
/// Gathers for every attribute of a compacted binding, in metadata key order.
fn gathers(
    parsed: &source::Parsed<'_>,
    meta: &Value,
    binding: &Binding,
) -> AssetResult<Vec<Gather>> {
    let attributes = meta
        .get("meshes")
        .and_then(|m| m.get(binding.mesh))
        .and_then(|m| m.get("primitives"))
        .and_then(|p| p.get(binding.primitive))
        .and_then(|p| p.get("attributes"))
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(attributes.len())
        .map_err(|_| budget())?;
    for (key, id) in attributes {
        let id = id.as_u64().ok_or_else(invalid)? as usize;
        let accessor = parsed.document.accessors().nth(id).ok_or_else(invalid)?;
        let bin = parsed.glb.bin.as_deref().ok_or_else(invalid)?;
        let dense = source::densified(&accessor, bin)?;
        let element = accessor.size();
        let (source_offset, source_stride) = match (&dense, accessor.view()) {
            (Some(_), _) => (0, element),
            (None, Some(view)) => (
                view.offset()
                    .checked_add(accessor.offset())
                    .ok_or_else(invalid)?,
                view.stride().unwrap_or(element),
            ),
            (None, None) => return Err(metadata::unsupported()),
        };
        let mut json = json!({
            "componentType": accessor.data_type().as_gl_enum(),
            "type": meta["accessors"][id]["type"].clone(),
        });
        if accessor.normalized() {
            json["normalized"] = json!(true);
        }
        result.push(Gather {
            key: key.clone(),
            accessor: json,
            dense,
            source_offset,
            source_stride,
            element,
            stride: padded(element),
        });
    }
    Ok(result)
}

fn bindings(
    parsed: &source::Parsed<'_>,
    view: &DocumentView<'_>,
    limits: ExportLimits,
    cancel: &Cancellation,
) -> AssetResult<Vec<Binding>> {
    let bin = parsed.glb.bin.as_deref().ok_or_else(invalid)?;
    let mut changed = Vec::new();
    let mut ordinal = 0;
    for mesh in parsed.document.meshes() {
        for primitive in mesh.primitives() {
            cancel.check()?;
            if primitive.mode() != gltf::mesh::Mode::Triangles
                || primitive.morph_targets().len() > 0
            {
                return Err(metadata::unsupported());
            }
            let current = view
                .primitives()
                .get(ordinal)
                .ok_or_else(roundtrip::mismatch)?;
            let current_indices = view.indices(MeshId(ordinal));
            let position = primitive
                .get(&gltf::Semantic::Positions)
                .ok_or_else(invalid)?;
            if position.count() > u32::MAX as usize {
                return Err(roundtrip::mismatch());
            }
            // ADR-0033: a compacted primitive maps its vertices to a strictly
            // increasing subsequence of the source vertices.
            let map = view.source_vertices(MeshId(ordinal));
            match map {
                None if position.count() != current.positions.len() => {
                    return Err(roundtrip::mismatch());
                }
                Some(m)
                    if m.len() != current.positions.len()
                        || m.windows(2).any(|w| w[0] >= w[1])
                        || m.last().is_some_and(|&v| v as usize >= position.count()) =>
                {
                    return Err(roundtrip::mismatch());
                }
                _ => {}
            }
            // ADR-0034: a merged vertex may stand for a source vertex only if
            // every source attribute element (decoded or not) is byte-identical.
            let mut elements = Vec::new();
            if map.is_some() {
                elements
                    .try_reserve_exact(primitive.attributes().len())
                    .map_err(|_| budget())?;
                for (_, accessor) in primitive.attributes() {
                    // ADR-0077: a sparse attribute compares its densified bytes.
                    let dense = source::densified(&accessor, bin)?;
                    let (start, stride) = match (&dense, accessor.view()) {
                        (Some(_), _) => (0, accessor.size()),
                        (None, Some(view)) => (
                            view.offset() + accessor.offset(),
                            view.stride().unwrap_or(accessor.size()),
                        ),
                        (None, None) => return Err(metadata::unsupported()),
                    };
                    elements.push((start, stride, accessor.size(), dense));
                }
            }
            let same_bytes = |a: u32, b: u32| {
                a == b
                    || elements.iter().all(|(start, stride, size, dense)| {
                        let (start, stride, size) = (*start, *stride, *size);
                        let from = dense.as_deref().unwrap_or(bin);
                        let at = |v: u32| {
                            let begin = start + v as usize * stride;
                            from.get(begin..begin + size)
                        };
                        at(a).is_some() && at(a) == at(b)
                    })
            };
            let equivalent = |current: [u32; 3], source: [u32; 3]| {
                (0..3).all(|i| same_bytes(current[i], source[i]))
            };
            let source_of = |face: &[u32; 3]| -> Option<[u32; 3]> {
                match map {
                    None => Some(*face),
                    Some(m) => Some([
                        *m.get(face[0] as usize)?,
                        *m.get(face[1] as usize)?,
                        *m.get(face[2] as usize)?,
                    ]),
                }
            };
            let count = primitive.indices().map_or(position.count(), |v| v.count());
            if !count.is_multiple_of(3) {
                return Err(invalid());
            }
            if let Some(i) = primitive.indices()
                && (i.dimensions() != gltf::accessor::Dimensions::Scalar
                    || i.normalized()
                    || !matches!(
                        i.data_type(),
                        gltf::accessor::DataType::U8
                            | gltf::accessor::DataType::U16
                            | gltf::accessor::DataType::U32
                    ))
            {
                return Err(invalid());
            }
            let reader = primitive.reader(|_| Some(bin));
            let mut read = reader.read_indices().map(|i| i.into_u32());
            if primitive.indices().is_some() && read.is_none() {
                return Err(invalid());
            }
            let mut implied = 0..position.count() as u32;
            let mut next = || match &mut read {
                Some(i) => i.next(),
                None => implied.next(),
            };
            let wanted = current_indices.as_chunks::<3>().0;
            let mut kept = 0;
            let normals = view.normals_changed(MeshId(ordinal));
            if normals && current.normals.is_none() {
                return Err(roundtrip::mismatch());
            }
            let mut same = count == current_indices.len() && map.is_none() && !normals;
            for face in 0..count / 3 {
                if face % 1024 == 0 {
                    cancel.check()?;
                }
                let triangle = [
                    next().ok_or_else(invalid)?,
                    next().ok_or_else(invalid)?,
                    next().ok_or_else(invalid)?,
                ];
                if triangle.iter().any(|&v| v as usize >= position.count()) {
                    return Err(invalid());
                }
                same &= wanted.get(face).and_then(source_of) == Some(triangle);
                if wanted
                    .get(kept)
                    .and_then(source_of)
                    .is_some_and(|w| equivalent(w, triangle))
                {
                    kept += 1;
                }
            }
            if kept != wanted.len() || wanted.is_empty() {
                return Err(AssetError::new(
                    ErrorCode::Unsupported,
                    "Export supports only nonempty order-preserving triangle removal",
                ));
            }
            if !same {
                if changed.len() >= limits.changed_primitives {
                    return Err(budget());
                }
                changed.try_reserve(1).map_err(|_| budget())?;
                changed.push(Binding {
                    mesh: mesh.index(),
                    primitive: primitive.index(),
                    current: ordinal,
                    vertices: map.is_some(),
                    normals,
                    indices_changed: count != current_indices.len() || map.is_some(),
                });
            }
            ordinal += 1;
        }
    }
    if ordinal != view.primitives().len() {
        return Err(roundtrip::mismatch());
    }
    Ok(changed)
}
struct Limited<'a> {
    bytes: Vec<u8>,
    max: usize,
    cancel: &'a Cancellation,
    failure: Option<ErrorCode>,
}
impl Write for Limited<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let failure = if self.cancel.check().is_err() {
            Some(ErrorCode::Cancelled)
        } else if self
            .bytes
            .len()
            .checked_add(data.len())
            .is_none_or(|n| n > self.max)
            || self.bytes.try_reserve(data.len()).is_err()
        {
            Some(ErrorCode::ResourceLimit)
        } else {
            None
        };
        if let Some(code) = failure {
            self.failure = Some(code);
            return Err(io::Error::other("bounded export serialization stopped"));
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn array<'a>(value: &'a mut Value, key: &str) -> AssetResult<&'a mut Vec<Value>> {
    value
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or_else(invalid)
}
fn strict_chunks(source: &[u8], json_len: usize, bin_len: usize) -> AssetResult<()> {
    let second = 20usize.checked_add(json_len).ok_or_else(budget)?;
    let end = second
        .checked_add(8)
        .and_then(|v| v.checked_add(bin_len))
        .ok_or_else(budget)?;
    if !json_len.is_multiple_of(4)
        || !bin_len.is_multiple_of(4)
        || end != source.len()
        || source.get(second + 4..second + 8) != Some(0x004e4942u32.to_le_bytes().as_slice())
    {
        return Err(metadata::unsupported());
    }
    Ok(())
}

/// Checks shared by changed-export preflight and real export: strict chunks,
/// bounded core-only metadata and the appended BIN size of every changed
/// primitive seen through `view`. Returns parsed metadata and the BIN length.
fn changed_admission(
    parsed: &source::Parsed<'_>,
    view: &DocumentView<'_>,
    changed: &[Binding],
    limits: ExportLimits,
    import: ImportLimits,
    cancel: &Cancellation,
) -> AssetResult<(Value, usize, usize)> {
    let document = view.document();
    let bin = parsed.glb.bin.as_deref().ok_or_else(invalid)?;
    strict_chunks(document.source(), parsed.glb.json.len(), bin.len())?;
    // ADR-0071 (R8) / ADR-0073: every number survives the rewrite.
    metadata::exact_numbers(&parsed.glb.json, cancel)?;
    let (meta, values) = metadata::parse(&parsed.glb.json, limits.metadata_values, cancel)?;
    if changed.is_empty() {
        // ADR-0041 amendment: only root transforms change; every other
        // member, including extras and extensions, is written back verbatim.
        metadata::placement_only(&meta, cancel)?;
    } else {
        // ADR-0073: extras, extensions and other members stay verbatim; a
        // primitive whose triangles change must not carry metadata that
        // could point at them.
        metadata::accessor_bounds(&meta, cancel)?;
        for binding in changed.iter().filter(|b| b.indices_changed) {
            metadata::changed_primitive(&meta, binding.mesh, binding.primitive)?;
        }
    }
    let mut items = values;
    let mut bin_len = bin.len();
    for binding in changed {
        cancel.check()?;
        items = items.checked_add(11).ok_or_else(budget)?;
        bin_len = bin_len
            .checked_add(
                view.indices(MeshId(binding.current))
                    .len()
                    .checked_mul(4)
                    .ok_or_else(budget)?,
            )
            .ok_or_else(budget)?;
        let count = view.primitive(MeshId(binding.current)).positions.len();
        if binding.normals {
            items = items.checked_add(24).ok_or_else(budget)?;
            bin_len = count
                .checked_mul(12)
                .and_then(|n| bin_len.checked_add(n))
                .ok_or_else(budget)?;
        }
        if binding.vertices {
            for gather in gathers(parsed, &meta, binding)? {
                if binding.normals && gather.key == "NORMAL" {
                    continue;
                }
                items = items.checked_add(24).ok_or_else(budget)?;
                bin_len = gather
                    .stride
                    .checked_mul(count)
                    .and_then(|n| bin_len.checked_add(n))
                    .ok_or_else(budget)?;
            }
        }
    }
    if items > limits.metadata_values {
        return Err(budget());
    }
    let max = limits
        .output_bytes
        .min(import.source_bytes)
        .min(u32::MAX as usize);
    if bin_len.checked_add(28).is_none_or(|n| n > max) {
        return Err(budget());
    }
    Ok((meta, bin_len, max))
}

/// Length of the BIN chunk of a GLB whose chunks were already checked (0 when
/// it has none).
fn glb_bin_len(glb: &[u8]) -> usize {
    let word = |at: usize| {
        glb.get(at..at + 4)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    word(20usize.saturating_add(word(12)))
}

/// G002-06 / ADR-0031: before a user Apply, check that saving the candidate
/// view would stay inside the accepted static export subset (ADR-0028):
/// stable source bindings, order-preserving removal only, strict chunks,
/// core-only metadata and output/metadata/changed-primitive budgets. The
/// candidate is not serialized or reimported here; Save Copy still performs
/// the full verified export. Never mutates the document. Returns the BIN
/// bytes the copy would append to the original (0 for an exact copy).
pub fn preflight_changed_export(
    view: &DocumentView<'_>,
    limits: ExportLimits,
    import: ImportLimits,
    cancel: &Cancellation,
) -> AssetResult<usize> {
    cancel.check()?;
    let document = view.document();
    // ADR-0070 §3a: a model with a skin, clips or morph targets is saved by
    // the rig export (removed triangles included), verified by reading the
    // copy back; the result is the BIN growth of that copy (ADR-0071: the
    // BIN chunk, not the whole file, as the contract says).
    if document.is_read_only() {
        let bytes = rig_export::verify(view, limits, import, cancel)?;
        return Ok(glb_bin_len(&bytes).saturating_sub(glb_bin_len(document.source())));
    }
    document.require_editable()?;
    let parsed = source::parse_for_export(document.source(), import, cancel)?;
    if parsed.glb.json.len() > limits.json_bytes {
        return Err(budget());
    }
    let changed = bindings(&parsed, view, limits, cancel)?;
    let edits = view.node_edits();
    let roots = placed_roots(&parsed, document, view.placement(), edits, cancel)?;
    let detached_scene = detach_scene(&parsed.document, &edits.detached, cancel)?;
    if changed.is_empty() && roots.is_empty() && detached_scene.is_none() {
        if document.source().len() > limits.output_bytes {
            return Err(budget());
        }
        return Ok(0);
    }
    let (_, bin_len, _) = changed_admission(&parsed, view, &changed, limits, import, cancel)?;
    let original = parsed.glb.bin.as_deref().map_or(0, <[u8]>::len);
    cancel.check()?;
    Ok(bin_len - original)
}

/// ADR-0041/0048: new local transforms to write: every scene root under a
/// non-identity placement (in the root's own form, or a matrix when the root
/// itself was edited) and every other edited node (a matrix), as f32 values
/// the importer reads back exactly.
fn placed_roots(
    parsed: &source::Parsed<'_>,
    document: &AssetDocument,
    placement: ad_document::Placement,
    edits: &ad_document::NodeEdits,
    cancel: &Cancellation,
) -> AssetResult<Vec<(usize, gltf::scene::Transform)>> {
    placed_roots_with(parsed, document, placement, edits, &|_| None, cancel)
}
/// `placed_roots` where `rest` may give a root's own transform instead of
/// the file's (ADR-0070 3d: a joint root whose rest pose was edited).
fn placed_roots_with(
    parsed: &source::Parsed<'_>,
    document: &AssetDocument,
    placement: ad_document::Placement,
    edits: &ad_document::NodeEdits,
    rest: &dyn Fn(usize) -> Option<gltf::scene::Transform>,
    cancel: &Cancellation,
) -> AssetResult<Vec<(usize, gltf::scene::Transform)>> {
    use gltf::scene::Transform;
    if !placement.valid() {
        return Err(invalid());
    }
    let mut roots = Vec::new();
    roots
        .try_reserve_exact(document.roots().len() + edits.locals.len())
        .map_err(|_| budget())?;
    let placed = !placement.is_identity();
    for root in document.roots() {
        cancel.check()?;
        // Detaching unlinks the root from the active scene. Its explicit
        // object edit still belongs to the node retained in the file.
        let place_root = placed && !edits.is_detached(*root);
        if !place_root && !edits.locals.contains_key(&root.0) {
            continue;
        }
        let node = parsed.document.nodes().nth(root.0).ok_or_else(invalid)?;
        let own = match edits.locals.get(&root.0) {
            Some(matrix) => Transform::Matrix { matrix: *matrix },
            None => rest(root.0).unwrap_or_else(|| node.transform()),
        };
        let transform = match own {
            Transform::Matrix { matrix } if place_root => Transform::Matrix {
                matrix: placement.apply_matrix(matrix),
            },
            Transform::Decomposed {
                translation,
                rotation,
                scale,
            } if place_root => Transform::Decomposed {
                translation: placement.apply(translation),
                rotation: placement.apply_rotation(rotation),
                scale: scale.map(|v| v * placement.scale),
            },
            other => other,
        };
        roots.push((root.0, transform));
    }
    for (&node, matrix) in &edits.locals {
        if !document.roots().iter().any(|r| r.0 == node) {
            roots.push((node, Transform::Matrix { matrix: *matrix }));
        }
    }
    for (_, transform) in &roots {
        let finite = match transform {
            Transform::Matrix { matrix } => matrix.iter().flatten().all(|v| v.is_finite()),
            Transform::Decomposed {
                translation,
                rotation,
                scale,
            } => translation
                .iter()
                .chain(scale)
                .chain(rotation)
                .all(|v| v.is_finite()),
        };
        if !finite {
            return Err(AssetError::new(
                ErrorCode::ResourceLimit,
                "Placed root transform overflows f32",
            ));
        }
    }
    Ok(roots)
}
/// The importer shows only this scene. A shared root can be unlinked from
/// that scene alone, but a child link is stored on its parent, globally.
fn detach_scene(
    document: &gltf::Document,
    detached: &std::collections::BTreeSet<usize>,
    cancel: &Cancellation,
) -> AssetResult<Option<usize>> {
    if detached.is_empty() {
        return Ok(None);
    }
    let active = document
        .default_scene()
        .or_else(|| document.scenes().next())
        .ok_or_else(invalid)?
        .index();
    let mut visited = vec![false; document.nodes().len()];
    let mut stack = Vec::new();
    for scene in document.scenes().filter(|scene| scene.index() != active) {
        for root in scene.nodes() {
            stack.push(root);
            while let Some(node) = stack.pop() {
                cancel.check()?;
                if std::mem::replace(&mut visited[node.index()], true) {
                    continue;
                }
                for child in node.children() {
                    if detached.contains(&child.index()) {
                        return Err(AssetError::new(
                            ErrorCode::Unsupported,
                            "Removing this child would change a scene that is not open",
                        ));
                    }
                    stack.push(child);
                }
            }
        }
    }
    Ok(Some(active))
}

/// Unlink active scene roots and remove child links that preflight has
/// established do not affect any other scene. Keep all node indices stable.
fn write_detached(
    meta: &mut Value,
    scene: usize,
    detached: &std::collections::BTreeSet<usize>,
    cancel: &Cancellation,
) -> AssetResult<()> {
    let keep = |list: &mut Vec<Value>| {
        list.retain(|v| v.as_u64().is_none_or(|n| !detached.contains(&(n as usize))));
    };
    for node in array(meta, "nodes")?.iter_mut() {
        cancel.check()?;
        let object = node.as_object_mut().ok_or_else(invalid)?;
        if let Some(children) = object.get_mut("children").and_then(Value::as_array_mut) {
            let had_children = !children.is_empty();
            keep(children);
            if had_children && children.is_empty() {
                object.remove("children");
            }
        }
    }
    let roots = array(meta, "scenes")?
        .get_mut(scene)
        .and_then(|scene| scene.get_mut("nodes"))
        .and_then(Value::as_array_mut)
        .ok_or_else(invalid)?;
    keep(roots);
    if roots.is_empty() {
        return Err(invalid());
    }
    Ok(())
}

/// Root locals a saved copy of `document` must read back with (ADR-0041).
pub(crate) fn expected_roots(
    document: &AssetDocument,
    import: ImportLimits,
    cancel: &Cancellation,
) -> AssetResult<Vec<(usize, [[f32; 4]; 4])>> {
    if document.placement().is_identity() && document.node_edits().locals.is_empty() {
        return Ok(Vec::new());
    }
    let parsed = source::parse_for_export(document.source(), import, cancel)?;
    Ok(placed_roots(
        &parsed,
        document,
        document.placement(),
        document.node_edits(),
        cancel,
    )?
    .into_iter()
    .map(|(i, t)| (i, t.matrix()))
    .collect())
}
/// Writes placed root transforms into node metadata (ADR-0041).
fn write_roots(meta: &mut Value, roots: &[(usize, gltf::scene::Transform)]) -> AssetResult<()> {
    use gltf::scene::Transform;
    let numbers = |values: &[f32]| json!(values.iter().map(|v| f64::from(*v)).collect::<Vec<_>>());
    for (index, transform) in roots {
        let node = array(meta, "nodes")?
            .get_mut(*index)
            .and_then(Value::as_object_mut)
            .ok_or_else(invalid)?;
        match transform {
            Transform::Matrix { matrix } => {
                // An edited TRS node is written as a matrix (ADR-0048).
                for key in ["translation", "rotation", "scale"] {
                    node.remove(key);
                }
                node.insert("matrix".into(), numbers(matrix.as_flattened()));
            }
            Transform::Decomposed {
                translation,
                rotation,
                scale,
            } => {
                node.insert("translation".into(), numbers(translation));
                // An unturned node keeps its own (possibly absent) rotation.
                if *rotation != [0., 0., 0., 1.] || node.contains_key("rotation") {
                    node.insert("rotation".into(), numbers(rotation));
                }
                node.insert("scale".into(), numbers(scale));
            }
        }
    }
    Ok(())
}

/// Bytes appended after the original BIN, in metadata order.
enum Append<'a> {
    Indices(&'a [u32]),
    Normals(&'a [[f32; 3]]),
    Gather(Gather, &'a [u32]),
}
fn primitive_json<'a>(
    meta: &'a mut Value,
    binding: &Binding,
) -> AssetResult<&'a mut serde_json::Map<String, Value>> {
    array(meta, "meshes")?
        .get_mut(binding.mesh)
        .and_then(|m| m.get_mut("primitives"))
        .and_then(Value::as_array_mut)
        .and_then(|p| p.get_mut(binding.primitive))
        .and_then(Value::as_object_mut)
        .ok_or_else(invalid)
}

pub fn prepare_glb(
    document: &AssetDocument,
    expected: DocumentTag,
    limits: ExportLimits,
    import: ImportLimits,
    cancel: &Cancellation,
) -> AssetResult<VerifiedGlb> {
    document.verify_tag(expected, cancel)?;
    let stamp = document.stamp();
    if document.is_read_only() {
        let bytes = rig_export::verify(&document.view(), limits, import, cancel)?;
        let verified = VerifiedGlb { stamp, bytes };
        verified.verify_current(document, cancel)?;
        return Ok(verified);
    }
    document.require_editable()?;
    let parsed = source::parse_for_export(document.source(), import, cancel)?;
    if parsed.glb.json.len() > limits.json_bytes {
        return Err(budget());
    }
    let view = document.view();
    let changed = bindings(&parsed, &view, limits, cancel)?;
    let edits = document.node_edits();
    let roots = placed_roots(&parsed, document, document.placement(), edits, cancel)?;
    let detached_scene = detach_scene(&parsed.document, &edits.detached, cancel)?;
    let bytes = if changed.is_empty() && roots.is_empty() && detached_scene.is_none() {
        if document.source().len() > limits.output_bytes {
            return Err(budget());
        }
        document.source().clone()
    } else {
        let bin = parsed.glb.bin.as_deref().ok_or_else(invalid)?;
        let (mut meta, bin_len, max) =
            changed_admission(&parsed, &view, &changed, limits, import, cancel)?;
        let mut offset = bin.len();
        let mut appends = Vec::new();
        appends.try_reserve(changed.len()).map_err(|_| budget())?;
        for binding in &changed {
            cancel.check()?;
            let current = MeshId(binding.current);
            if binding.vertices {
                let map = view.source_vertices(current).ok_or_else(invalid)?;
                let positions = &view.primitive(current).positions;
                for gather in gathers(&parsed, &meta, binding)? {
                    cancel.check()?;
                    if binding.normals && gather.key == "NORMAL" {
                        continue;
                    }
                    let size = gather.stride.checked_mul(map.len()).ok_or_else(budget)?;
                    let views = array(&mut meta, "bufferViews")?;
                    let id = views.len();
                    let mut buffer_view =
                        json!({"buffer":0,"byteOffset":offset,"byteLength":size,"target":34962});
                    if gather.stride != gather.element {
                        buffer_view["byteStride"] = json!(gather.stride);
                    }
                    views.push(buffer_view);
                    let mut accessor = gather.accessor.clone();
                    accessor["bufferView"] = json!(id);
                    accessor["count"] = json!(map.len());
                    if gather.key == "POSITION" {
                        let mut min = [f32::INFINITY; 3];
                        let mut max = [f32::NEG_INFINITY; 3];
                        for (i, p) in positions.iter().enumerate() {
                            if i % 4096 == 0 {
                                cancel.check()?;
                            }
                            for axis in 0..3 {
                                min[axis] = min[axis].min(p[axis]);
                                max[axis] = max[axis].max(p[axis]);
                            }
                        }
                        accessor["min"] = json!(min.map(f64::from));
                        accessor["max"] = json!(max.map(f64::from));
                    }
                    let accessors = array(&mut meta, "accessors")?;
                    let accessor_id = accessors.len();
                    accessors.push(accessor);
                    primitive_json(&mut meta, binding)?
                        .get_mut("attributes")
                        .and_then(Value::as_object_mut)
                        .ok_or_else(invalid)?
                        .insert(gather.key.clone(), json!(accessor_id));
                    appends.try_reserve(1).map_err(|_| budget())?;
                    appends.push(Append::Gather(gather, map));
                    offset += size;
                }
            }
            if binding.normals {
                let normals = view
                    .primitive(current)
                    .normals
                    .as_deref()
                    .ok_or_else(invalid)?;
                let size = normals.len().checked_mul(12).ok_or_else(budget)?;
                let views = array(&mut meta, "bufferViews")?;
                let id = views.len();
                views
                    .push(json!({"buffer":0,"byteOffset":offset,"byteLength":size,"target":34962}));
                let accessors = array(&mut meta, "accessors")?;
                let accessor = accessors.len();
                accessors.push(json!({"bufferView":id,"componentType":5126,"count":normals.len(),"type":"VEC3"}));
                primitive_json(&mut meta, binding)?
                    .entry("attributes")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .ok_or_else(invalid)?
                    .insert("NORMAL".into(), json!(accessor));
                appends.try_reserve(1).map_err(|_| budget())?;
                appends.push(Append::Normals(normals));
                offset += size;
            }
            let current_indices = view.indices(current);
            let count = current_indices.len();
            let size = count.checked_mul(4).ok_or_else(budget)?;
            let views = array(&mut meta, "bufferViews")?;
            let view = views.len();
            views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":size,"target":34963}));
            let accessors = array(&mut meta, "accessors")?;
            let accessor = accessors.len();
            accessors.push(
                json!({"bufferView":view,"componentType":5125,"count":count,"type":"SCALAR"}),
            );
            if binding.indices_changed {
                // ADR-0073: the index accessor keeps its label; the n-gon
                // hint leaves the changed primitive.
                if let Some(extras) =
                    metadata::changed_primitive(&meta, binding.mesh, binding.primitive)?
                {
                    array(&mut meta, "accessors")?[accessor]["extras"] = extras;
                }
                metadata::drop_ngon(&mut meta, binding.mesh, binding.primitive);
            }
            primitive_json(&mut meta, binding)?.insert("indices".into(), json!(accessor));
            appends.try_reserve(1).map_err(|_| budget())?;
            appends.push(Append::Indices(current_indices));
            offset += size;
        }
        write_roots(&mut meta, &roots)?;
        if let Some(scene) = detached_scene {
            write_detached(&mut meta, scene, &edits.detached, cancel)?;
        }
        let buffer = array(&mut meta, "buffers")?
            .first_mut()
            .and_then(Value::as_object_mut)
            .ok_or_else(invalid)?;
        buffer.insert("byteLength".into(), json!(bin_len));
        let mut output = Limited {
            bytes: Vec::new(),
            max: limits.json_bytes.min(import.json_bytes),
            cancel,
            failure: None,
        };
        if let Err(error) = serde_json::to_writer(&mut output, &meta) {
            return Err(AssetError::new(
                output.failure.unwrap_or(ErrorCode::InvalidFormat),
                format!("Cannot encode GLB metadata: {error}"),
            ));
        }
        let (readback, _) = metadata::parse(&output.bytes, limits.metadata_values, cancel)?;
        if readback != meta {
            return Err(roundtrip::mismatch());
        }
        while !output.bytes.len().is_multiple_of(4) {
            output.write_all(b" ").map_err(|_| {
                AssetError::new(
                    output.failure.unwrap_or(ErrorCode::ResourceLimit),
                    "Cannot pad GLB metadata",
                )
            })?;
        }
        let total = 28usize
            .checked_add(output.bytes.len())
            .and_then(|n| n.checked_add(bin_len))
            .ok_or_else(budget)?;
        if total > max {
            return Err(budget());
        }
        let mut result = Vec::new();
        result.try_reserve_exact(total).map_err(|_| budget())?;
        for word in [
            0x46546c67u32,
            2,
            total as u32,
            output.bytes.len() as u32,
            0x4e4f534a,
        ] {
            result.extend(word.to_le_bytes());
        }
        result.extend_from_slice(&output.bytes);
        result.extend((bin_len as u32).to_le_bytes());
        result.extend(0x004e4942u32.to_le_bytes());
        for chunk in bin.chunks(65536) {
            cancel.check()?;
            result.extend_from_slice(chunk);
        }
        for append in &appends {
            match append {
                Append::Indices(indices) => {
                    for chunk in indices.chunks(4096) {
                        cancel.check()?;
                        for index in chunk {
                            result.extend(index.to_le_bytes());
                        }
                    }
                }
                Append::Normals(normals) => {
                    for chunk in normals.chunks(4096) {
                        cancel.check()?;
                        for normal in chunk {
                            for value in normal {
                                result.extend(value.to_le_bytes());
                            }
                        }
                    }
                }
                Append::Gather(gather, map) => {
                    let padding = gather.stride - gather.element;
                    for (i, &v) in map.iter().enumerate() {
                        if i % 4096 == 0 {
                            cancel.check()?;
                        }
                        let start = (v as usize)
                            .checked_mul(gather.source_stride)
                            .and_then(|n| n.checked_add(gather.source_offset))
                            .ok_or_else(invalid)?;
                        let from = gather.dense.as_deref().unwrap_or(bin);
                        let element = from
                            .get(start..start + gather.element)
                            .ok_or_else(invalid)?;
                        result.extend_from_slice(element);
                        result.extend(std::iter::repeat_n(0u8, padding));
                    }
                }
            }
        }
        if result.len() != total {
            return Err(roundtrip::mismatch());
        }
        Arc::from(result)
    };
    let decoded = crate::import_glb(
        bytes.clone(),
        document.name().into(),
        expected.document,
        import,
        cancel,
    )?;
    let expected: Vec<(usize, [[f32; 4]; 4])> = roots
        .iter()
        .map(|(i, t)| (*i, t.clone().matrix()))
        .collect();
    roundtrip::compare(document, &decoded, &expected, cancel)?;
    let verified = VerifiedGlb { stamp, bytes };
    verified.verify_current(document, cancel)?;
    Ok(verified)
}
