//! ADR-0076 P9.5: crafted, broken and hostile GLB files. Each one must end
//! in a refusal with a reason or a correct load — never a panic, a hang, a
//! stack overflow or an allocation the limits do not allow. Runs on a thread
//! with a worker-sized stack (2 MB), as the program's loader does.
use super::*;
use serde_json::{Value, json};

fn glb(mut json: Value, mut bin: Vec<u8>) -> Vec<u8> {
    if json.get("buffers").is_some() {
        json["buffers"][0]["byteLength"] = json!(bin.len());
    }
    let mut text = serde_json::to_vec(&json).unwrap();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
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
    out
}

/// One triangle: positions (36 bytes) then u16 indices (6 + 2 padding).
fn triangle(positions: [[f32; 3]; 3], indices: [u16; 3]) -> (Value, Vec<u8>) {
    let mut bin = Vec::new();
    for p in positions {
        for v in p {
            bin.extend(v.to_le_bytes());
        }
    }
    for i in indices {
        bin.extend(i.to_le_bytes());
    }
    bin.extend([0, 0]);
    let json = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": 0}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 36},
            {"buffer": 0, "byteOffset": 36, "byteLength": 6}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
             "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}
        ],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0
    });
    (json, bin)
}
type Edit = Box<dyn Fn(&mut Value)>;
type EditWithBin = Box<dyn Fn(&mut Value, &mut Vec<u8>)>;

fn plain() -> (Value, Vec<u8>) {
    triangle([[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], [0, 1, 2])
}

/// Import + snapshot on a 2 MB-stack thread, under a time limit.
fn open(bytes: Vec<u8>) -> std::result::Result<AssetDocument, String> {
    let worker = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let c = Cancellation::default();
            let doc = import_glb(
                Arc::from(bytes),
                "hostile.glb".into(),
                DocumentId(7),
                ImportLimits::default(),
                &c,
            )
            .map_err(|e| e.to_string())?;
            doc.snapshot(ImportLimits::default(), &c)
                .map_err(|e| e.to_string())?;
            Ok(doc)
        })
        .unwrap();
    let started = std::time::Instant::now();
    let result = worker.join().map_err(|_| "PANIC".to_owned())?;
    assert!(started.elapsed().as_secs() < 30, "too slow");
    result
}
fn refused(bytes: Vec<u8>, what: &str) -> String {
    match open(bytes) {
        Ok(_) => panic!("{what}: opened, expected a refusal"),
        Err(e) => {
            assert_ne!(e, "PANIC", "{what}: panicked");
            e
        }
    }
}

#[test]
fn a_plain_triangle_opens() {
    open(glb(plain().0, plain().1)).unwrap();
}

#[test]
fn broken_references_and_counts_are_refused_with_a_reason() {
    let cases: Vec<(&str, Edit)> = vec![
        ("index past the vertices", Box::new(|_: &mut Value| {})),
        (
            "accessor past its view",
            Box::new(|j: &mut Value| j["accessors"][0]["count"] = json!(4)),
        ),
        (
            "view past the buffer",
            Box::new(|j: &mut Value| j["bufferViews"][1]["byteLength"] = json!(400)),
        ),
        (
            "missing accessor",
            Box::new(|j: &mut Value| {
                j["meshes"][0]["primitives"][0]["attributes"]["POSITION"] = json!(9)
            }),
        ),
        (
            "missing node in a scene",
            Box::new(|j: &mut Value| j["scenes"][0]["nodes"] = json!([5])),
        ),
        (
            "missing mesh",
            Box::new(|j: &mut Value| j["nodes"][0]["mesh"] = json!(3)),
        ),
        (
            "zero-count accessor",
            Box::new(|j: &mut Value| j["accessors"][1]["count"] = json!(0)),
        ),
        (
            "huge count",
            Box::new(|j: &mut Value| j["accessors"][0]["count"] = json!(4_294_967_295u64)),
        ),
        (
            "POSITION as bytes",
            Box::new(|j: &mut Value| j["accessors"][0]["componentType"] = json!(5121)),
        ),
        (
            "unknown required extension",
            Box::new(|j: &mut Value| j["extensionsRequired"] = json!(["EXT_hostile"])),
        ),
        (
            "broken sparse accessor",
            Box::new(|j: &mut Value| {
                j["accessors"][0]["sparse"] = json!({
                    "count": 0,
                    "indices": {"bufferView": 1, "componentType": 5123},
                    "values": {"bufferView": 0}
                })
            }),
        ),
    ];
    for (index, (what, edit)) in cases.iter().enumerate() {
        let (mut json, bin) = if index == 0 {
            triangle([[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], [0, 1, 7])
        } else {
            plain()
        };
        edit(&mut json);
        let reason = refused(glb(json, bin), what);
        assert!(!reason.is_empty(), "{what}");
    }
}

/// Every index of the glTF tables pointing past its table: refused with a
/// reason (some reached the gltf crate's unchecked lookups before).
#[test]
fn every_out_of_range_reference_is_refused_without_panic() {
    let cases: Vec<(&str, Edit)> = vec![
        (
            "skin skeleton",
            Box::new(|j: &mut Value| {
                j["skins"] = json!([{"joints": [0], "skeleton": 77}]);
            }),
        ),
        (
            "skin inverse binds",
            Box::new(|j: &mut Value| {
                j["skins"] = json!([{"joints": [0], "inverseBindMatrices": 77}]);
            }),
        ),
        (
            "node skin",
            Box::new(|j: &mut Value| j["nodes"][0]["skin"] = json!(77)),
        ),
        (
            "node camera",
            Box::new(|j: &mut Value| j["nodes"][0]["camera"] = json!(77)),
        ),
        (
            "node child",
            Box::new(|j: &mut Value| j["nodes"][0]["children"] = json!([77])),
        ),
        (
            "primitive indices",
            Box::new(|j: &mut Value| j["meshes"][0]["primitives"][0]["indices"] = json!(77)),
        ),
        (
            "primitive material",
            Box::new(|j: &mut Value| j["meshes"][0]["primitives"][0]["material"] = json!(77)),
        ),
        (
            "morph target accessor",
            Box::new(|j: &mut Value| {
                j["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION": 77}])
            }),
        ),
        (
            "accessor view",
            Box::new(|j: &mut Value| j["accessors"][0]["bufferView"] = json!(77)),
        ),
        (
            "view buffer",
            Box::new(|j: &mut Value| j["bufferViews"][0]["buffer"] = json!(77)),
        ),
        (
            "material texture",
            Box::new(|j: &mut Value| {
                j["materials"] =
                    json!([{"pbrMetallicRoughness": {"baseColorTexture": {"index": 77}}}]);
                j["meshes"][0]["primitives"][0]["material"] = json!(0);
            }),
        ),
        (
            "texture image",
            Box::new(|j: &mut Value| {
                j["textures"] = json!([{"source": 77}]);
                j["materials"] =
                    json!([{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}]);
                j["meshes"][0]["primitives"][0]["material"] = json!(0);
            }),
        ),
        (
            "texture sampler",
            Box::new(|j: &mut Value| {
                j["images"] = json!([{"bufferView": 0, "mimeType": "image/png"}]);
                j["textures"] = json!([{"source": 0, "sampler": 77}]);
            }),
        ),
        (
            "image view",
            Box::new(|j: &mut Value| {
                j["images"] = json!([{"bufferView": 77, "mimeType": "image/png"}]);
                j["textures"] = json!([{"source": 0}]);
            }),
        ),
        ("scene", Box::new(|j: &mut Value| j["scene"] = json!(77))),
        (
            "animation sampler input",
            Box::new(|j: &mut Value| {
                j["animations"] = json!([{"samplers": [{"input": 77, "output": 0}], "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}]}]);
            }),
        ),
        (
            "animation channel node",
            Box::new(|j: &mut Value| {
                j["animations"] = json!([{"samplers": [{"input": 0, "output": 0}], "channels": [{"sampler": 0, "target": {"node": 77, "path": "translation"}}]}]);
            }),
        ),
    ];
    for (what, edit) in &cases {
        let (mut json, bin) = plain();
        edit(&mut json);
        refused(glb(json, bin), what);
    }
}

#[test]
fn a_node_cycle_and_a_shared_child_do_not_hang() {
    let (mut json, bin) = plain();
    json["nodes"] = json!([{"mesh": 0, "children": [1]}, {"children": [0]}]);
    refused(glb(json, bin), "cycle");
    let (mut json, bin) = plain();
    json["nodes"] = json!([{"children": [2]}, {"children": [2]}, {"mesh": 0}]);
    json["scenes"] = json!([{"nodes": [0, 1]}]);
    // A node with two parents is not glTF; refused or shown once — no hang.
    let _ = open(glb(json, bin));
}

#[test]
fn a_deep_node_chain_opens_without_overflowing_the_stack() {
    let (mut json, bin) = plain();
    let depth = 150_000;
    let mut nodes: Vec<Value> = (0..depth - 1)
        .map(|i| json!({"children": [i + 1]}))
        .collect();
    nodes.push(json!({"mesh": 0}));
    json["nodes"] = Value::Array(nodes);
    let doc = open(glb(json, bin)).unwrap();
    assert_eq!(doc.nodes().len(), depth);
}

#[test]
fn deep_json_nesting_is_refused_not_overflowed() {
    let (json, bin) = plain();
    let mut text = serde_json::to_string(&json).unwrap();
    let deep = format!("{}1{}", "[".repeat(100_000), "]".repeat(100_000));
    text.insert_str(text.len() - 1, &format!(",\"extras\":{deep}"));
    // Build the GLB by hand around the raw (too deep) JSON text.
    let mut bin = bin;
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let mut raw = text.into_bytes();
    while !raw.len().is_multiple_of(4) {
        raw.push(b' ');
    }
    let mut out = Vec::new();
    for word in [
        0x46546c67u32,
        2,
        (28 + raw.len() + bin.len()) as u32,
        raw.len() as u32,
        0x4e4f534a,
    ] {
        out.extend(word.to_le_bytes());
    }
    out.extend(raw);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004e4942u32.to_le_bytes());
    out.extend(bin);
    refused(out, "deep JSON");
}

#[test]
fn non_finite_positions_and_matrices_do_not_panic() {
    let (json, bin) = triangle(
        [[f32::NAN, 0., 0.], [f32::INFINITY, 0., 0.], [0., 1., 0.]],
        [0, 1, 2],
    );
    let _ = open(glb(json, bin)).map_err(|e| assert_ne!(e, "PANIC"));
    let (mut json, bin) = plain();
    json["nodes"][0]["scale"] = json!([0, 0, 0]);
    let _ = open(glb(json, bin)).map_err(|e| assert_ne!(e, "PANIC"));
}

#[test]
fn an_image_claiming_huge_dimensions_is_refused_without_allocating() {
    // A PNG whose header says 60000 × 60000 (a decompression bomb's shape).
    let mut png = Vec::new();
    png.extend([0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::new();
    ihdr.extend(60_000u32.to_be_bytes());
    ihdr.extend(60_000u32.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    png.extend((ihdr.len() as u32).to_be_bytes());
    png.extend(b"IHDR");
    png.extend(&ihdr);
    let crc = crc32(&[b"IHDR".as_slice(), &ihdr].concat());
    png.extend(crc.to_be_bytes());
    png.extend(0u32.to_be_bytes());
    png.extend(b"IEND");
    png.extend(crc32(b"IEND").to_be_bytes());
    let (mut json, mut bin) = plain();
    let offset = bin.len();
    bin.extend(&png);
    json["bufferViews"]
        .as_array_mut()
        .unwrap()
        .push(json!({"buffer": 0, "byteOffset": offset, "byteLength": png.len()}));
    json["images"] = json!([{"bufferView": 2, "mimeType": "image/png"}]);
    json["textures"] = json!([{"source": 0}]);
    json["materials"] = json!([{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}]);
    json["meshes"][0]["primitives"][0]["material"] = json!(0);
    // Refused, or opened without that texture — never a 14 GB allocation.
    match open(glb(json, bin)) {
        Ok(doc) => assert_eq!(doc.texture_stats().images, 0),
        Err(e) => assert_ne!(e, "PANIC"),
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[test]
fn broken_skins_animations_and_morphs_are_refused_without_panic() {
    let cases: Vec<(&str, EditWithBin)> = vec![
        (
            "skin joint out of range",
            Box::new(|j: &mut Value, _: &mut Vec<u8>| {
                j["skins"] = json!([{"joints": [42]}]);
                j["nodes"][0]["skin"] = json!(0);
            }),
        ),
        (
            "channel to a missing node",
            Box::new(|j: &mut Value, b: &mut Vec<u8>| {
                let at = b.len();
                for v in [0f32, 1.] {
                    b.extend(v.to_le_bytes());
                }
                for v in [0f32, 0., 0., 1., 0., 0.] {
                    b.extend(v.to_le_bytes());
                }
                j["bufferViews"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"buffer": 0, "byteOffset": at, "byteLength": 8}));
                j["bufferViews"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"buffer": 0, "byteOffset": at + 8, "byteLength": 24}));
                j["accessors"].as_array_mut().unwrap().push(json!({"bufferView": 2, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]}));
                j["accessors"].as_array_mut().unwrap().push(
                    json!({"bufferView": 3, "componentType": 5126, "count": 2, "type": "VEC3"}),
                );
                j["animations"] = json!([{"samplers": [{"input": 2, "output": 3}], "channels": [{"sampler": 0, "target": {"node": 9, "path": "translation"}}]}]);
            }),
        ),
        (
            "times not increasing",
            Box::new(|j: &mut Value, b: &mut Vec<u8>| {
                let at = b.len();
                for v in [1f32, 0.] {
                    b.extend(v.to_le_bytes());
                }
                for v in [0f32, 0., 0., 1., 0., 0.] {
                    b.extend(v.to_le_bytes());
                }
                j["bufferViews"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"buffer": 0, "byteOffset": at, "byteLength": 8}));
                j["bufferViews"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"buffer": 0, "byteOffset": at + 8, "byteLength": 24}));
                j["accessors"].as_array_mut().unwrap().push(json!({"bufferView": 2, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]}));
                j["accessors"].as_array_mut().unwrap().push(
                    json!({"bufferView": 3, "componentType": 5126, "count": 2, "type": "VEC3"}),
                );
                j["animations"] = json!([{"samplers": [{"input": 2, "output": 3}], "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}]}]);
            }),
        ),
        (
            "morph target of another length",
            Box::new(|j: &mut Value, b: &mut Vec<u8>| {
                let at = b.len();
                for v in [0f32; 6] {
                    b.extend(v.to_le_bytes());
                }
                j["bufferViews"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"buffer": 0, "byteOffset": at, "byteLength": 24}));
                j["accessors"].as_array_mut().unwrap().push(json!({"bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC3", "min": [0,0,0], "max": [0,0,0]}));
                j["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION": 2}]);
            }),
        ),
    ];
    for (what, edit) in &cases {
        let (mut json, mut bin) = plain();
        edit(&mut json, &mut bin);
        refused(glb(json, bin), what);
    }
}
