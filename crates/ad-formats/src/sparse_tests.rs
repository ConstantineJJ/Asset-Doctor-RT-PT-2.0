//! ADR-0077 (F1, F5): sparse accessors — read the same as their dense
//! equivalent, refused with a JSON path when broken.
use super::*;
use serde_json::{Value, json};

fn glb(mut json: Value, mut bin: Vec<u8>) -> Arc<[u8]> {
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    json["buffers"] = json!([{"byteLength": bin.len()}]);
    let mut text = serde_json::to_vec(&json).unwrap();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let mut out = Vec::new();
    for word in [
        0x46546c67u32,
        2,
        (28 + text.len() + bin.len()) as u32,
        text.len() as u32,
        0x4e4f534a,
    ] {
        out.extend(word.to_le_bytes());
    }
    out.extend(text);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004e4942u32.to_le_bytes());
    out.extend(bin);
    out.into()
}

type Edit = Box<dyn Fn(&mut Value, &mut Vec<u8>)>;

fn open(bytes: Arc<[u8]>) -> AssetResult<AssetDocument> {
    import_glb(
        bytes,
        "sparse.glb".into(),
        DocumentId(5),
        ImportLimits::default(),
        &Cancellation::default(),
    )
}

/// Four vertices in a quad (two triangles); bytes appended by `extra`.
/// View 0: positions (48 bytes), view 1: indices (12 bytes).
fn quad(extra: &[u8]) -> (Value, Vec<u8>) {
    let mut bin = Vec::new();
    for v in [0f32, 0., 0., 1., 0., 0., 1., 1., 0., 0., 1., 0.] {
        bin.extend(v.to_le_bytes());
    }
    for i in [0u16, 1, 2, 0, 2, 3] {
        bin.extend(i.to_le_bytes());
    }
    bin.extend_from_slice(extra);
    let json = json!({
        "asset": {"version": "2.0"},
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 48},
            {"buffer": 0, "byteOffset": 48, "byteLength": 12}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]},
            {"bufferView": 1, "componentType": 5123, "count": 6, "type": "SCALAR"}
        ],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0
    });
    (json, bin)
}

/// A morph target on the quad that lifts vertices 1 and 3 along Z by 2 and
/// 3, as a sparse accessor (no base view) with indices of `component`.
fn sparse_target(component: u32) -> Arc<[u8]> {
    let mut extra = Vec::new();
    let index_at = 60;
    match component {
        5121 => extra.extend([1u8, 3, 0, 0]),
        5123 => {
            extra.extend(1u16.to_le_bytes());
            extra.extend(3u16.to_le_bytes());
        }
        _ => {
            extra.extend(1u32.to_le_bytes());
            extra.extend(3u32.to_le_bytes());
        }
    }
    let index_len = match component {
        5121 => 2,
        5123 => 4,
        _ => 8,
    };
    let values_at = 60 + extra.len();
    for v in [0f32, 0., 2., 0., 0., 3.] {
        extra.extend(v.to_le_bytes());
    }
    let (mut json, bin) = quad(&extra);
    let views = json["bufferViews"].as_array_mut().unwrap();
    views.push(json!({"buffer": 0, "byteOffset": index_at, "byteLength": index_len}));
    views.push(json!({"buffer": 0, "byteOffset": values_at, "byteLength": 24}));
    json["accessors"].as_array_mut().unwrap().push(json!({
        "componentType": 5126, "count": 4, "type": "VEC3",
        "min": [0, 0, 0], "max": [0, 0, 3],
        "sparse": {
            "count": 2,
            "indices": {"bufferView": 2, "componentType": component},
            "values": {"bufferView": 3}
        }
    }));
    json["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION": 2}]);
    json["meshes"][0]["weights"] = json!([1.0]);
    glb(json, bin)
}

#[test]
fn sparse_morph_targets_with_u8_u16_and_u32_indices_read_as_dense() {
    for component in [5121, 5123, 5125] {
        let doc = open(sparse_target(component)).unwrap();
        let morph = doc
            .morphs()
            .unwrap()
            .primitive(ad_document::MeshId(0))
            .unwrap();
        assert_eq!(
            morph.targets[0].positions,
            [[0., 0., 0.], [0., 0., 2.], [0., 0., 0.], [0., 0., 3.]],
            "indices {component}"
        );
        // The mesh weight 1 applies the target in the shown pose.
        let scene = doc
            .snapshot(ImportLimits::default(), &Cancellation::default())
            .unwrap();
        assert_eq!(scene.positions[1], [1., 0., 2.]);
        assert!(doc.notes().iter().any(|n| n.contains("sparse): 1 из 3")));
        // F5: «Инфо» counts the file's accessors and lists the targets.
        let facts = doc.file_facts().unwrap();
        assert_eq!((facts.accessors, facts.sparse_accessors), (3, 1));
        assert_eq!(
            facts.morph_meshes,
            [("Меш 0".to_owned(), vec!["Цель 1".to_owned()])]
        );
    }
}

/// Sparse POSITION over a base view with a byte stride (interleaved
/// vertices with 4 padding bytes): vertex 2 is replaced.
#[test]
fn sparse_values_over_a_strided_base_view_replace_only_their_elements() {
    let mut bin = Vec::new();
    for p in [[0f32, 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]] {
        for v in p {
            bin.extend(v.to_le_bytes());
        }
        bin.extend([0xAB; 4]);
    }
    for i in [0u16, 1, 2, 0, 2, 3] {
        bin.extend(i.to_le_bytes());
    }
    let index_at = bin.len();
    bin.extend([2u8, 0, 0, 0]);
    let values_at = bin.len();
    for v in [5f32, 6., 7.] {
        bin.extend(v.to_le_bytes());
    }
    let json = json!({
        "asset": {"version": "2.0"},
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 64, "byteStride": 16},
            {"buffer": 0, "byteOffset": 64, "byteLength": 12},
            {"buffer": 0, "byteOffset": index_at, "byteLength": 1},
            {"buffer": 0, "byteOffset": values_at, "byteLength": 12}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3",
             "min": [0,0,0], "max": [5,6,7],
             "sparse": {"count": 1, "indices": {"bufferView": 2, "componentType": 5121},
                        "values": {"bufferView": 3}}},
            {"bufferView": 1, "componentType": 5123, "count": 6, "type": "SCALAR"}
        ],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0
    });
    let doc = open(glb(json, bin)).unwrap();
    assert_eq!(
        doc.primitives()[0].positions,
        [[0., 0., 0.], [1., 0., 0.], [5., 6., 7.], [0., 1., 0.]]
    );
}

/// Normalized values are put in first, then normalized like dense ones:
/// a sparse unsigned-byte TEXCOORD_0 (255 → 1.0, 51 → 0.2).
#[test]
fn sparse_normalized_values_are_normalized_like_dense_ones() {
    let mut extra = Vec::new();
    for uv in [[0u8, 0], [255, 0], [255, 255], [0, 255]] {
        extra.extend(uv);
    }
    extra.extend([3u8, 0, 0, 0]);
    extra.extend([51u8, 51, 0, 0]);
    let (mut json, bin) = quad(&extra);
    let views = json["bufferViews"].as_array_mut().unwrap();
    views.push(json!({"buffer": 0, "byteOffset": 60, "byteLength": 8}));
    views.push(json!({"buffer": 0, "byteOffset": 68, "byteLength": 1}));
    views.push(json!({"buffer": 0, "byteOffset": 72, "byteLength": 2}));
    json["accessors"].as_array_mut().unwrap().push(json!({
        "bufferView": 2, "componentType": 5121, "normalized": true, "count": 4, "type": "VEC2",
        "sparse": {"count": 1, "indices": {"bufferView": 3, "componentType": 5121},
                   "values": {"bufferView": 4}}
    }));
    json["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"] = json!(2);
    let doc = open(glb(json, bin)).unwrap();
    let uv = &doc.primitives()[0]
        .uv_channels
        .iter()
        .find(|c| c.set == 0)
        .expect("TEXCOORD_0 is read")
        .values;
    assert_eq!(uv[1], [1., 0.]);
    assert!((uv[3][0] - 0.2).abs() < 1e-6 && (uv[3][1] - 0.2).abs() < 1e-6);
}

#[test]
fn broken_sparse_accessors_are_refused_with_their_json_path() {
    let base = || {
        let source = sparse_target(5123);
        let len = u32::from_le_bytes(source[12..16].try_into().unwrap()) as usize;
        let json: Value = serde_json::from_slice(&source[20..20 + len]).unwrap();
        let bin_len = u32::from_le_bytes(source[20 + len..24 + len].try_into().unwrap()) as usize;
        (json, source[28 + len..28 + len + bin_len].to_vec())
    };
    let cases: Vec<(&str, &str, Edit)> = vec![
        (
            "zero count",
            "/accessors/2/sparse/count",
            Box::new(|j: &mut Value, _: &mut Vec<u8>| {
                j["accessors"][2]["sparse"]["count"] = json!(0);
            }),
        ),
        (
            "count above the accessor's",
            "/accessors/2/sparse/count",
            Box::new(|j: &mut Value, _: &mut Vec<u8>| {
                j["accessors"][2]["sparse"]["count"] = json!(5);
            }),
        ),
        (
            "index outside the accessor",
            "/accessors/2/sparse/indices",
            Box::new(|_: &mut Value, b: &mut Vec<u8>| {
                b[62..64].copy_from_slice(&9u16.to_le_bytes());
            }),
        ),
        (
            "decreasing indices",
            "/accessors/2/sparse/indices",
            Box::new(|_: &mut Value, b: &mut Vec<u8>| {
                b[60..62].copy_from_slice(&3u16.to_le_bytes());
                b[62..64].copy_from_slice(&1u16.to_le_bytes());
            }),
        ),
        (
            "repeated index",
            "/accessors/2/sparse/indices",
            Box::new(|_: &mut Value, b: &mut Vec<u8>| {
                b[62..64].copy_from_slice(&1u16.to_le_bytes());
            }),
        ),
        (
            "indices past their view",
            "/accessors/2/sparse/indices",
            Box::new(|j: &mut Value, _: &mut Vec<u8>| {
                j["accessors"][2]["sparse"]["indices"]["byteOffset"] = json!(2);
            }),
        ),
        (
            "values past their view",
            "/accessors/2/sparse/values",
            Box::new(|j: &mut Value, _: &mut Vec<u8>| {
                j["bufferViews"][3]["byteLength"] = json!(20);
            }),
        ),
    ];
    for (what, path, edit) in &cases {
        let (mut json, mut bin) = base();
        edit(&mut json, &mut bin);
        let error = open(glb(json, bin))
            .err()
            .unwrap_or_else(|| panic!("{what}: opened"));
        assert!(error.to_string().contains(path), "{what}: {error}");
    }
    // A stride on the sparse values' view is a spec slip: read, and noted.
    let (mut json, bin) = base();
    json["bufferViews"][3]["byteStride"] = json!(12);
    let doc = open(glb(json, bin)).unwrap();
    assert!(
        doc.notes()
            .iter()
            .any(|n| n.contains("/accessors/2/sparse/values")),
        "{:?}",
        doc.notes()
    );
}

/// The owner's Reaper GLB (Blender 5.3.1; 25 sparse morph accessors with no
/// base view). Runs only with `AD_REAPER_GLB` set to its path.
#[test]
fn the_reaper_glb_opens_with_its_morph_targets() {
    let Ok(path) = std::env::var("AD_REAPER_GLB") else {
        return;
    };
    let bytes: Arc<[u8]> = std::fs::read(path).unwrap().into();
    let started = std::time::Instant::now();
    let doc = open(bytes).unwrap();
    let elapsed = started.elapsed();
    let morphs = doc.morphs().expect("morph targets");
    let mut names = Vec::new();
    for (index, primitive) in morphs.primitives.iter().enumerate() {
        if let Some(primitive) = primitive {
            names.push(format!("{index}: {:?}", primitive.names));
        }
    }
    let triangles: usize = doc.primitives().iter().map(|p| p.indices.len() / 3).sum();
    eprintln!(
        "reaper nodes={} primitives={} triangles={triangles} clips={} morphs={:?} import_ms={}",
        doc.nodes().len(),
        doc.primitives().len(),
        doc.animation_clips().len(),
        names,
        elapsed.as_millis()
    );
    for clip in doc.animation_clips() {
        eprintln!("clip {} {:.2}s", clip.name, clip.duration);
    }
    for note in doc.notes() {
        eprintln!("note {note}");
    }
    let facts = doc.file_facts().unwrap();
    eprintln!("facts {facts:?}");
    assert_eq!(facts.sparse_accessors, 25);
    assert_eq!(facts.alpha_blend, 1);
    assert_eq!(doc.nodes().len(), 68);
    assert_eq!(doc.animation_clips().len(), 14);
    assert_eq!(triangles, 40_833);
    let all: Vec<&String> = morphs
        .primitives
        .iter()
        .flatten()
        .flat_map(|p| p.names.iter())
        .collect();
    for name in [
        "Blink",
        "Happy",
        "Focused",
        "Surprised",
        "Flow",
        "Inverted",
        "InvFlow",
        "StreamDown",
        "StreamUp",
    ] {
        assert!(
            all.iter().any(|n| n.as_str() == name),
            "morph {name}: {all:?}"
        );
    } // With `AD_REAPER_DENSE` (the same file with dense arrays): the same
    // targets, and (in a release run) at most 1.2 × its import time.
    let Ok(dense_path) = std::env::var("AD_REAPER_DENSE") else {
        return;
    };
    let dense_bytes: Arc<[u8]> = std::fs::read(dense_path).unwrap().into();
    let sparse_bytes: Arc<[u8]> = std::fs::read(std::env::var("AD_REAPER_GLB").unwrap())
        .unwrap()
        .into();
    let dense = open(dense_bytes.clone()).unwrap();
    for (a, b) in morphs
        .primitives
        .iter()
        .zip(&dense.morphs().unwrap().primitives)
    {
        let (Some(a), Some(b)) = (a, b) else {
            assert!(a.is_none() && b.is_none());
            continue;
        };
        for (ta, tb) in a.targets.iter().zip(&b.targets) {
            assert_eq!(ta.positions, tb.positions);
            assert_eq!(ta.normals, tb.normals);
        }
    }
    let time = |bytes: &Arc<[u8]>| {
        (0..5)
            .map(|_| {
                let started = std::time::Instant::now();
                open(bytes.clone()).unwrap();
                started.elapsed().as_secs_f64()
            })
            .fold(f64::MAX, f64::min)
    };
    let (sparse_s, dense_s) = (time(&sparse_bytes), time(&dense_bytes));
    eprintln!(
        "reaper import sparse={:.0} ms dense={:.0} ms ratio={:.2}",
        sparse_s * 1000.,
        dense_s * 1000.,
        sparse_s / dense_s
    );
    if !cfg!(debug_assertions) {
        assert!(
            sparse_s <= dense_s * 1.2,
            "sparse import is slower than 1.2 ×"
        );
    }
}

/// ADR-0077 (F5): an optional extension that does not change the geometry
/// opens with a note; a required one the build lacks is refused by name.
#[test]
fn optional_texture_transform_opens_and_a_missing_required_extension_is_named() {
    let (mut json, bin) = quad(&[]);
    json["extensionsUsed"] = json!(["KHR_texture_transform"]);
    let doc = open(glb(json, bin)).unwrap();
    assert!(
        doc.notes()
            .iter()
            .any(|n| n.contains("KHR_texture_transform")),
        "{:?}",
        doc.notes()
    );
    assert_eq!(
        doc.file_facts().unwrap().extensions_used,
        ["KHR_texture_transform"]
    );
    let (mut json, bin) = quad(&[]);
    json["extensionsUsed"] = json!(["KHR_texture_transform", "EXT_future"]);
    json["extensionsRequired"] = json!(["EXT_future"]);
    let error = open(glb(json, bin)).err().unwrap().to_string();
    assert!(
        error.contains("/extensionsRequired") && error.contains("EXT_future"),
        "{error}"
    );
}

/// ADR-0081 (А4): each AD primitive knows its glTF mesh and primitive.
#[test]
fn primitives_carry_their_gltf_mesh_and_primitive_index() {
    let (mut json, bin) = quad(&[]);
    let p = json["meshes"][0]["primitives"][0].clone();
    json["meshes"] = json!([{"primitives": [p.clone(), p.clone()]}, {"primitives": [p]}]);
    json["nodes"] = json!([{"mesh": 0}, {"mesh": 1}]);
    json["scenes"] = json!([{"nodes": [0, 1]}]);
    let doc = open(glb(json, bin)).unwrap();
    let addresses: Vec<(u32, u32)> = (0..doc.primitives().len())
        .map(|i| {
            let a = doc.file_primitive(ad_document::MeshId(i)).unwrap();
            (a.mesh, a.primitive)
        })
        .collect();
    assert_eq!(addresses, [(0, 0), (0, 1), (1, 0)]);
}
