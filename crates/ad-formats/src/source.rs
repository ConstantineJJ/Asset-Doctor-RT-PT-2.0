//! Shared bounded GLB metadata/container preflight. No decoded asset allocation.
use ad_document::{AssetError, AssetResult, Cancellation, ErrorCode, ImportLimits};

pub(crate) struct Parsed<'a> {
    pub document: gltf::Document,
    pub glb: gltf::binary::Glb<'a>,
    /// ADR-0077 (F1/F5): what the preflight found worth telling (sparse
    /// accessors read, spec slips read leniently), for the import notes.
    pub notes: Vec<String>,
    /// ADR-0077 (F5): required extensions as the file lists them (the
    /// ignorable ones are left out of `document`), and the sparse count.
    pub required: Vec<String>,
    pub sparse: usize,
}
pub(crate) fn parse_for_export<'a>(
    source: &'a [u8],
    limits: ImportLimits,
    cancel: &Cancellation,
) -> AssetResult<Parsed<'a>> {
    let parsed = parse(source, limits, cancel)?;
    if parsed.document.skins().len() > 0 || parsed.document.animations().len() > 0 {
        return Err(AssetError::new(
            ErrorCode::Unsupported,
            "Экспорт GLB со скином или анимацией пока не поддерживается.",
        ));
    }
    Ok(parsed)
}

fn read_root(json: &[u8], cancel: &Cancellation) -> AssetResult<gltf::json::Root> {
    let invalid = |error| {
        AssetError::new(
            ErrorCode::InvalidFormat,
            format!("Invalid glTF metadata: {error}"),
        )
    };
    match gltf::json::deserialize::from_slice(json) {
        Ok(root) => Ok(root),
        Err(error) => {
            // Two exporter slips are read leniently, in the decoded metadata
            // only (the file is never changed): a scene without `nodes`
            // (allowed by glTF, required by gltf-json 1.4.1) and a negative
            // `texCoord` (-1 from some exporters), read as set 0.
            let text = error.to_string();
            if !text.starts_with("missing field `nodes` at line ")
                && !text.contains("invalid value: integer `-")
            {
                return Err(invalid(error));
            }
            let (mut metadata, _) = crate::metadata::parse(
                json,
                crate::ExportLimits::default().metadata_values,
                cancel,
            )?;
            if let Some(scenes) = metadata
                .get_mut("scenes")
                .and_then(serde_json::Value::as_array_mut)
            {
                for scene in scenes
                    .iter_mut()
                    .filter_map(serde_json::Value::as_object_mut)
                {
                    cancel.check()?;
                    scene
                        .entry("nodes")
                        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
                }
            }
            negative_tex_coords(&mut metadata, cancel)?;
            gltf::json::deserialize::from_value(metadata).map_err(|_| invalid(error))
        }
    }
}

/// Sets every negative `texCoord` to 0; returns how many were changed.
pub(crate) fn negative_tex_coords(
    value: &mut serde_json::Value,
    cancel: &Cancellation,
) -> AssetResult<usize> {
    let mut changed = 0;
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        cancel.check()?;
        match value {
            serde_json::Value::Object(map) => {
                for (key, item) in map.iter_mut() {
                    if key == "texCoord" && item.as_i64().is_some_and(|v| v < 0) {
                        *item = serde_json::Value::from(0);
                        changed += 1;
                    } else if item.is_object() || item.is_array() {
                        pending.push(item);
                    }
                }
            }
            serde_json::Value::Array(items) => {
                pending.extend(items.iter_mut().filter(|v| v.is_object() || v.is_array()));
            }
            _ => {}
        }
    }
    Ok(changed)
}

/// Required extensions that only add things this viewer does not show and
/// can be left out without changing the geometry or materials it shows.
const IGNORABLE_REQUIRED: [&str; 1] = ["KHR_lights_punctual"];

pub(crate) fn parse<'a>(
    source: &'a [u8],
    limits: ImportLimits,
    cancel: &Cancellation,
) -> AssetResult<Parsed<'a>> {
    cancel.check()?;
    let invalid = |message: &str| AssetError::new(ErrorCode::InvalidFormat, message);
    let unsupported = |message: &str| AssetError::new(ErrorCode::Unsupported, message);
    let budget = || {
        AssetError::new(
            ErrorCode::ResourceLimit,
            "Import exceeds the configured resource budget",
        )
    };
    if source.len() > limits.source_bytes {
        return Err(budget());
    }
    if source.len() < 20 || &source[..4] != b"glTF" {
        return Err(invalid("Choose a self-contained GLB 2 file"));
    }
    let word = |offset| {
        u32::from_le_bytes(
            source[offset..offset + 4]
                .try_into()
                .expect("Header length checked"),
        )
    };
    if word(4) != 2 || word(8) as usize != source.len() || word(16) != 0x4e4f534a {
        return Err(invalid("Invalid or truncated GLB header"));
    }
    if word(12) as usize > limits.json_bytes {
        return Err(budget());
    }
    let glb = gltf::binary::Glb::from_slice(source)
        .map_err(|e| invalid(&format!("Invalid GLB container: {e}")))?;
    let mut root = read_root(&glb.json, cancel)?;
    let missing: Vec<&str> = root
        .extensions_required
        .iter()
        .map(String::as_str)
        .filter(|name| !IGNORABLE_REQUIRED.contains(name))
        .collect();
    if !missing.is_empty() {
        let names: String = missing
            .iter()
            .take(5)
            .copied()
            .collect::<Vec<_>>()
            .join(", ")
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        return Err(unsupported(&format!(
            "/extensionsRequired: this build does not support required glTF extensions: {names}"
        )));
    }
    let required = root.extensions_required.clone();
    // gltf validates required extensions against what it implements itself;
    // the ignorable ones are left out of the decoded metadata only.
    root.extensions_required
        .retain(|name| !IGNORABLE_REQUIRED.contains(&name.as_str()));
    if root.nodes.len() > limits.nodes {
        return Err(budget());
    }
    // gltf-json 1.4.1's POSITION validation hook indexes this reference before
    // returning validation errors. Preflight it before invoking that dependency.
    for mesh in &root.meshes {
        for primitive in &mesh.primitives {
            cancel.check()?;
            if primitive
                .attributes
                .values()
                .any(|id| id.value() >= root.accessors.len())
            {
                return Err(invalid("Primitive attribute references a missing accessor"));
            }
        }
    }
    for animation in &root.animations {
        cancel.check()?;
        if animation
            .channels
            .iter()
            .any(|channel| channel.sampler.value() >= animation.samplers.len())
        {
            return Err(invalid("Animation channel references a missing sampler"));
        }
        // ADR-0076 P9.5: gltf 1.4.1 looks the target node up unchecked
        // (a panic) before its validation reports it.
        if animation
            .channels
            .iter()
            .any(|channel| channel.target.node.value() >= root.nodes.len())
        {
            return Err(invalid("Animation channel targets a missing node"));
        }
    }
    let doc = gltf::Document::from_json(root)
        .map_err(|e| invalid(&format!("glTF validation failed: {e}")))?;
    cancel.check()?;
    if let Some(name) = doc.extensions_used().find(|name| {
        matches!(
            *name,
            "KHR_draco_mesh_compression" | "EXT_meshopt_compression" | "KHR_mesh_quantization"
        )
    }) {
        return Err(unsupported(&format!(
            "/extensionsUsed: compressed/quantized geometry ({name}) is not supported in this build"
        )));
    }
    let bin = glb
        .bin
        .as_deref()
        .ok_or_else(|| invalid("GLB has no embedded BIN geometry"))?;
    if doc.buffers().len() != 1 {
        return Err(unsupported("This build requires one embedded GLB buffer"));
    }
    for buffer in doc.buffers() {
        if !matches!(buffer.source(), gltf::buffer::Source::Bin) {
            return Err(unsupported(
                "External/data-URI buffers are not supported; use self-contained GLB BIN geometry",
            ));
        }
        if buffer.length() > bin.len() {
            return Err(invalid("Embedded buffer length exceeds BIN chunk"));
        }
    }
    for image in doc.images() {
        if let gltf::image::Source::Uri { uri, .. } = image.source()
            && !uri.starts_with("data:")
        {
            return Err(unsupported(
                "External textures are not supported; embed resources in the GLB",
            ));
        }
    }
    for view in doc.views() {
        if view
            .offset()
            .checked_add(view.length())
            .is_none_or(|end| end > view.buffer().length() || end > bin.len())
        {
            return Err(invalid("Buffer view is outside its embedded buffer"));
        }
    }
    let mut sparse = 0usize;
    let mut slips = Vec::new();
    for accessor in doc.accessors() {
        let at = accessor.index();
        let path = |part: &str| format!("/accessors/{at}{part}");
        match accessor.view() {
            Some(view) => {
                let stride = view.stride().unwrap_or(accessor.size());
                let end = accessor
                    .count()
                    .saturating_sub(1)
                    .checked_mul(stride)
                    .and_then(|bytes| bytes.checked_add(accessor.size()))
                    .and_then(|bytes| bytes.checked_add(accessor.offset()));
                if accessor.count() == 0
                    || stride < accessor.size()
                    || end.is_none_or(|end| end > view.length())
                {
                    return Err(invalid(&format!(
                        "{}: accessor count/stride exceeds its buffer view",
                        path("")
                    )));
                }
            }
            // ADR-0077: a sparse accessor without a view starts from zeros.
            None if accessor.sparse().is_some() => {
                if accessor.count() == 0 {
                    return Err(invalid(&format!("{}: accessor count is 0", path(""))));
                }
            }
            None => {
                return Err(unsupported(&format!(
                    "{}: an accessor has no buffer view",
                    path("")
                )));
            }
        }
        if accessor.sparse().is_some() {
            cancel.check()?;
            sparse_preflight(&accessor, bin, &path, &mut slips)?;
            sparse += 1;
        }
    }
    let mut notes = Vec::new();
    // ADR-0077 (F5): an optional extension that changes how textures lie,
    // not the geometry: the file opens, the transform is not applied.
    if doc
        .extensions_used()
        .any(|name| name == "KHR_texture_transform")
    {
        notes.push("Сдвиг, поворот и масштаб UV в материалах (KHR_texture_transform) не применяются: текстуры могут лечь иначе, чем в других программах. При сохранении расширение остаётся в файле.".into());
    }
    if sparse > 0 {
        notes.push(format!(
            "Разреженные accessors (sparse): {sparse} из {}; распакованы при загрузке в обычные массивы. При сохранении изменённых деталей их данные пишутся обычными массивами.",
            doc.accessors().len()
        ));
    }
    if !slips.is_empty() {
        let shown = slips.iter().take(3).cloned().collect::<Vec<_>>().join("; ");
        notes.push(format!(
            "Отступления от спецификации glTF прочитаны мягко ({}): {shown}{}",
            slips.len(),
            if slips.len() > 3 { "; …" } else { "" }
        ));
    }
    Ok(Parsed {
        document: doc,
        glb,
        notes,
        required,
        sparse,
    })
}

/// ADR-0077 (F1): checks one sparse accessor against the spec before the
/// gltf reader applies it (that reader trusts it: a short range panics,
/// unsorted or out-of-range indices silently give wrong values).
fn sparse_preflight(
    accessor: &gltf::Accessor<'_>,
    bin: &[u8],
    path: &dyn Fn(&str) -> String,
    slips: &mut Vec<String>,
) -> AssetResult<()> {
    let invalid = |part: &str, message: &str| {
        AssetError::new(
            ErrorCode::InvalidFormat,
            format!("{}: {message}", path(part)),
        )
    };
    let sparse = accessor.sparse().expect("checked by the caller");
    let count = sparse.count();
    if count == 0 || count > accessor.count() {
        return Err(invalid(
            "/sparse/count",
            &format!(
                "sparse count {count} must be from 1 to the accessor count {}",
                accessor.count()
            ),
        ));
    }
    let indices = sparse.indices();
    let values = sparse.values();
    let range = |view: gltf::buffer::View<'_>, offset: usize, size: usize, part: &str| {
        let start = view.offset().checked_add(offset);
        let end = count
            .checked_mul(size)
            .and_then(|bytes| bytes.checked_add(offset));
        match (start, end) {
            (Some(start), Some(end))
                if end <= view.length() && start + (end - offset) <= bin.len() =>
            {
                Ok(start..start + (end - offset))
            }
            _ => Err(invalid(part, "sparse data is outside its buffer view")),
        }
    };
    let index_size = indices.index_type().size();
    let index_bytes = range(
        indices.view(),
        indices.offset(),
        index_size,
        "/sparse/indices",
    )?;
    range(
        values.view(),
        values.offset(),
        accessor.size(),
        "/sparse/values",
    )?;
    for (view, part) in [
        (indices.view(), "/sparse/indices"),
        (values.view(), "/sparse/values"),
    ] {
        if view.stride().is_some() || view.target().is_some() {
            slips.push(format!(
                "{}: у bufferView разреженных данных не должно быть byteStride и target",
                path(part)
            ));
        }
    }
    let bytes = &bin[index_bytes];
    let mut previous: Option<usize> = None;
    for chunk in bytes.chunks_exact(index_size) {
        let index = match index_size {
            1 => usize::from(chunk[0]),
            2 => usize::from(u16::from_le_bytes([chunk[0], chunk[1]])),
            _ => u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as usize,
        };
        if index >= accessor.count() {
            return Err(invalid(
                "/sparse/indices",
                &format!(
                    "sparse index {index} is outside the accessor count {}",
                    accessor.count()
                ),
            ));
        }
        if previous.is_some_and(|p| index <= p) {
            return Err(invalid(
                "/sparse/indices",
                "sparse indices must strictly increase",
            ));
        }
        previous = Some(index);
    }
    Ok(())
}

/// ADR-0077 (F1): a sparse accessor's elements as tight bytes — its view's
/// elements (or zeros) with the sparse values put in, byte for byte — for
/// export paths that copy source elements; None for a plain accessor, read
/// in place.
pub(crate) fn densified(
    accessor: &gltf::Accessor<'_>,
    bin: &[u8],
) -> AssetResult<Option<std::sync::Arc<[u8]>>> {
    let Some(sparse) = accessor.sparse() else {
        return Ok(None);
    };
    let invalid = || {
        AssetError::new(
            ErrorCode::InvalidFormat,
            format!(
                "/accessors/{}/sparse: data outside the buffer",
                accessor.index()
            ),
        )
    };
    let size = accessor.size();
    let total = accessor.count().checked_mul(size).ok_or_else(invalid)?;
    let mut dense = Vec::new();
    dense.try_reserve_exact(total).map_err(|_| invalid())?;
    match accessor.view() {
        Some(view) => {
            let stride = view.stride().unwrap_or(size);
            let start = view.offset() + accessor.offset();
            for i in 0..accessor.count() {
                let at = start + i * stride;
                dense.extend_from_slice(bin.get(at..at + size).ok_or_else(invalid)?);
            }
        }
        None => dense.resize(total, 0),
    }
    let indices = sparse.indices();
    let values = sparse.values();
    let index_size = indices.index_type().size();
    let index_start = indices.view().offset() + indices.offset();
    let value_start = values.view().offset() + values.offset();
    for i in 0..sparse.count() {
        let at = index_start + i * index_size;
        let chunk = bin.get(at..at + index_size).ok_or_else(invalid)?;
        let index = match index_size {
            1 => usize::from(chunk[0]),
            2 => usize::from(u16::from_le_bytes([chunk[0], chunk[1]])),
            _ => u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as usize,
        };
        let value = bin
            .get(value_start + i * size..value_start + (i + 1) * size)
            .ok_or_else(invalid)?;
        dense
            .get_mut(index * size..(index + 1) * size)
            .ok_or_else(invalid)?
            .copy_from_slice(value);
    }
    Ok(Some(std::sync::Arc::from(dense)))
}
