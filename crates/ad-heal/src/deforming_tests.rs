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
    // Only the triangle repairs are open on this model.
    assert!(RepairKind::DuplicateTriangles.allowed_on(d));
    assert!(RepairKind::DegenerateTriangles.allowed_on(d));
    for kind in [
        RepairKind::UnusedVertices,
        RepairKind::DuplicateVertices,
        RepairKind::MissingNormals,
        RepairKind::ZeroNormals,
    ] {
        assert!(!kind.allowed_on(d), "{kind:?} stays closed");
    }
    let original = d.primitives()[0].indices.clone();
    let positions = d.primitives()[0].positions.as_ptr();
    let influences = d.rig().unwrap().influences(MeshId(0)).unwrap().as_ptr();
    let tag = d.tag();
    let duplicates = plan_duplicates(d, tag, MeshId(0), Default::default(), &c).unwrap();
    assert_eq!(duplicates.removed_triangles(), [2]);
    s.commit(duplicates.prepare(&s, Default::default(), &c).unwrap(), &c)
        .unwrap();
    let tag = s.document().tag();
    let degenerate = plan_degenerate(s.document(), tag, MeshId(0), Default::default(), &c).unwrap();
    assert_eq!(degenerate.removed_triangles(), [2]);
    s.commit(degenerate.prepare(&s, Default::default(), &c).unwrap(), &c)
        .unwrap();
    let d = s.document();
    assert_eq!(d.primitives()[0].indices, [0, 1, 2, 1, 3, 2]);
    assert_eq!(d.primitives()[0].positions.as_ptr(), positions);
    assert_eq!(
        d.rig().unwrap().influences(MeshId(0)).unwrap().as_ptr(),
        influences
    );
    assert_eq!(count(d, ad_analysis::Code::DuplicateTriangle), 0);
    assert_eq!(count(d, ad_analysis::Code::ZeroArea), 0);
    // Saved through the rig export and read back: the new triangle list,
    // the same skin, clip and target.
    let saved =
        ad_formats::prepare_glb(d, d.tag(), Default::default(), Default::default(), &c).unwrap();
    assert!(saved.bytes().len() > source.len());
    let back = open(saved.bytes().clone());
    assert_eq!(back.primitives()[0].indices, [0, 1, 2, 1, 3, 2]);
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
    assert_eq!(pose.indices.len(), 6);
    // Undo both: the file's triangles, saved byte for byte.
    s.undo(s.document().tag(), &c).unwrap();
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
fn a_deforming_model_still_refuses_vertex_edits() {
    let c = Cancellation::default();
    let d = open(Arc::from(SOURCE));
    let limits = ImportLimits::default();
    // Normals and vertex remaps change vertex streams: closed until
    // ADR-0070 §3b/§3c, with the read-only message.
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
