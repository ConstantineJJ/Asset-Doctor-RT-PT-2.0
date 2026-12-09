use super::{
    ExportLimits, Limited, array, budget, detach_scene, metadata, padded, placed_roots_with,
    roundtrip, source, strict_chunks, write_detached, write_roots,
};
use ad_document::{
    AssetDocument, AssetError, AssetResult, Cancellation, DocumentView, ErrorCode, ImportLimits,
    Influence, Interpolation, MeshId, Track, TrackKind,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn invalid() -> AssetError {
    AssetError::new(
        ErrorCode::InvalidFormat,
        "Cannot bind the edited animation to the source GLB",
    )
}

pub fn verify_animation_export(
    view: &DocumentView<'_>,
    limits: ExportLimits,
    import: ImportLimits,
    cancel: &Cancellation,
) -> AssetResult<()> {
    verify(view, limits, import, cancel).map(|_| ())
}

pub(super) fn verify(
    view: &DocumentView<'_>,
    limits: ExportLimits,
    import: ImportLimits,
    cancel: &Cancellation,
) -> AssetResult<Arc<[u8]>> {
    let document = view.document();
    let max = limits
        .output_bytes
        .min(import.source_bytes)
        .min(u32::MAX as usize);
    let source_bytes = document.source();
    if source_bytes.len() > max {
        return Err(budget());
    }
    let parsed = source::parse(source_bytes, import, cancel)?;
    let indices = changed_indices(&parsed, view, limits, cancel)?;
    // ADR-0070 3d: placement and object edits, as the static export writes
    // them; a joint root keeps its edited rest pose under the placement.
    let objects = Objects {
        roots: object_roots(view, &parsed, cancel)?,
        detached: detach_scene(&parsed.document, &view.node_edits().detached, cancel)?,
    };
    let bytes = if view.animations_changed()
        || view.skeleton_changed()
        || !indices.is_empty()
        || !objects.roots.is_empty()
        || objects.detached.is_some()
    {
        encode(
            view,
            &parsed,
            source_bytes,
            &indices,
            &objects,
            max,
            limits,
            import,
            cancel,
        )?
    } else {
        source_bytes.clone()
    };
    let decoded = crate::import_glb(
        bytes.clone(),
        document.name().into(),
        document.id(),
        import,
        cancel,
    )?;
    let roots: Vec<_> = objects
        .roots
        .iter()
        .map(|(i, t)| (*i, t.clone().matrix()))
        .collect();
    compare_with_roots(view, &decoded, &roots, cancel)?;
    Ok(bytes)
}

/// ADR-0070 3d: what the export writes for placement and object edits.
struct Objects {
    roots: Vec<(usize, gltf::scene::Transform)>,
    detached: Option<usize>,
}

fn object_roots(
    view: &DocumentView<'_>,
    parsed: &source::Parsed<'_>,
    cancel: &Cancellation,
) -> AssetResult<Vec<(usize, gltf::scene::Transform)>> {
    let edits = view.node_edits();
    if view.placement().is_identity() && edits.locals.is_empty() {
        return Ok(Vec::new());
    }
    let rest = |index: usize| {
        if !view.rested().contains(&index) {
            return None;
        }
        let rest = view.rest_transform(ad_document::NodeId(index))?;
        Some(gltf::scene::Transform::Decomposed {
            translation: rest.translation,
            rotation: rest.rotation,
            scale: rest.scale,
        })
    };
    placed_roots_with(
        parsed,
        view.document(),
        view.placement(),
        edits,
        &rest,
        cancel,
    )
}

/// ADR-0070 §3a/§3b: a primitive whose triangles were removed or whose
/// vertices were compacted / merged — its place in the file (mesh,
/// primitive), the triangle list to write and, for a vertex change, the
/// current → source map and the accessors gathered through it.
struct ChangedIndices<'a> {
    mesh: usize,
    primitive: usize,
    ordinal: usize,
    indices: &'a [u32],
    map: Option<&'a [u32]>,
    gathers: Vec<Gather>,
    /// The triangle list changed (removed triangles or a vertex map).
    indices_changed: bool,
    /// ADR-0070 3c: NORMAL and the targets' NORMAL deltas are written from
    /// the values.
    normals: bool,
}

/// ADR-0070 3b: one source accessor gathered element by element through the
/// vertex map, keeping its component type and `normalized` flag: a vertex
/// attribute (`target` None) or a morph target's POSITION / NORMAL.
struct Gather {
    key: String,
    target: Option<usize>,
    accessor: Value,
    source_offset: usize,
    source_stride: usize,
    element: usize,
}

fn unsupported_indices() -> AssetError {
    AssetError::new(
        ErrorCode::Unsupported,
        "Export of a model with a skin, clips or morph targets supports only nonempty order-preserving triangle removal",
    )
}

fn unsupported_weld() -> AssetError {
    AssetError::new(
        ErrorCode::Unsupported,
        "Слияние вершин не сохраняется: у слитых вершин в файле разные байты атрибутов, весов костей или дельт морф-целей (одинаковые числа могут быть записаны по-разному). Отмените слияние.",
    )
}

fn gather_of(
    key: &str,
    target: Option<usize>,
    accessor: &gltf::Accessor<'_>,
) -> AssetResult<Gather> {
    let view = accessor.view().ok_or_else(invalid)?;
    if accessor.sparse().is_some() {
        return Err(invalid());
    }
    let element = accessor.size();
    let mut json = json!({
        "componentType": accessor.data_type().as_gl_enum(),
        "type": match accessor.dimensions() {
            gltf::accessor::Dimensions::Scalar => "SCALAR",
            gltf::accessor::Dimensions::Vec2 => "VEC2",
            gltf::accessor::Dimensions::Vec3 => "VEC3",
            gltf::accessor::Dimensions::Vec4 => "VEC4",
            gltf::accessor::Dimensions::Mat2 => "MAT2",
            gltf::accessor::Dimensions::Mat3 => "MAT3",
            gltf::accessor::Dimensions::Mat4 => "MAT4",
        },
    });
    if accessor.normalized() {
        json["normalized"] = json!(true);
    }
    Ok(Gather {
        key: key.to_owned(),
        target,
        accessor: json,
        source_offset: view
            .offset()
            .checked_add(accessor.offset())
            .ok_or_else(invalid)?,
        source_stride: view.stride().unwrap_or(element),
        element,
    })
}

/// ADR-0070 §3a/§3b: the primitives whose triangle list or vertex set
/// differs from the file. A list as long as the file's over unchanged
/// vertices is the file's (the read-back proves it). Otherwise every current
/// triangle, mapped to source vertices, must stand for the file's triangles
/// in order, a merged vertex for a source vertex whose bytes are identical
/// in every gathered accessor (attributes, JOINTS/WEIGHTS not rewritten by
/// RIG-04, each target's POSITION / NORMAL).
fn changed_indices<'a>(
    parsed: &source::Parsed<'_>,
    view: &DocumentView<'a>,
    limits: ExportLimits,
    cancel: &Cancellation,
) -> AssetResult<Vec<ChangedIndices<'a>>> {
    let bin = parsed.glb.bin.as_deref();
    let bytes = bin.unwrap_or(&[]);
    let mut changed = Vec::new();
    let mut ordinal = 0;
    for mesh in parsed.document.meshes() {
        for primitive in mesh.primitives() {
            cancel.check()?;
            if ordinal >= view.primitives().len() {
                return Err(roundtrip::mismatch());
            }
            let id = MeshId(ordinal);
            ordinal += 1;
            let vertices = primitive
                .get(&gltf::Semantic::Positions)
                .map_or(0, |a| a.count());
            let count = primitive.indices().map_or(vertices, |a| a.count());
            let current = view.indices(id);
            let map = view.source_vertices(id);
            let normals = view.normals_changed(id);
            if current.len() == count && map.is_none() && !normals {
                continue;
            }
            if current.is_empty() || !current.len().is_multiple_of(3) || current.len() > count {
                return Err(unsupported_indices());
            }
            if let Some(m) = map
                && (m.len() != view.primitive(id).positions.len()
                    || m.windows(2).any(|w| w[0] >= w[1])
                    || m.last().is_some_and(|&v| v as usize >= vertices))
            {
                return Err(roundtrip::mismatch());
            }
            // ADR-0070 3b: what is gathered, and whose bytes a merge compares.
            let mut gathers = Vec::new();
            if map.is_some() {
                let rewritten = view
                    .rig()
                    .is_some_and(|rig| rig.edited_influences().contains(&id.0));
                for (semantic, accessor) in primitive.attributes() {
                    let key = semantic.to_string();
                    if rewritten && matches!(key.as_str(), "JOINTS_0" | "WEIGHTS_0") {
                        continue; // written from the values (RIG-04)
                    }
                    if normals && key == "NORMAL" {
                        continue; // written from the values (3c)
                    }
                    gathers.push(gather_of(&key, None, &accessor)?);
                }
                for (t, target) in primitive.morph_targets().enumerate() {
                    if target.tangents().is_some() {
                        return Err(AssetError::new(
                            ErrorCode::Unsupported,
                            "Правка вершин не сохраняется: у морф-цели есть дельты касательных (TANGENT)",
                        ));
                    }
                    if let Some(a) = target.positions() {
                        gathers.push(gather_of("POSITION", Some(t), &a)?);
                    }
                    if let Some(a) = target.normals()
                        && !normals
                    {
                        gathers.push(gather_of("NORMAL", Some(t), &a)?);
                    }
                }
            }
            let same_bytes = |a: u32, b: u32| {
                a == b
                    || gathers.iter().all(|g| {
                        let at = |v: u32| {
                            let begin = g.source_offset + v as usize * g.source_stride;
                            bytes.get(begin..begin + g.element)
                        };
                        at(a).is_some() && at(a) == at(b)
                    })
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
            let reader = primitive.reader(|_| bin);
            let mut read = reader.read_indices().map(|i| i.into_u32());
            if primitive.indices().is_some() && read.is_none() {
                return Err(invalid());
            }
            let mut implied = 0..vertices as u32;
            let mut next = || match &mut read {
                Some(i) => i.next(),
                None => implied.next(),
            };
            let wanted = current.as_chunks::<3>().0;
            let mut kept = 0;
            for face in 0..count / 3 {
                if face % 1024 == 0 {
                    cancel.check()?;
                }
                let triangle = [
                    next().ok_or_else(invalid)?,
                    next().ok_or_else(invalid)?,
                    next().ok_or_else(invalid)?,
                ];
                if wanted.get(kept).and_then(source_of).is_some_and(|w| {
                    w == triangle
                        || (map.is_some() && (0..3).all(|i| same_bytes(w[i], triangle[i])))
                }) {
                    kept += 1;
                }
            }
            if kept != wanted.len() {
                // A merged vertex whose file bytes differ from its twin's.
                return Err(if !view.merged(id).is_empty() {
                    unsupported_weld()
                } else {
                    unsupported_indices()
                });
            }
            if changed.len() >= limits.changed_primitives {
                return Err(budget());
            }
            changed.try_reserve(1).map_err(|_| budget())?;
            changed.push(ChangedIndices {
                mesh: mesh.index(),
                primitive: primitive.index(),
                ordinal: id.0,
                indices: current,
                map,
                gathers,
                indices_changed: current.len() != count || map.is_some(),
                normals,
            });
        }
    }
    if ordinal != view.primitives().len() {
        return Err(roundtrip::mismatch());
    }
    Ok(changed)
}

#[derive(Clone, Copy)]
enum TrackData<'a> {
    Times(&'a [f32]),
    Values(&'a [[f32; 4]], usize),
    /// RIG-03: a skin's inverse bind matrices (column-major).
    Matrices(&'a [[[f32; 4]; 4]]),
    /// RIG-04: JOINTS_0 (unsigned short) and WEIGHTS_0 (float) of a primitive.
    Joints(&'a [Influence]),
    Weights(&'a [Influence]),
    /// ADR-0065: morph weight keys (one float per target per key).
    Scalars(&'a [f32]),
    /// ADR-0070 §3a: a primitive's triangle list (unsigned int).
    Indices(&'a [u32]),
    /// ADR-0070 3b: source elements gathered through a vertex map, each
    /// padded to a 4-byte stride (offset, source stride, element size).
    Gather(&'a [u32], usize, usize, usize),
    /// ADR-0070 3c: NORMAL or a target's NORMAL deltas (float VEC3).
    Vectors(&'a [[f32; 3]]),
}
impl TrackData<'_> {
    /// (count, components, accessor type, component type, bytes per component)
    fn shape(&self) -> (usize, usize, &'static str, u32, usize) {
        match self {
            Self::Times(times) => (times.len(), 1, "SCALAR", 5126, 4),
            Self::Values(values, 4) => (values.len(), 4, "VEC4", 5126, 4),
            Self::Values(values, _) => (values.len(), 3, "VEC3", 5126, 4),
            Self::Matrices(matrices) => (matrices.len(), 16, "MAT4", 5126, 4),
            Self::Joints(influences) => (influences.len(), 4, "VEC4", 5123, 2),
            Self::Weights(influences) => (influences.len(), 4, "VEC4", 5126, 4),
            Self::Scalars(values) => (values.len(), 1, "SCALAR", 5126, 4),
            Self::Indices(values) => (values.len(), 1, "SCALAR", 5125, 4),
            // Written by `add_gather`, never through `add_accessor`.
            Self::Gather(map, _, _, element) => {
                (map.len(), 1, "SCALAR", 5121, element.div_ceil(4) * 4)
            }
            Self::Vectors(values) => (values.len(), 3, "VEC3", 5126, 4),
        }
    }
}
fn present(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Object(map)) => !map.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(_) => true,
    }
}
/// ADR-0071 (R7): before a primitive gets a new index accessor, metadata that
/// can depend on its triangle order is checked. The primitive's own extras or
/// extensions, or extensions of its old index accessor, can name triangles by
/// ordinal — the repair is refused with the reason before «Применить». The
/// old accessor's extras move to the new one (the label follows the active
/// accessor); the old accessor itself stays as the file had it.
fn index_metadata(meta: &Value, mesh: usize, primitive: usize) -> AssetResult<Option<Value>> {
    let refused = || {
        AssetError::new(
            ErrorCode::Unsupported,
            "У этой детали в файле есть свои метаданные (extras или extensions примитива либо расширения его индексов). Они могут ссылаться на треугольники по номеру, и удаление треугольников их испортит, поэтому ремонт треугольников здесь не выполняется.",
        )
    };
    let entry = meta
        .get("meshes")
        .and_then(|m| m.get(mesh))
        .and_then(|m| m.get("primitives"))
        .and_then(|p| p.get(primitive))
        .ok_or_else(invalid)?;
    if present(entry.get("extras")) || present(entry.get("extensions")) {
        return Err(refused());
    }
    let Some(old) = entry.get("indices") else {
        return Ok(None);
    };
    let accessor = old
        .as_u64()
        .and_then(|i| meta.get("accessors")?.get(usize::try_from(i).ok()?))
        .ok_or_else(invalid)?;
    if present(accessor.get("extensions")) {
        return Err(refused());
    }
    Ok(accessor.get("extras").filter(|v| !v.is_null()).cloned())
}
/// ADR-0070 3b: a gathered accessor — tight elements padded to 4 bytes
/// (`byteStride` when padded), the source's component type and flags, and
/// min / max for POSITION (required by glTF, also for targets).
fn add_gather<'a>(
    meta: &mut Value,
    suffix: &mut Vec<TrackData<'a>>,
    bin_len: &mut usize,
    max: usize,
    gather: &Gather,
    map: &'a [u32],
    positions: Option<&[[f32; 3]]>,
) -> AssetResult<usize> {
    let stride = gather.element.div_ceil(4) * 4;
    let len = map.len().checked_mul(stride).ok_or_else(budget)?;
    let offset = *bin_len;
    *bin_len = offset
        .checked_add(len)
        .filter(|n| *n <= max)
        .ok_or_else(budget)?;
    let views = array(meta, "bufferViews")?;
    let view_index = views.len();
    let mut buffer_view =
        json!({ "buffer": 0, "byteOffset": offset, "byteLength": len, "target": 34962 });
    if stride != gather.element {
        buffer_view["byteStride"] = json!(stride);
    }
    views.push(buffer_view);
    let mut accessor = gather.accessor.clone();
    accessor["bufferView"] = json!(view_index);
    accessor["count"] = json!(map.len());
    if let Some(positions) = positions {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for p in positions {
            for axis in 0..3 {
                lo[axis] = lo[axis].min(p[axis]);
                hi[axis] = hi[axis].max(p[axis]);
            }
        }
        if positions.is_empty() {
            return Err(invalid());
        }
        accessor["min"] = json!(lo.map(f64::from));
        accessor["max"] = json!(hi.map(f64::from));
    }
    let accessors = array(meta, "accessors")?;
    let index = accessors.len();
    accessors.push(accessor);
    suffix.try_reserve(1).map_err(|_| budget())?;
    suffix.push(TrackData::Gather(
        map,
        gather.source_offset,
        gather.source_stride,
        gather.element,
    ));
    Ok(index)
}

fn add_accessor<'a>(
    meta: &mut Value,
    suffix: &mut Vec<TrackData<'a>>,
    bin_len: &mut usize,
    max: usize,
    data: TrackData<'a>,
) -> AssetResult<usize> {
    let (count, width, kind, component, bytes) = data.shape();
    let len = count.checked_mul(width * bytes).ok_or_else(budget)?;
    let offset = *bin_len;
    *bin_len = offset
        .checked_add(len)
        .filter(|n| *n <= max)
        .ok_or_else(budget)?;
    let views = array(meta, "bufferViews")?;
    let view_index = views.len();
    views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": len }));
    let accessors = array(meta, "accessors")?;
    let index = accessors.len();
    let mut accessor = json!({
        "bufferView": view_index, "componentType": component, "type": kind, "count": count
    });
    if let TrackData::Times(times) = data {
        accessor["min"] = json!([times[0]]);
        accessor["max"] = json!([times[count - 1]]);
    }
    accessors.push(accessor);
    suffix.try_reserve(1).map_err(|_| budget())?;
    suffix.push(data);
    Ok(index)
}

#[allow(clippy::too_many_arguments)]
fn encode<'a>(
    view: &DocumentView<'a>,
    parsed: &source::Parsed<'_>,
    source_bytes: &[u8],
    indices: &[ChangedIndices<'a>],
    objects: &Objects,
    max: usize,
    limits: ExportLimits,
    import: ImportLimits,
    cancel: &Cancellation,
) -> AssetResult<Arc<[u8]>> {
    let bin = parsed.glb.bin.as_deref().ok_or_else(invalid)?;
    strict_chunks(source_bytes, parsed.glb.json.len(), bin.len())?;
    let max_json = limits.json_bytes.min(import.json_bytes);
    if parsed.glb.json.len() > max_json {
        return Err(budget());
    }
    metadata::exact_numbers(&parsed.glb.json, cancel)?;
    let (mut meta, _) = metadata::parse(&parsed.glb.json, limits.metadata_values, cancel)?;
    let root = meta.as_object_mut().ok_or_else(invalid)?;
    let original = match root.remove("animations") {
        None => Vec::new(),
        Some(Value::Array(clips)) => clips,
        _ => return Err(invalid()),
    };
    if original.len() != view.document().source_clip_count() {
        return Err(invalid());
    }
    let mut animations = Vec::new();
    animations
        .try_reserve_exact(view.animation_clips().len())
        .map_err(|_| budget())?;
    let mut suffix = Vec::new();
    let mut bin_len = bin.len();
    for (index, clip) in view.animation_clips().enumerate() {
        cancel.check()?;
        let mut animation = match clip.source_clip() {
            Some(index) => original.get(index).cloned().ok_or_else(invalid)?,
            None => json!({"channels": [], "samplers": []}),
        };
        if !clip.is_edited() {
            if clip.source_clip() != Some(index)
                && animation
                    .get("name")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
            {
                animation["name"] = json!(clip.name);
            }
            animations.push(animation);
            continue;
        }
        animation["name"] = json!(clip.name);
        let original_channels = std::mem::take(array(&mut animation, "channels")?);
        let mut channels = Vec::new();
        channels
            .try_reserve_exact(clip.tracks().len() + clip.weights().len())
            .map_err(|_| budget())?;
        let samplers = array(&mut animation, "samplers")?;
        for track in clip.tracks() {
            cancel.check()?;
            let (path, width) = match track.kind() {
                TrackKind::Translation => ("translation", 3),
                TrackKind::Rotation => ("rotation", 4),
                TrackKind::Scale => ("scale", 3),
            };
            let mut channel = match track.source_channel() {
                Some(id) => original_channels.get(id).cloned().ok_or_else(invalid)?,
                None => json!({"target": {"node": track.node().0, "path": path}}),
            };
            if track.is_edited() {
                let mut sampler = if let Some(id) = channel.get("sampler").and_then(Value::as_u64) {
                    samplers.get(id as usize).cloned().ok_or_else(invalid)?
                } else {
                    json!({})
                };
                let input = add_accessor(
                    &mut meta,
                    &mut suffix,
                    &mut bin_len,
                    max,
                    TrackData::Times(track.times()),
                )?;
                let output = add_accessor(
                    &mut meta,
                    &mut suffix,
                    &mut bin_len,
                    max,
                    TrackData::Values(track.values(), width),
                )?;
                sampler["input"] = json!(input);
                sampler["output"] = json!(output);
                sampler["interpolation"] = json!(match track.interpolation() {
                    Interpolation::Step => "STEP",
                    Interpolation::Linear => "LINEAR",
                    Interpolation::CubicSpline => "CUBICSPLINE",
                });
                channel["sampler"] = json!(samplers.len());
                samplers.push(sampler);
            }
            channels.push(channel);
        }
        // ADR-0065: morph weight channels, the file's own when untouched.
        for track in clip.weights() {
            cancel.check()?;
            let mut channel = match track.source_channel() {
                Some(id) => original_channels.get(id).cloned().ok_or_else(invalid)?,
                None => json!({"target": {"node": track.node().0, "path": "weights"}}),
            };
            if track.is_edited() || track.source_channel().is_none() {
                let mut sampler = if let Some(id) = channel.get("sampler").and_then(Value::as_u64) {
                    samplers.get(id as usize).cloned().ok_or_else(invalid)?
                } else {
                    json!({})
                };
                let input = add_accessor(
                    &mut meta,
                    &mut suffix,
                    &mut bin_len,
                    max,
                    TrackData::Times(track.times()),
                )?;
                let output = add_accessor(
                    &mut meta,
                    &mut suffix,
                    &mut bin_len,
                    max,
                    TrackData::Scalars(track.values()),
                )?;
                sampler["input"] = json!(input);
                sampler["output"] = json!(output);
                sampler["interpolation"] = json!(match track.interpolation() {
                    Interpolation::Step => "STEP",
                    Interpolation::Linear => "LINEAR",
                    Interpolation::CubicSpline => "CUBICSPLINE",
                });
                channel["sampler"] = json!(samplers.len());
                samplers.push(sampler);
            }
            channels.push(channel);
        }
        *array(&mut animation, "channels")? = channels;
        animations.push(animation);
    }
    if !animations.is_empty() {
        meta["animations"] = Value::Array(animations);
    }
    if view.skeleton_changed() {
        write_skeleton(view, &mut meta, &mut suffix, &mut bin_len, max, cancel)?;
    }
    // ADR-0070 3d: after the skeleton, so a placed joint root's written
    // transform is the placed rest pose.
    write_roots(&mut meta, &objects.roots)?;
    if let Some(scene) = objects.detached {
        write_detached(&mut meta, scene, &view.node_edits().detached, cancel)?;
    }
    // ADR-0070 §3a: removed triangles — a new index accessor per changed
    // primitive; ADR-0070 3b: a compacted / merged primitive also gets every
    // attribute and target accessor gathered through its vertex map (never
    // written into an accessor another primitive shares).
    for changed in indices {
        cancel.check()?;
        // ADR-0070 3c: NORMAL of the base and of every target that has it.
        if changed.normals {
            let id = MeshId(changed.ordinal);
            let base = view.primitive(id).normals.as_deref().ok_or_else(invalid)?;
            let accessor = add_accessor(
                &mut meta,
                &mut suffix,
                &mut bin_len,
                max,
                TrackData::Vectors(base),
            )?;
            let entry = array(&mut meta, "meshes")?
                .get_mut(changed.mesh)
                .and_then(|m| m.get_mut("primitives"))
                .and_then(|p| p.get_mut(changed.primitive))
                .and_then(Value::as_object_mut)
                .ok_or_else(invalid)?;
            entry
                .get_mut("attributes")
                .and_then(Value::as_object_mut)
                .ok_or_else(invalid)?
                .insert("NORMAL".into(), json!(accessor));
            if let Some(morph) = view.morph(id) {
                for (t, target) in morph.targets.iter().enumerate() {
                    let Some(deltas) = target.normals.as_deref() else {
                        continue;
                    };
                    let accessor = add_accessor(
                        &mut meta,
                        &mut suffix,
                        &mut bin_len,
                        max,
                        TrackData::Vectors(deltas),
                    )?;
                    array(&mut meta, "meshes")?
                        .get_mut(changed.mesh)
                        .and_then(|m| m.get_mut("primitives"))
                        .and_then(|p| p.get_mut(changed.primitive))
                        .and_then(|p| p.get_mut("targets"))
                        .and_then(|ts| ts.get_mut(t))
                        .and_then(Value::as_object_mut)
                        .ok_or_else(invalid)?
                        .insert("NORMAL".into(), json!(accessor));
                }
            }
        }
        if let Some(map) = changed.map {
            let primitive = view.primitive(MeshId(changed.ordinal));
            let morph = view.morph(MeshId(changed.ordinal));
            for g in &changed.gathers {
                cancel.check()?;
                let positions = match (g.key.as_str(), g.target) {
                    ("POSITION", None) => Some(primitive.positions.as_slice()),
                    ("POSITION", Some(t)) => Some(
                        morph
                            .and_then(|m| m.targets.get(t))
                            .ok_or_else(invalid)?
                            .positions
                            .as_slice(),
                    ),
                    _ => None,
                };
                let accessor =
                    add_gather(&mut meta, &mut suffix, &mut bin_len, max, g, map, positions)?;
                let entry = array(&mut meta, "meshes")?
                    .get_mut(changed.mesh)
                    .and_then(|m| m.get_mut("primitives"))
                    .and_then(|p| p.get_mut(changed.primitive))
                    .ok_or_else(invalid)?;
                let slot = match g.target {
                    None => entry.get_mut("attributes"),
                    Some(t) => entry.get_mut("targets").and_then(|ts| ts.get_mut(t)),
                };
                slot.and_then(Value::as_object_mut)
                    .ok_or_else(invalid)?
                    .insert(g.key.clone(), json!(accessor));
            }
        }
        if !changed.indices_changed {
            continue;
        }
        let inherited = index_metadata(&meta, changed.mesh, changed.primitive)?;
        let accessor = add_accessor(
            &mut meta,
            &mut suffix,
            &mut bin_len,
            max,
            TrackData::Indices(changed.indices),
        )?;
        if let Some(extras) = inherited {
            array(&mut meta, "accessors")?
                .get_mut(accessor)
                .and_then(Value::as_object_mut)
                .ok_or_else(invalid)?
                .insert("extras".into(), extras);
        }
        array(&mut meta, "meshes")?
            .get_mut(changed.mesh)
            .and_then(|m| m.get_mut("primitives"))
            .and_then(|p| p.get_mut(changed.primitive))
            .and_then(Value::as_object_mut)
            .ok_or_else(invalid)?
            .insert("indices".into(), json!(accessor));
    }
    array(&mut meta, "buffers")?
        .first_mut()
        .ok_or_else(invalid)?["byteLength"] = json!(bin_len);
    let mut output = Limited {
        bytes: Vec::new(),
        max: max_json,
        cancel,
        failure: None,
    };
    serde_json::to_writer(&mut output, &meta).map_err(|_| {
        AssetError::new(
            output.failure.unwrap_or(ErrorCode::InvalidFormat),
            "Cannot encode animation metadata",
        )
    })?;
    let (readback, _) = metadata::parse(&output.bytes, limits.metadata_values, cancel)?;
    if readback != meta {
        return Err(roundtrip::mismatch());
    }
    let json_len = padded(output.bytes.len());
    let total = 28usize
        .checked_add(json_len)
        .and_then(|n| n.checked_add(bin_len))
        .filter(|&n| n <= max && json_len <= max_json)
        .ok_or_else(budget)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(total).map_err(|_| budget())?;
    for word in [0x46546c67u32, 2, total as u32, json_len as u32, 0x4e4f534a] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(&output.bytes);
    bytes.resize(20 + json_len, b' ');
    bytes.extend((bin_len as u32).to_le_bytes());
    bytes.extend(0x004e4942u32.to_le_bytes());
    for chunk in bin.chunks(65536) {
        cancel.check()?;
        bytes.extend(chunk);
    }
    for data in suffix {
        match data {
            TrackData::Times(times) => {
                for chunk in times.chunks(4096) {
                    cancel.check()?;
                    for value in chunk {
                        bytes.extend(value.to_le_bytes());
                    }
                }
            }
            TrackData::Values(values, width) => {
                for chunk in values.chunks(4096) {
                    cancel.check()?;
                    for value in chunk {
                        for component in &value[..width] {
                            bytes.extend(component.to_le_bytes());
                        }
                    }
                }
            }
            TrackData::Matrices(matrices) => {
                for chunk in matrices.chunks(1024) {
                    cancel.check()?;
                    for value in chunk.iter().flatten().flatten() {
                        bytes.extend(value.to_le_bytes());
                    }
                }
            }
            TrackData::Joints(influences) => {
                for chunk in influences.chunks(4096) {
                    cancel.check()?;
                    for joint in chunk.iter().flat_map(|i| i.joints) {
                        bytes.extend(joint.to_le_bytes());
                    }
                }
            }
            TrackData::Weights(influences) => {
                for chunk in influences.chunks(4096) {
                    cancel.check()?;
                    for weight in chunk.iter().flat_map(|i| i.weights) {
                        bytes.extend(weight.to_le_bytes());
                    }
                }
            }
            TrackData::Scalars(values) => {
                for chunk in values.chunks(4096) {
                    cancel.check()?;
                    for value in chunk {
                        bytes.extend(value.to_le_bytes());
                    }
                }
            }
            TrackData::Indices(values) => {
                for chunk in values.chunks(4096) {
                    cancel.check()?;
                    for value in chunk {
                        bytes.extend(value.to_le_bytes());
                    }
                }
            }
            TrackData::Vectors(values) => {
                for chunk in values.chunks(4096) {
                    cancel.check()?;
                    for value in chunk.iter().flatten() {
                        bytes.extend(value.to_le_bytes());
                    }
                }
            }
            TrackData::Gather(map, offset, source_stride, element) => {
                let padding = element.div_ceil(4) * 4 - element;
                for (i, &v) in map.iter().enumerate() {
                    if i % 4096 == 0 {
                        cancel.check()?;
                    }
                    let start = (v as usize)
                        .checked_mul(source_stride)
                        .and_then(|n| n.checked_add(offset))
                        .ok_or_else(invalid)?;
                    let element = bin.get(start..start + element).ok_or_else(invalid)?;
                    bytes.extend_from_slice(element);
                    bytes.extend(std::iter::repeat_n(0u8, padding));
                }
            }
        }
    }
    if bytes.len() != total {
        return Err(roundtrip::mismatch());
    }
    Ok(Arc::from(bytes))
}

/// RIG-03: renamed nodes get their names; added nodes (after the file's
/// own) are appended with their translation, linked from their parents'
/// children; a skin whose joint table grew gets its joints and a new
/// inverse-bind accessor. Indices of the file's nodes never change.
fn write_skeleton<'a>(
    view: &DocumentView<'a>,
    meta: &mut Value,
    suffix: &mut Vec<TrackData<'a>>,
    bin_len: &mut usize,
    max: usize,
    cancel: &Cancellation,
) -> AssetResult<()> {
    let source = view.document().source_node_count();
    let nodes = view.nodes();
    let list = array(meta, "nodes")?;
    if list.len() != source || nodes.len() < source {
        return Err(invalid());
    }
    for &index in view.renamed() {
        cancel.check()?;
        let node = list.get_mut(index).ok_or_else(invalid)?;
        node["name"] = json!(nodes[index].name);
    }
    // RIG-03: a new rest transform is written as TRS.
    for &index in view.rested() {
        cancel.check()?;
        if index >= source {
            continue; // added joints are written below from their local
        }
        let rest = view
            .rest_transform(ad_document::NodeId(index))
            .ok_or_else(invalid)?;
        let node = list
            .get_mut(index)
            .and_then(Value::as_object_mut)
            .ok_or_else(invalid)?;
        node.remove("matrix");
        node.insert("translation".into(), json!(rest.translation));
        node.insert("rotation".into(), json!(rest.rotation));
        node.insert("scale".into(), json!(rest.scale));
    }
    list.try_reserve_exact(nodes.len() - source)
        .map_err(|_| budget())?;
    for node in &nodes[source..] {
        cancel.check()?;
        let m = node.local;
        let translation_only =
            (0..3).all(|c| (0..4).all(|r| m[c][r] == f32::from(u8::from(c == r)))) && m[3][3] == 1.;
        if !translation_only || !node.meshes.is_empty() {
            return Err(invalid());
        }
        let mut entry = json!({"name": node.name, "translation": [m[3][0], m[3][1], m[3][2]]});
        if !node.children.is_empty() {
            entry["children"] = json!(node.children.iter().map(|c| c.0).collect::<Vec<_>>());
        }
        list.push(entry);
    }
    // Children that differ from the file (an added joint, a deleted one).
    for (index, node) in nodes[..source].iter().enumerate() {
        cancel.check()?;
        let children: Vec<u64> = node.children.iter().map(|c| c.0 as u64).collect();
        let written: Vec<u64> = list[index]
            .get("children")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_u64).collect())
            .unwrap_or_default();
        if children != written {
            let entry = list[index].as_object_mut().ok_or_else(invalid)?;
            if children.is_empty() {
                entry.remove("children");
            } else {
                entry.insert("children".into(), json!(children));
            }
        }
    }
    let Some(rig) = view.rig() else {
        return Ok(());
    };
    // RIG-04: rewritten vertex joints and weights. Primitive ordinals run
    // over meshes, then their primitives, in file order.
    if !rig.edited_influences().is_empty() {
        let mut places = Vec::new();
        for (mesh, entry) in meta
            .get("meshes")
            .and_then(Value::as_array)
            .ok_or_else(invalid)?
            .iter()
            .enumerate()
        {
            let count = entry
                .get("primitives")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            places.extend((0..count).map(|primitive| (mesh, primitive)));
        }
        for &ordinal in rig.edited_influences() {
            cancel.check()?;
            // ADR-0070 3b: a candidate's own (compacted) influences.
            let influences = view.influences(MeshId(ordinal)).ok_or_else(invalid)?;
            let (mesh, primitive) = *places.get(ordinal).ok_or_else(invalid)?;
            let joints = add_accessor(meta, suffix, bin_len, max, TrackData::Joints(influences))?;
            let weights = add_accessor(meta, suffix, bin_len, max, TrackData::Weights(influences))?;
            let attributes = array(meta, "meshes")?[mesh]
                .get_mut("primitives")
                .and_then(|p| p.get_mut(primitive))
                .and_then(|p| p.get_mut("attributes"))
                .and_then(Value::as_object_mut)
                .ok_or_else(invalid)?;
            attributes.insert("JOINTS_0".into(), json!(joints));
            attributes.insert("WEIGHTS_0".into(), json!(weights));
        }
    }
    for (index, skin) in rig.skins.iter().enumerate() {
        cancel.check()?;
        let written = meta
            .get("skins")
            .and_then(|skins| skins.get(index))
            .and_then(|skin| skin.get("joints"))
            .and_then(Value::as_array)
            .ok_or_else(invalid)?
            .len();
        if written == skin.joints.len() && view.rested().is_empty() {
            continue;
        }
        let accessor = add_accessor(
            meta,
            suffix,
            bin_len,
            max,
            TrackData::Matrices(&skin.inverse_bind),
        )?;
        let entry = &mut array(meta, "skins")?[index];
        entry["joints"] = json!(skin.joints.iter().map(|j| j.0).collect::<Vec<_>>());
        entry["inverseBindMatrices"] = json!(accessor);
    }
    Ok(())
}

/// A saved copy read back from disk against the view it was saved from.
pub(crate) fn compare(
    view: &DocumentView<'_>,
    loaded: &AssetDocument,
    cancel: &Cancellation,
) -> AssetResult<()> {
    let parsed = source::parse(view.document().source(), ImportLimits::default(), cancel)?;
    let roots: Vec<_> = object_roots(view, &parsed, cancel)?
        .into_iter()
        .map(|(i, t)| (i, t.matrix()))
        .collect();
    compare_with_roots(view, loaded, &roots, cancel)
}

/// `roots`: the local transforms the export wrote for placed roots and
/// edited nodes (ADR-0070 3d).
fn compare_with_roots(
    view: &DocumentView<'_>,
    loaded: &AssetDocument,
    roots: &[(usize, [[f32; 4]; 4])],
    cancel: &Cancellation,
) -> AssetResult<()> {
    roundtrip::compare_with_nodes(
        view.document(),
        view.nodes(),
        &|mesh| (view.primitive(MeshId(mesh)), view.indices(MeshId(mesh))),
        (view.node_edits(), view.placement()),
        loaded,
        roots,
        cancel,
    )?;
    // ADR-0070 3b: influences as the view has them (a candidate's own).
    if !view.rig_matches(loaded.rig(), cancel)? {
        return Err(roundtrip::mismatch());
    }
    if view.animation_clips().len() != loaded.animation_clips().len() {
        return Err(roundtrip::mismatch());
    }
    for (a, b) in view.animation_clips().zip(loaded.animation_clips()) {
        cancel.check()?;
        if a.name != b.name || a.tracks().len() != b.tracks().len() {
            return Err(roundtrip::mismatch());
        }
        for (a, b) in a.tracks().iter().zip(b.tracks()) {
            cancel.check()?;
            if a.kind() != b.kind()
                || a.node() != b.node()
                || a.interpolation() != b.interpolation()
            {
                return Err(roundtrip::mismatch());
            }
            roundtrip::equal(a.times(), b.times(), cancel)?;
            compare_values(a, b, cancel)?;
        }
        if a.weights().len() != b.weights().len() {
            return Err(roundtrip::mismatch());
        }
        for (a, b) in a.weights().iter().zip(b.weights()) {
            cancel.check()?;
            if a.node() != b.node()
                || a.interpolation() != b.interpolation()
                || a.targets() != b.targets()
            {
                return Err(roundtrip::mismatch());
            }
            roundtrip::equal(a.times(), b.times(), cancel)?;
            roundtrip::equal(a.values(), b.values(), cancel)?;
        }
    }
    compare_morphs(view, loaded, cancel)
}

/// ADR-0065: the saved file has the same morph targets and weights —
/// ADR-0070 3b: each primitive's targets as the view has them.
fn compare_morphs(
    view: &DocumentView<'_>,
    b: &AssetDocument,
    cancel: &Cancellation,
) -> AssetResult<()> {
    let (a, b) = match (view.document().morphs(), b.morphs()) {
        (None, None) => return Ok(()),
        (Some(a), Some(b)) => (a, b),
        _ => return Err(roundtrip::mismatch()),
    };
    if a.primitives.len() != b.primitives.len() || a.nodes.len() > b.nodes.len() {
        return Err(roundtrip::mismatch());
    }
    for (mesh, b) in b.primitives.iter().enumerate() {
        cancel.check()?;
        match (view.morph(MeshId(mesh)), b.as_deref()) {
            (None, None) => {}
            (Some(a), Some(b)) => {
                if a.targets.len() != b.targets.len() || a.weights != b.weights {
                    return Err(roundtrip::mismatch());
                }
                for (a, b) in a.targets.iter().zip(&b.targets) {
                    // R9: a target's TANGENT deltas stay in the copy.
                    if a.tangents != b.tangents {
                        return Err(roundtrip::mismatch());
                    }
                    roundtrip::equal(&a.positions, &b.positions, cancel)?;
                    match (&a.normals, &b.normals) {
                        (None, None) => {}
                        (Some(a), Some(b)) => roundtrip::equal(a, b, cancel)?,
                        _ => return Err(roundtrip::mismatch()),
                    }
                }
            }
            _ => return Err(roundtrip::mismatch()),
        }
    }
    if a.nodes.iter().zip(&b.nodes).any(|(a, b)| a != b) {
        return Err(roundtrip::mismatch());
    }
    Ok(())
}

fn compare_values(a: &Track, b: &Track, cancel: &Cancellation) -> AssetResult<()> {
    if a.kind() != TrackKind::Rotation {
        return roundtrip::equal(a.values(), b.values(), cancel);
    }
    if a.values().len() != b.values().len() {
        return Err(roundtrip::mismatch());
    }
    let cubic = a.interpolation() == Interpolation::CubicSpline;
    for (chunk, (a, b)) in a
        .values()
        .chunks(4096)
        .zip(b.values().chunks(4096))
        .enumerate()
    {
        cancel.check()?;
        for (offset, (a, b)) in a.iter().zip(b).enumerate() {
            let key = !cubic || (chunk * 4096 + offset) % 3 == 1;
            let matches = if key {
                a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1e-6)
            } else {
                a == b
            };
            if !matches {
                return Err(roundtrip::mismatch());
            }
        }
    }
    Ok(())
}
