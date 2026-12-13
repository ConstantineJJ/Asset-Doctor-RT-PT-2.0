//! ADR-0070 §3a: triangle repairs on a model with a skin, a clip and a morph
//! target (`Deforming_Heal.glb`): T2 repeats T0 (G002), T3 lies on a line
//! (G001). Vertex streams, influences, clips and targets stay the file's.
use super::*;
use ad_commands::{HistoryLimits, Session};
use ad_document::{Cancellation, DocumentId, ImportLimits, MeshId};
use std::sync::Arc;

const SOURCE: &[u8] = include_bytes!("../../../tests/fixtures/Deforming_Heal.glb");

fn open(bytes: Arc<[u8]>) -> AssetDocument {
    ad_formats::import_glb(
        bytes,
        "Deforming_Heal.glb".into(),
        DocumentId(9),
        ImportLimits::default(),
        &Cancellation::default(),
    )
    .unwrap()
}

fn count(document: &AssetDocument, code: ad_analysis::Code) -> usize {
    let report =
        ad_analysis::analyze(document, Default::default(), &Cancellation::default()).unwrap();
    assert!(report.is_complete());
    report
        .findings
        .iter()
        .filter(|f| f.mesh == MeshId(0) && f.code == code)
        .map(|f| f.count)
        .sum()
}

#[test]
fn triangle_repairs_on_a_deforming_model_keep_skin_clips_and_morphs() {
    let c = Cancellation::default();
    let source: Arc<[u8]> = Arc::from(SOURCE);
    let mut s = Session::new(
        open(source.clone()),
        HistoryLimits::default(),
        ImportLimits::default(),
    )
    .unwrap();
    let d = s.document();
    assert!(d.is_read_only() && d.rig().is_some() && d.morphs().is_some());
    assert_eq!(d.animation_clips().len(), 1);
    assert_eq!(count(d, ad_analysis::Code::DuplicateTriangle), 1);
    assert_eq!(count(d, ad_analysis::Code::ZeroArea), 1);
    // Triangle (3a), vertex (3b) and normals (3c) repairs are open on this
    // model; each planner refuses what its contract cannot carry.
    for kind in [
        RepairKind::DuplicateTriangles,
        RepairKind::DegenerateTriangles,
        RepairKind::UnusedVertices,
        RepairKind::DuplicateVertices,
        RepairKind::MissingNormals,
        RepairKind::ZeroNormals,
    ] {
        assert!(kind.allowed_on(d), "{kind:?} is open");
    }
    let original = d.primitives()[0].indices.clone();
    let positions = d.primitives()[0].positions.as_ptr();
    let influences = d.rig().unwrap().influences(MeshId(0)).unwrap().as_ptr();
    let tag = d.tag();
    let duplicates = plan_duplicates(d, tag, MeshId(0), Default::default(), &c).unwrap();
    assert_eq!(duplicates.removed_triangles(), [2]);
    s.commit(duplicates.prepare(&s, Default::default(), &c).unwrap(), &c)
        .unwrap();
    // ADR-0071 (R6): T3 (0,1,4) is on a line only at rest — the clip opens
    // it (area ≈ 0.5 at t = 1). G001 still reports it; the repair refuses
    // with the reason and changes nothing.
    let tag = s.document().tag();
    assert!(deforms(s.document(), MeshId(0)));
    let refused = plan_degenerate(s.document(), tag, MeshId(0), Default::default(), &c);
    assert!(matches!(&refused, Err(e) if e.code == ErrorCode::Unsupported));
    assert_eq!(s.document().tag(), tag);
    let opened = s
        .document()
        .animated_snapshot(0, 1., ImportLimits::default(), &c)
        .unwrap();
    // T3 is the last face of the posed snapshot.
    let face = &opened.indices[6..9];
    let corner = |k: usize| opened.positions[face[k] as usize];
    let (a, b, p) = (corner(0), corner(1), corner(2));
    let (u, v) = (
        [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
        [p[0] - a[0], p[1] - a[1], p[2] - a[2]],
    );
    let cross = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let area = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt() / 2.;
    assert!(area > 0.25, "T3 opens in the clip: area {area}");
    let d = s.document();
    assert_eq!(d.primitives()[0].indices, [0, 1, 2, 1, 3, 2, 0, 1, 4]);
    assert_eq!(d.primitives()[0].positions.as_ptr(), positions);
    assert_eq!(
        d.rig().unwrap().influences(MeshId(0)).unwrap().as_ptr(),
        influences
    );
    assert_eq!(count(d, ad_analysis::Code::DuplicateTriangle), 0);
    assert_eq!(count(d, ad_analysis::Code::ZeroArea), 1);
    // Saved through the rig export and read back: the new triangle list,
    // the same skin, clip and target.
    let saved =
        ad_formats::prepare_glb(d, d.tag(), Default::default(), Default::default(), &c).unwrap();
    assert!(saved.bytes().len() > source.len());
    let back = open(saved.bytes().clone());
    assert_eq!(back.primitives()[0].indices, [0, 1, 2, 1, 3, 2, 0, 1, 4]);
    assert_eq!(back.primitives()[0].positions, d.primitives()[0].positions);
    assert_eq!(
        back.rig().unwrap().influences(MeshId(0)),
        d.rig().unwrap().influences(MeshId(0))
    );
    assert_eq!(back.animation_clips().len(), 1);
    let morph = back.morphs().unwrap().primitive(MeshId(0)).unwrap();
    assert_eq!(morph.targets[0].positions[3], [0., 0., 1.]);
    ad_formats::compare_reimported(d, &back, &c).unwrap();
    // The clip still poses the edited model (the target lifts v3).
    let pose = d
        .animated_snapshot(0, 1., ImportLimits::default(), &c)
        .unwrap();
    assert_eq!(pose.indices.len(), 9);
    // Undo: the file's triangles, saved byte for byte.
    s.undo(s.document().tag(), &c).unwrap();
    assert_eq!(s.document().primitives()[0].indices, original);
    let undone = ad_formats::prepare_glb(
        s.document(),
        s.document().tag(),
        Default::default(),
        Default::default(),
        &c,
    )
    .unwrap();
    assert!(Arc::ptr_eq(undone.bytes(), &source));
}

#[test]
fn normals_without_target_deltas_are_refused_on_a_morphing_part() {
    let c = Cancellation::default();
    let d = open(Arc::from(SOURCE));
    let limits = ImportLimits::default();
    // ADR-0070 3c: a primitive with morph targets gets its normals only
    // together with the targets' NORMAL deltas (the planner computes them).
    let normals = vec![[0., 0., 1.]; 5];
    let error = d
        .prepare_normals(d.tag(), MeshId(0), normals, false, limits, &c)
        .err()
        .expect("normals refused");
    assert_eq!(error.code, ad_document::ErrorCode::Unsupported);
    assert!(d.require_editable().is_err());
    // Removing triangles is prepared.
    assert!(
        d.prepare_triangle_removal(d.tag(), MeshId(0), &[2], limits, &c)
            .is_ok()
    );
}

/// `Deforming_Heal.glb` with T3 turned into (1,1,4): a face that repeats an
/// index, zero area in every pose. The index accessor is patched in place.
fn repeated_face_source() -> Arc<[u8]> {
    let old: Vec<u8> = [0u16, 1, 2, 1, 3, 2, 0, 1, 2, 0, 1, 4]
        .iter()
        .flat_map(|i| i.to_le_bytes())
        .collect();
    let at = SOURCE
        .windows(old.len())
        .position(|w| w == old)
        .expect("fixture index accessor");
    let mut bytes = SOURCE.to_vec();
    bytes[at + 18..at + 20].copy_from_slice(&1u16.to_le_bytes());
    Arc::from(bytes)
}

#[test]
fn a_repeated_index_face_is_still_removed_on_a_deforming_model() {
    // ADR-0071 (R6): the safe case — G001 removes (1,1,4), keeps the rest;
    // the independent postcheck, the rig export and Undo agree.
    let c = Cancellation::default();
    let source = repeated_face_source();
    let mut s = Session::new(
        open(source.clone()),
        HistoryLimits::default(),
        ImportLimits::default(),
    )
    .unwrap();
    let d = s.document();
    assert!(deforms(d, MeshId(0)));
    assert_eq!(d.primitives()[0].indices[9..], [1, 1, 4]);
    let tag = d.tag();
    let plan = plan_degenerate(d, tag, MeshId(0), Default::default(), &c).unwrap();
    assert_eq!(plan.removed_triangles(), [3]);
    s.commit(plan.prepare(&s, Default::default(), &c).unwrap(), &c)
        .unwrap();
    let d = s.document();
    assert_eq!(d.primitives()[0].indices, [0, 1, 2, 1, 3, 2, 0, 1, 2]);
    assert_eq!(count(d, ad_analysis::Code::ZeroArea), 0);
    let saved =
        ad_formats::prepare_glb(d, d.tag(), Default::default(), Default::default(), &c).unwrap();
    let back = open(saved.bytes().clone());
    assert_eq!(back.primitives()[0].indices, [0, 1, 2, 1, 3, 2, 0, 1, 2]);
    ad_formats::compare_reimported(d, &back, &c).unwrap();
    s.undo(s.document().tag(), &c).unwrap();
    let undone = ad_formats::prepare_glb(
        s.document(),
        s.document().tag(),
        Default::default(),
        Default::default(),
        &c,
    )
    .unwrap();
    assert!(Arc::ptr_eq(undone.bytes(), &source));
}

#[test]
fn a_plan_for_a_rest_line_face_on_a_deforming_model_fails_the_postcheck() {
    // ADR-0071 (R6): even a plan built by hand that lists the rest-pose line
    // face (0,1,4) is caught by the independent check before a command.
    let c = Cancellation::default();
    let d = open(Arc::from(SOURCE));
    let positions = &d.primitives()[0].positions;
    let before = &d.primitives()[0].indices;
    let after = [0, 1, 2, 1, 3, 2, 0, 1, 2];
    let checked = verify::check_degenerate(positions, before, &[3], &after, true, || c.check());
    assert!(matches!(checked, Err(e) if e.code == ErrorCode::VerificationFailed));
}

/// ADR-0077 (F1): `Deforming_Heal.glb` with its morph target's POSITION
/// written as Blender writes it by default — a sparse accessor with no
/// base view, u16 indices of the moved vertices only.
fn sparse_target_source() -> Arc<[u8]> {
    let word = |at: usize| u32::from_le_bytes(SOURCE[at..at + 4].try_into().unwrap()) as usize;
    let json_len = word(12);
    let mut json: serde_json::Value = serde_json::from_slice(&SOURCE[20..20 + json_len]).unwrap();
    let bin_at = 20 + json_len + 8;
    let mut bin = SOURCE[bin_at..bin_at + word(20 + json_len)].to_vec();
    let id = json["meshes"][0]["primitives"][0]["targets"][0]["POSITION"]
        .as_u64()
        .unwrap() as usize;
    let accessor = json["accessors"][id].clone();
    let view = &json["bufferViews"][accessor["bufferView"].as_u64().unwrap() as usize];
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize
        + accessor["byteOffset"].as_u64().unwrap_or(0) as usize;
    let stride = view["byteStride"].as_u64().unwrap_or(12) as usize;
    let count = accessor["count"].as_u64().unwrap() as usize;
    let mut indices = Vec::new();
    let mut values = Vec::new();
    for v in 0..count {
        let element = &bin[start + v * stride..start + v * stride + 12];
        if element.iter().any(|&b| b != 0) {
            indices.extend((v as u16).to_le_bytes());
            values.extend_from_slice(element);
        }
    }
    let moved = indices.len() / 2;
    assert!(
        moved > 0 && moved < count,
        "the fixture target moves some vertices"
    );
    let mut push_view = |bytes: &[u8], bin: &mut Vec<u8>| {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let at = bin.len();
        bin.extend_from_slice(bytes);
        let views = json["bufferViews"].as_array_mut().unwrap();
        views.push(serde_json::json!({"buffer": 0, "byteOffset": at, "byteLength": bytes.len()}));
        views.len() - 1
    };
    let index_view = push_view(&indices, &mut bin);
    let value_view = push_view(&values, &mut bin);
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let sparse = &mut json["accessors"][id];
    let object = sparse.as_object_mut().unwrap();
    object.remove("bufferView");
    object.remove("byteOffset");
    object.insert(
        "sparse".into(),
        serde_json::json!({
            "count": moved,
            "indices": {"bufferView": index_view, "componentType": 5123},
            "values": {"bufferView": value_view}
        }),
    );
    json["buffers"][0]["byteLength"] = serde_json::json!(bin.len());
    let mut text = serde_json::to_vec(&json).unwrap();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let mut out = Vec::new();
    for w in [
        0x46546c67u32,
        2,
        (28 + text.len() + bin.len()) as u32,
        text.len() as u32,
        0x4e4f534a,
    ] {
        out.extend(w.to_le_bytes());
    }
    out.extend(text);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004e4942u32.to_le_bytes());
    out.extend(bin);
    Arc::from(out)
}

/// ADR-0077 (F1): the sparse target reads as the dense one, a triangle
/// repair saves through the rig export (the changed primitive's target is
/// written dense) and reads back equal; unchanged, the file saves as is.
#[test]
fn a_sparse_morph_target_opens_repairs_and_saves_like_a_dense_one() {
    let c = Cancellation::default();
    let dense = open(Arc::from(SOURCE));
    let source = sparse_target_source();
    let sparse = open(source.clone());
    let targets = |d: &AssetDocument| {
        d.morphs().unwrap().primitive(MeshId(0)).unwrap().targets[0]
            .positions
            .clone()
    };
    assert_eq!(targets(&sparse), targets(&dense));
    assert!(
        sparse.notes().iter().any(|n| n.contains("sparse")),
        "{:?}",
        sparse.notes()
    );
    let unchanged = ad_formats::prepare_glb(
        &sparse,
        sparse.tag(),
        Default::default(),
        Default::default(),
        &c,
    )
    .unwrap();
    assert!(Arc::ptr_eq(unchanged.bytes(), &source));
    let mut s = Session::new(sparse, HistoryLimits::default(), ImportLimits::default()).unwrap();
    let tag = s.document().tag();
    let plan = plan_duplicates(s.document(), tag, MeshId(0), Default::default(), &c).unwrap();
    s.commit(plan.prepare(&s, Default::default(), &c).unwrap(), &c)
        .unwrap();
    let d = s.document();
    let saved =
        ad_formats::prepare_glb(d, d.tag(), Default::default(), Default::default(), &c).unwrap();
    let back = open(saved.bytes().clone());
    assert_eq!(back.primitives()[0].indices, [0, 1, 2, 1, 3, 2, 0, 1, 4]);
    assert_eq!(targets(&back), targets(&dense));
    ad_formats::compare_reimported(d, &back, &c).unwrap();
}
