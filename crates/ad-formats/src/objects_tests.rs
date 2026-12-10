//! ADR-0070 3d / ADR-0074: placement and object edits on deforming models.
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
fn motions_follow_the_rig_and_refusals_change_nothing() {
    use ad_document::Motion::{Free, Joint, Keyed, Skinned};
    let cancel = Cancellation::default();
    let doc = open(OBJECTS);
    assert!(doc.is_read_only());
    // ADR-0074: Rig (ancestor) free; Hip, the skeleton's one top joint,
    // moves with its keys; Tip is a joint inside the skeleton; Skinned holds
    // the skinned mesh; Spinner has a translation channel; Blink only morph
    // weights (its transform is free); Twin, Holder, Prop free.
    assert_eq!(
        doc.motions(),
        [Free, Keyed, Joint, Skinned, Keyed, Free, Free, Free, Free]
    );
    assert_eq!(doc.skeleton_root(NodeId(3)), Some(NodeId(1)));
    assert_eq!(doc.skeleton_root(NodeId(6)), None);
    let tag = doc.tag();
    let refusals = [
        (moved(&doc, 2, [0., 1., 0.]), "Rig"),
        (NodeOp::Detach(NodeId(2)), "Rig"),
        (moved(&doc, 3, [0., 1., 0.]), "корень"),
        (NodeOp::Detach(NodeId(1)), "Корень скелета"),
        (
            NodeOp::Many(Arc::from([
                moved(&doc, 4, [1., 0., 0.]),
                NodeOp::Detach(NodeId(6)),
            ])),
            "по очереди",
        ),
    ];
    for (op, reason) in refusals {
        let error = doc.prepare_node_op(tag, op.clone(), &cancel).err();
        assert!(
            error.as_ref().is_some_and(|e| e.message.contains(reason)),
            "{op:?}: {error:?}"
        );
    }
    // A move that stretches one axis cannot be put into the keys exactly.
    let local = Mat4::from_cols_array_2d(&doc.node_edits().local(&doc, NodeId(4)));
    let stretch = NodeOp::Local(
        NodeId(4),
        (local * Mat4::from_scale(glam::Vec3::new(1., 2., 1.))).to_cols_array_2d(),
    );
    let error = doc.prepare_node_op(tag, stretch, &cancel).err().unwrap();
    assert!(error.message.contains("равномерно"), "{error}");
    assert_eq!(doc.tag(), tag);
    assert!(doc.node_edits().is_empty());
}

/// ADR-0074: Spinner (translation channel) moved and turned — every key
/// moves with it: its world at every pose is the move times the old one;
/// the file gets the moved rest pose and keys; Undo gives the source back.
#[test]
fn a_clip_driven_object_moves_with_its_keys() {
    let cancel = Cancellation::default();
    let mut doc = open(OBJECTS);
    let source = doc.source().clone();
    let before = poses(&doc);
    let by = Mat4::from_rotation_translation(
        glam::Quat::from_rotation_y(0.5),
        glam::Vec3::new(0., 1., 0.5),
    ) * Mat4::from_scale(glam::Vec3::splat(1.5));
    let local = Mat4::from_cols_array_2d(&doc.node_edits().local(&doc, NodeId(4)));
    let op = NodeOp::Local(NodeId(4), (by * local).to_cols_array_2d());
    let plan = doc.prepare_node_op(doc.tag(), op, &cancel).unwrap();
    let change = apply(&mut doc, plan);
    let after = poses(&doc);
    for (a, b) in before.iter().zip(&after) {
        for node in [0, 1, 2, 3, 5, 6, 7, 8] {
            assert_eq!(a[node], b[node], "node {node}");
        }
        let expected = by * Mat4::from_cols_array_2d(&a[4].unwrap());
        assert!(
            expected.abs_diff_eq(Mat4::from_cols_array_2d(&b[4].unwrap()), 1e-4),
            "{expected} vs {:?}",
            b[4]
        );
    }
    assert!(
        doc.node_edits().is_empty(),
        "a keyed move is not an object edit"
    );
    let back = save(&doc);
    same_worlds(&after, &poses(&back), Mat4::IDENTITY);
    undo(&mut doc, change);
    same_worlds(&before, &poses(&doc), Mat4::IDENTITY);
    let saved = prepare_glb(
        &doc,
        doc.tag(),
        ExportLimits::default(),
        ImportLimits::default(),
        &cancel,
    )
    .unwrap();
    assert_eq!(saved.bytes()[..], source[..]);
}

/// ADR-0074: the skeleton's root joint moved — the skin follows rigidly
/// (inverse binds stay), at rest and in the clip.
#[test]
fn moving_the_skeleton_root_carries_the_skin() {
    let cancel = Cancellation::default();
    let mut doc = open(OBJECTS);
    let skinned = |doc: &AssetDocument, time: Option<f32>| {
        let snapshot = match time {
            Some(t) => doc.animated_snapshot(0, t, ImportLimits::default(), &cancel),
            None => doc.snapshot(ImportLimits::default(), &cancel),
        }
        .unwrap();
        snapshot.positions[..4].to_vec()
    };
    let before: Vec<_> = [None, Some(0.4), Some(1.)]
        .into_iter()
        .map(|t| skinned(&doc, t))
        .collect();
    let plan = doc
        .prepare_node_op(doc.tag(), moved(&doc, 1, [0., 2., 0.]), &cancel)
        .unwrap();
    apply(&mut doc, plan);
    for (t, old) in [None, Some(0.4), Some(1.)].into_iter().zip(&before) {
        for (a, b) in old.iter().zip(skinned(&doc, t)) {
            let want = [a[0], a[1] + 2., a[2]];
            assert!(
                want.iter().zip(b).all(|(w, g)| (w - g).abs() < 1e-4),
                "{t:?}: {want:?} vs {b:?}"
            );
        }
    }
    let back = save(&doc);
    assert_eq!(
        back.rig().unwrap().skins[0].inverse_bind,
        doc.rig().unwrap().skins[0].inverse_bind
    );
}

/// ADR-0074: a model whose root a clip moves is placed through the keys of
/// all its roots; the placement itself stays.
#[test]
fn an_animated_root_takes_the_placement_into_its_keys() {
    let cancel = Cancellation::default();
    let mut doc = open(OBJECTS);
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
    assert!(doc.placement().is_identity());
    let after = poses(&doc);
    same_worlds(&before, &after, placement.matrix());
    same_worlds(&after, &poses(&save(&doc)), Mat4::IDENTITY);
    undo(&mut doc, change);
    same_worlds(&before, &poses(&doc), Mat4::IDENTITY);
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
    assert!(doc.is_read_only());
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

/// Owner 2026-12-09 (rest moves refused on a Tripo robot): every joint of a
/// skeleton turned through its root (ADR-0074) moves at rest, the inverse
/// binds keep an exact bottom row and the copy reads back. The float case
/// itself is pinned by `joint_edit::a_rebind_keeps_the_bottom_row_exact`.
#[test]
fn rest_moves_under_a_turned_skeleton_save_and_read_back() {
    let cancel = Cancellation::default();
    for source in [NORMALS, OBJECTS] {
        let mut doc = open(source);
        let joints = doc.rig().unwrap().skins[0].joints.clone();
        let root = joints[0];
        // Turn the skeleton root by an odd angle (ADR-0074 keyed move).
        let local = Mat4::from_cols_array_2d(&doc.node_edits().local(&doc, root));
        // Turned and scaled like a centimetre armature.
        // A Tripo robot's root (owner 2026-12-09): nearly a half turn with
        // the axes swapped.
        let turn = Mat4::from_cols_array_2d(&[
            [-0.998_415_1, -0.023_026_835, -0.051_397_163, 0.],
            [-0.051_901_504, 0.021_873_055, 0.998_412_6, 0.],
            [-0.021_866_025, 0.999_495_9, -0.023_033_567, 0.],
            [0., 0., 0., 1.],
        ]);
        let op = NodeOp::Local(root, (turn * local).to_cols_array_2d());
        let plan = doc.prepare_node_op(doc.tag(), op, &cancel).unwrap();
        apply(&mut doc, plan);
        for joint in joints {
            let rest = doc.rest_transform(joint).unwrap();
            let edit = ad_document::JointEdit::Rest {
                node: joint,
                translation: [
                    rest.translation[0] + 0.0137,
                    rest.translation[1] - 0.0291,
                    rest.translation[2] + 0.0071,
                ],
                hold: false,
            };
            let plan = doc.prepare_joint_edit(doc.tag(), &edit, &cancel).unwrap();
            apply(&mut doc, plan);
            for bind in &doc.rig().unwrap().skins[0].inverse_bind {
                assert_eq!(
                    [bind[0][3], bind[1][3], bind[2][3], bind[3][3]],
                    [0., 0., 0., 1.]
                );
            }
        }
        save(&doc);
    }
}
