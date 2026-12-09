//! ADR-0070 3d: placement and object edits on deforming models.
//! - Deforming_Objects: the influence-graph traps (see the generator);
//! - Deforming_Normals: a skinned, morphing model whose roots are not
//!   animated in TRS (placement allowed).
use super::*;
use ad_document::{NodeOp, Placement};
use glam::Mat4;

const OBJECTS: &[u8] = include_bytes!("../../../tests/fixtures/Deforming_Objects.glb");
const NORMALS: &[u8] = include_bytes!("../../../tests/fixtures/Deforming_Normals.glb");

fn open(bytes: &[u8]) -> AssetDocument {
    import_glb(
        Arc::from(bytes),
        "objects".into(),
        DocumentId(9),
        ImportLimits::default(),
        &Cancellation::default(),
    )
    .unwrap()
}

/// The candidate is saved and read back (as the desktop does before
/// «Применить»), then applied; returns the Undo record.
fn apply(
    doc: &mut AssetDocument,
    plan: ad_document::PreparedRemoval,
) -> ad_document::IndexExchange {
    let cancel = Cancellation::default();
    {
        let candidate = plan.candidate(doc, &cancel).unwrap();
        let view = doc.candidate_view(candidate, &cancel).unwrap();
        preflight_changed_export(
            &view,
            ExportLimits::default(),
            ImportLimits::default(),
            &cancel,
        )
        .unwrap();
    }
    doc.apply_triangle_removal(plan, ImportLimits::default(), &cancel)
        .unwrap()
        .change
        .unwrap()
}

fn undo(doc: &mut AssetDocument, mut change: ad_document::IndexExchange) {
    doc.exchange_indices(
        doc.tag(),
        &mut change,
        ImportLimits::default(),
        &Cancellation::default(),
    )
    .unwrap();
}

fn save(doc: &AssetDocument) -> AssetDocument {
    let cancel = Cancellation::default();
    let saved = prepare_glb(
        doc,
        doc.tag(),
        ExportLimits::default(),
        ImportLimits::default(),
        &cancel,
    )
    .unwrap();
    let back = open(saved.bytes());
    compare_reimported(doc, &back, &cancel).unwrap();
    back
}

/// World matrices at rest and at three times of the first clip.
fn poses(doc: &AssetDocument) -> Vec<Vec<Option<[[f32; 4]; 4]>>> {
    let cancel = Cancellation::default();
    let view = doc.view();
    let mut out = vec![view.node_worlds(None, &cancel).unwrap()];
    for time in [0., 0.4, 1.] {
        out.push(view.node_worlds(Some((0, time, None)), &cancel).unwrap());
    }
    out
}

fn same_worlds(a: &[Vec<Option<[[f32; 4]; 4]>>], b: &[Vec<Option<[[f32; 4]; 4]>>], m: Mat4) {
    for (a, b) in a.iter().zip(b) {
        for (node, (a, b)) in a.iter().zip(b).enumerate() {
            match (a, b) {
                (Some(a), Some(b)) => {
                    let expected = m * Mat4::from_cols_array_2d(a);
                    assert!(
                        expected.abs_diff_eq(Mat4::from_cols_array_2d(b), 1e-4),
                        "node {node}: {expected} vs {b:?}"
                    );
                }
                (None, None) => {}
                _ => panic!("node {node}: shown on one side only"),
            }
        }
    }
}

fn moved(doc: &AssetDocument, node: usize, by: [f32; 3]) -> NodeOp {
    let local = Mat4::from_cols_array_2d(&doc.node_edits().local(doc, NodeId(node)));
    NodeOp::Local(
        NodeId(node),
        (Mat4::from_translation(by.into()) * local).to_cols_array_2d(),
    )
}

#[test]
fn the_influence_graph_is_protected_and_refusals_change_nothing() {
    let cancel = Cancellation::default();
    let doc = open(OBJECTS);
    assert!(doc.is_read_only());
    // Rig (ancestor), Hip, Tip (joints), Skinned (skinned mesh), Spinner
    // (translation channel), Blink (weights channel); Twin, Holder, Prop free.
    assert_eq!(
        doc.protected_nodes(),
        [true, true, true, true, true, true, false, false, false]
    );
    // Spinner is a root a clip moves: the placement would be overwritten.
    assert!(!doc.can_place());
    let tag = doc.tag();
    let placed = Placement::IDENTITY.then([0.; 3], 2., [1., 0., 0.]);
    let refused = doc.prepare_placement(tag, placed, &cancel).err().unwrap();
    assert!(refused.to_string().contains("анимирован"), "{refused}");
    // The same placement is a no-op, not a refusal.
    assert!(doc.prepare_placement(tag, doc.placement(), &cancel).is_ok());
    for node in 0..6 {
        for op in [
            moved(&doc, node, [0., 1., 0.]),
            NodeOp::Detach(NodeId(node)),
        ] {
            assert!(
                doc.prepare_node_op(tag, op.clone(), &cancel).is_err(),
                "{op:?}"
            );
        }
    }
    // One protected node spoils a group.
    let group = NodeOp::Many(Arc::from([
        moved(&doc, 6, [1., 0., 0.]),
        moved(&doc, 0, [1., 0., 0.]),
    ]));
    assert!(doc.prepare_node_op(tag, group, &cancel).is_err());
    assert_eq!(doc.tag(), tag);
    assert!(doc.node_edits().is_empty());
}

#[test]
fn free_objects_move_save_read_back_and_undo() {
    let mut doc = open(OBJECTS);
    let before = poses(&doc);
    let source = doc.source().clone();
    // Twin shares Blink's morph mesh (the mesh resource is unchanged);
    // Prop is a child of Holder; both in one Undo step.
    let op = NodeOp::Many(Arc::from([
        moved(&doc, 6, [0., 0., 2.]),
        moved(&doc, 8, [0., 1., 0.]),
    ]));
    let plan = doc
        .prepare_node_op(doc.tag(), op, &Cancellation::default())
        .unwrap();
    let change = apply(&mut doc, plan);
    let after = poses(&doc);
    // Protected nodes keep their worlds at every pose; the moved ones moved.
    for (a, b) in before.iter().zip(&after) {
        for node in [0, 1, 2, 3, 4, 5, 7] {
            assert_eq!(a[node], b[node], "node {node}");
        }
        let lift = |m: Option<[[f32; 4]; 4]>| Mat4::from_cols_array_2d(&m.unwrap()).w_axis;
        assert!((lift(b[6]) - lift(a[6])).abs_diff_eq(glam::Vec4::new(0., 0., 2., 0.), 1e-5));
        assert!((lift(b[8]) - lift(a[8])).abs_diff_eq(glam::Vec4::new(0., 1., 0., 0.), 1e-5));
    }
    // Saved and opened again: same worlds at every pose, clips and skin kept.
    let back = save(&doc);
    same_worlds(&after, &poses(&back), Mat4::IDENTITY);
    assert_eq!(back.animation_clips().len(), 1);
    assert_eq!(
        back.rig().unwrap().skins[0].joints,
        doc.rig().unwrap().skins[0].joints
    );
    // Undo: the file's state; an unchanged model saves as the source bytes.
    undo(&mut doc, change);
    assert!(doc.node_edits().is_empty());
    same_worlds(&before, &poses(&doc), Mat4::IDENTITY);
    let saved = prepare_glb(
        &doc,
        doc.tag(),
        ExportLimits::default(),
        ImportLimits::default(),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(saved.bytes()[..], source[..]);
}

#[test]
fn a_free_root_leaves_the_scene_but_a_link_of_another_scene_stays() {
    let cancel = Cancellation::default();
    let mut doc = open(OBJECTS);
    // Prop's link to Holder is shared with the second scene: refused before
    // «Применить», with the reason.
    let plan = doc
        .prepare_node_op(doc.tag(), NodeOp::Detach(NodeId(8)), &cancel)
        .unwrap();
    {
        let candidate = plan.candidate(&doc, &cancel).unwrap();
        let view = doc.candidate_view(candidate, &cancel).unwrap();
        let refused = preflight_changed_export(
            &view,
            ExportLimits::default(),
            ImportLimits::default(),
            &cancel,
        )
        .err()
        .unwrap();
        assert!(refused.to_string().contains("scene"), "{refused}");
    }
    drop(plan);
    // Holder is unlinked from the open scene only.
    let plan = doc
        .prepare_node_op(doc.tag(), NodeOp::Detach(NodeId(7)), &cancel)
        .unwrap();
    let change = apply(&mut doc, plan);
    let back = save(&doc);
    assert_eq!(back.roots(), doc.scene_roots());
    assert!(!back.roots().contains(&NodeId(7)));
    undo(&mut doc, change);
    assert!(doc.scene_roots().contains(&NodeId(7)));
}

#[test]
fn placement_moves_every_pose_by_the_same_matrix_and_reads_back() {
    let cancel = Cancellation::default();
    let mut doc = open(NORMALS);
    assert!(doc.is_read_only() && doc.can_place());
    let before = poses(&doc);
    let placement = Placement::IDENTITY.transformed(
        [0.5, 0., 0.],
        1.5,
        glam::Quat::from_rotation_y(0.6).to_array(),
        [2., 1., -3.],
    );
    let plan = doc
        .prepare_placement(doc.tag(), placement, &cancel)
        .unwrap();
    let change = apply(&mut doc, plan);
    // P'(t) = M·P(t) for every node at rest and at every sampled time.
    let after = poses(&doc);
    same_worlds(&before, &after, placement.matrix());
    // The file: the placement is written into the roots; the read-back
    // model has the identity placement and the same worlds.
    let back = save(&doc);
    assert!(back.placement().is_identity());
    same_worlds(&after, &poses(&back), Mat4::IDENTITY);
    undo(&mut doc, change);
    same_worlds(&before, &poses(&doc), Mat4::IDENTITY);
}

#[test]
fn a_placed_joint_root_keeps_its_edited_rest_pose() {
    let cancel = Cancellation::default();
    let mut doc = open(NORMALS);
    // Root is a joint and a scene root: a new rest position, then a
    // placement on top; the file gets the placed rest pose.
    let edit = ad_document::JointEdit::Rest {
        node: NodeId(0),
        translation: [0.25, -0.5, 0.],
        hold: false,
    };
    let plan = doc.prepare_joint_edit(doc.tag(), &edit, &cancel).unwrap();
    doc.apply_triangle_removal(plan, ImportLimits::default(), &cancel)
        .unwrap();
    let before = poses(&doc);
    let placement = Placement::IDENTITY.then([0.; 3], 0.5, [0., 2., 0.]);
    let plan = doc
        .prepare_placement(doc.tag(), placement, &cancel)
        .unwrap();
    apply(&mut doc, plan);
    let after = poses(&doc);
    same_worlds(&before, &after, placement.matrix());
    same_worlds(&after, &poses(&save(&doc)), Mat4::IDENTITY);
}
