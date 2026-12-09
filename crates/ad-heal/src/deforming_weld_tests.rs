//! ADR-0070 §3b / §5.2: vertex repairs (G003, G012) on a skinned, animated,
//! two-target primitive (`Deforming_Weld.glb`, see its generator). The
//! influences and every target delta move with the vertices; the second
//! mesh that shares accessors keeps its file bytes; poses of both skinned
//! instances stay; Undo / Redo restore everything; RIG-06 maps the file's
//! influences through the vertex map and refuses when merged vertices had
//! different influences in the file.
use super::*;
use ad_commands::{HistoryLimits, Session};
use ad_document::{Cancellation, DocumentId, ImportLimits, JointEdit, MeshId, NodeId};
use std::sync::Arc;

const SOURCE: &[u8] = include_bytes!("../../../tests/fixtures/Deforming_Weld.glb");

fn open(bytes: Arc<[u8]>) -> AssetDocument {
    ad_formats::import_glb(
        bytes,
        "Deforming_Weld.glb".into(),
        DocumentId(11),
        ImportLimits::default(),
        &Cancellation::default(),
    )
    .unwrap()
}

fn count(document: &AssetDocument, mesh: usize, code: ad_analysis::Code) -> usize {
    let report =
        ad_analysis::analyze(document, Default::default(), &Cancellation::default()).unwrap();
    assert!(report.is_complete());
    report
        .findings
        .iter()
        .filter(|f| f.mesh == MeshId(mesh) && f.code == code)
        .map(|f| f.count)
        .sum()
}

/// Every drawn triangle corner of the scene at clip time `t` (bit patterns):
/// the same model must give the same corners whatever its vertex set.
fn corners(document: &AssetDocument, t: f32) -> Vec<[u32; 3]> {
    let scene = document
        .animated_snapshot(0, t, ImportLimits::default(), &Cancellation::default())
        .unwrap();
    scene
        .indices
        .iter()
        .map(|&i| scene.positions[i as usize].map(f32::to_bits))
        .collect()
}

fn commit(s: &mut Session, plan: DuplicatePlan) {
    let c = Cancellation::default();
    let command = plan.prepare(s, Default::default(), &c).unwrap();
    s.commit(command, &c).unwrap();
}

fn joint_edit(s: &mut Session, edit: JointEdit) -> AssetResult<()> {
    let c = Cancellation::default();
    let tag = s.document().tag();
    let command = s.prepare_joint_edit(tag, &edit, &c)?;
    s.commit(command, &c).map(|_| ())
}

#[test]
fn vertex_repairs_move_influences_and_targets_and_save() {
    let c = Cancellation::default();
    let source: Arc<[u8]> = Arc::from(SOURCE);
    let mut s = Session::new(
        open(source.clone()),
        HistoryLimits::default(),
        ImportLimits::default(),
    )
    .unwrap();
    let d = s.document();
    assert!(d.is_read_only());
    assert!(RepairKind::UnusedVertices.allowed_on(d));
    assert!(RepairKind::DuplicateVertices.allowed_on(d));
    // v8 is unused; only v4 is an exact twin (v5 seam, v6 weights, v7
    // delta all differ from their look-alikes).
    assert_eq!(count(d, 0, ad_analysis::Code::UnusedVertex), 1);
    assert_eq!(count(d, 0, ad_analysis::Code::DuplicateVertex), 1);
    let before = [corners(d, 0.), corners(d, 0.5), corners(d, 1.)];
    let original = d.primitives()[0].indices.clone();
    let shared = d.primitives()[1].positions.clone();

    // G003, then G012.
    let tag = s.document().tag();
    let unused = plan_unused(s.document(), tag, MeshId(0), Default::default(), &c).unwrap();
    commit(&mut s, unused);
    let tag = s.document().tag();
    let weld = plan_vertex_merge(s.document(), tag, MeshId(0), Default::default(), &c).unwrap();
    assert_eq!(weld.removed_vertices(), [4]);
    commit(&mut s, weld);
    let d = s.document();
    let view = d.view();
    assert_eq!(d.primitives()[0].positions.len(), 7);
    assert_eq!(view.influences(MeshId(0)).unwrap().len(), 7);
    let morph = view.morph(MeshId(0)).unwrap();
    assert!(morph.targets.iter().all(|t| t.positions.len() == 7));
    assert_eq!(morph.targets[0].normals.as_ref().unwrap().len(), 7);
    assert_eq!(view.merged(MeshId(0)), [[4, 1]]);
    assert_eq!(d.source_vertices(MeshId(0)).unwrap(), [0, 1, 2, 3, 5, 6, 7]);
    // Nothing left to repair, and every pose is the same.
    assert_eq!(count(d, 0, ad_analysis::Code::UnusedVertex), 0);
    assert_eq!(count(d, 0, ad_analysis::Code::DuplicateVertex), 0);
    for (t, corners_before) in [0., 0.5, 1.].into_iter().zip(&before) {
        assert_eq!(&corners(d, t), corners_before, "pose at t = {t}");
    }

    // Saved through the rig export and read back.
    let saved =
        ad_formats::prepare_glb(d, d.tag(), Default::default(), Default::default(), &c).unwrap();
    let back = open(saved.bytes().clone());
    ad_formats::compare_reimported(d, &back, &c).unwrap();
    assert_eq!(back.primitives()[0].positions.len(), 7);
    assert_eq!(back.primitives()[1].positions, shared, "the shared mesh");
    let back_view = back.view();
    assert_eq!(
        back_view.influences(MeshId(0)),
        view.influences(MeshId(0)),
        "influences read back"
    );
    for (t, corners_before) in [0., 0.5, 1.].into_iter().zip(&before) {
        assert_eq!(&corners(&back, t), corners_before, "saved pose at t = {t}");
    }

    // RIG-06 after the repairs: the file's influences through the map.
    joint_edit(
        &mut s,
        JointEdit::Rename {
            node: NodeId(0),
            name: "Root renamed".into(),
        },
    )
    .unwrap();
    joint_edit(&mut s, JointEdit::Reset).unwrap();
    let d = s.document();
    assert_eq!(d.view().influences(MeshId(0)).unwrap().len(), 7);
    assert_eq!(&corners(d, 0.5), &before[1]);
    ad_formats::prepare_glb(d, d.tag(), Default::default(), Default::default(), &c).unwrap();

    // Undo everything: the file's primitive, saved byte for byte.
    while s.can_undo() {
        s.undo(s.document().tag(), &c).unwrap();
    }
    let d = s.document();
    assert_eq!(d.primitives()[0].indices, original);
    assert_eq!(d.view().influences(MeshId(0)).unwrap().len(), 9);
    assert!(d.view().merged(MeshId(0)).is_empty());
    let undone =
        ad_formats::prepare_glb(d, d.tag(), Default::default(), Default::default(), &c).unwrap();
    assert!(Arc::ptr_eq(undone.bytes(), &source));
    // Redo the two repairs.
    s.redo(s.document().tag(), &c).unwrap();
    s.redo(s.document().tag(), &c).unwrap();
    assert_eq!(s.document().primitives()[0].positions.len(), 7);
}

/// Deleting the joint Tip (RIG-04) makes v6's influence equal to v3's; the
/// weld merges them (their other bytes are equal; JOINTS/WEIGHTS are written
/// from the edited values). The file had different influences for them, so
/// RIG-06 is refused with its reason and nothing changes.
#[test]
fn a_reset_is_refused_when_merged_vertices_had_other_file_influences() {
    let c = Cancellation::default();
    let mut s = Session::new(
        open(Arc::from(SOURCE)),
        HistoryLimits::default(),
        ImportLimits::default(),
    )
    .unwrap();
    joint_edit(&mut s, JointEdit::Delete { node: NodeId(1) }).unwrap();
    let tag = s.document().tag();
    let weld = plan_vertex_merge(s.document(), tag, MeshId(0), Default::default(), &c).unwrap();
    assert!(
        weld.removed_vertices().contains(&6),
        "{:?}",
        weld.removed_vertices()
    );
    commit(&mut s, weld);
    let d = s.document();
    assert!(d.view().merged(MeshId(0)).contains(&[6, 3]));
    // The edited influences are written from the values; the copy reads back.
    let saved =
        ad_formats::prepare_glb(d, d.tag(), Default::default(), Default::default(), &c).unwrap();
    ad_formats::compare_reimported(d, &open(saved.bytes().clone()), &c).unwrap();
    let revision = s.document().revision();
    let error = joint_edit(&mut s, JointEdit::Reset).expect_err("refused");
    assert!(
        error.message.contains("слитые вершины"),
        "{}",
        error.message
    );
    assert_eq!(s.document().revision(), revision);
}

/// The weld candidate passes the export check before «Применить» (the same
/// proof as saving: written, read back, compared through the view).
#[test]
fn the_weld_candidate_passes_the_export_preflight() {
    let c = Cancellation::default();
    let d = open(Arc::from(SOURCE));
    // The weld plan of the untouched file is fine; the export preflight of
    // its candidate passes.
    let weld = plan_vertex_merge(&d, d.tag(), MeshId(0), Default::default(), &c).unwrap();
    let s = Session::new(d, HistoryLimits::default(), ImportLimits::default()).unwrap();
    let command = weld.prepare(&s, Default::default(), &c).unwrap();
    let candidate = command.candidate(s.document(), &c).unwrap();
    let view = s.document().candidate_view(candidate, &c).unwrap();
    ad_formats::preflight_changed_export(&view, Default::default(), Default::default(), &c)
        .unwrap();
}
