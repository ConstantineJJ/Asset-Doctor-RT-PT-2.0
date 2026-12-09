//! ADR-0070 §3c / §5.3: G004 / G005 on morphing, skinned primitives
//! (`Deforming_Normals.glb`, see its generator). The reference normals are
//! computed here by hand (cross products of the quad's faces), not with the
//! planner's `face_sums`.
use super::*;
use ad_commands::{HistoryLimits, Session};
use ad_document::{Cancellation, DocumentId, ImportLimits, MeshId};
use std::sync::Arc;

const SOURCE: &[u8] = include_bytes!("../../../tests/fixtures/Deforming_Normals.glb");

fn open(bytes: Arc<[u8]>) -> AssetDocument {
    ad_formats::import_glb(
        bytes,
        "Deforming_Normals.glb".into(),
        DocumentId(13),
        ImportLimits::default(),
        &Cancellation::default(),
    )
    .unwrap()
}

fn unit(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    v.map(|x| x / l)
}

fn close(a: [f32; 3], b: [f64; 3]) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| (f64::from(*x) - y).abs() < 1e-6)
}

fn commit(s: &mut Session, mesh: usize, kind: RepairKind) {
    let c = Cancellation::default();
    let tag = s.document().tag();
    let plan = plan_normals(
        s.document(),
        tag,
        MeshId(mesh),
        kind,
        Default::default(),
        &c,
    )
    .unwrap();
    let command = plan.prepare(s, Default::default(), &c).unwrap();
    s.commit(command, &c).unwrap();
}

/// `Deforming_Normals.glb` with floats of one 12-float stream replaced
/// (the first match of `stream`): `(index, new value)`.
fn patched(stream: [f32; 12], changes: &[(usize, f32)]) -> Arc<[u8]> {
    let old: Vec<u8> = stream.iter().flat_map(|v| v.to_le_bytes()).collect();
    let at = SOURCE
        .windows(old.len())
        .position(|w| w == old)
        .expect("fixture stream");
    let mut bytes = SOURCE.to_vec();
    for &(index, value) in changes {
        bytes[at + index * 4..at + index * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    Arc::from(bytes)
}

#[test]
fn normals_repairs_recompute_the_targets_normal_deltas_and_save() {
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
    assert!(RepairKind::MissingNormals.allowed_on(d));
    assert!(RepairKind::ZeroNormals.allowed_on(d));

    // G004 on the skinned quad: base (0,0,1) everywhere; «Tilt» lifts v3,
    // so faces (0,1,2) → (0,0,1) and (1,3,2) → (-1,-1,1) (by hand).
    commit(&mut s, 0, RepairKind::MissingNormals);
    let d = s.document();
    let base = d.primitives()[0].normals.as_ref().unwrap();
    assert!(base.iter().all(|n| *n == [0., 0., 1.]));
    let tilt = d.view().morph(MeshId(0)).unwrap().targets[0]
        .normals
        .clone()
        .unwrap();
    let shape = [
        unit([0., 0., 1.]),
        unit([-1., -1., 2.]),
        unit([-1., -1., 2.]),
        unit([-1., -1., 1.]),
    ];
    for (v, n) in shape.iter().enumerate() {
        let expected = [n[0], n[1], n[2] - 1.];
        assert!(
            close(tilt[v], expected),
            "Tilt v{v}: {:?} vs {expected:?}",
            tilt[v]
        );
    }
    // The influences did not move.
    assert_eq!(d.view().influences(MeshId(0)).unwrap().len(), 4);

    // G005 on the leaning quad: only v0 (zero) changes; «Lean» lifts v1, so
    // v0's only face (0,1,2) becomes (1,0,1)×(0,1,0) = (-1,0,1); «Shade»
    // keeps its authored (0.5,0,0) at v2 and gets 0 at v0.
    let before = s.document().primitives()[1].normals.clone().unwrap();
    commit(&mut s, 1, RepairKind::ZeroNormals);
    let d = s.document();
    let base = d.primitives()[1].normals.as_ref().unwrap();
    assert_eq!(base[0], [0., 0., 1.]);
    assert_eq!(&base[1..], &before[1..], "authored normals unchanged");
    let morph = d.view().morph(MeshId(1)).unwrap();
    let lean = morph.targets[0].normals.as_ref().unwrap();
    let n = unit([-1., 0., 1.]);
    assert!(close(lean[0], [n[0], n[1], n[2] - 1.]), "{:?}", lean[0]);
    assert!(lean[1..].iter().all(|d| *d == [0.; 3]));
    let shade = morph.targets[1].normals.as_ref().unwrap();
    assert_eq!(shade[0], [0., 0., 0.]);
    assert_eq!(shade[2], [0.5, 0., 0.], "the shading target's own delta");

    // Saved through the rig export, read back equal.
    let saved =
        ad_formats::prepare_glb(d, d.tag(), Default::default(), Default::default(), &c).unwrap();
    let back = open(saved.bytes().clone());
    ad_formats::compare_reimported(d, &back, &c).unwrap();
    assert_eq!(
        back.primitives()[0].normals.as_ref().unwrap(),
        &base_of(d, 0)
    );
    assert_eq!(
        back.view().morph(MeshId(0)).unwrap().targets[0]
            .normals
            .as_ref()
            .unwrap(),
        &tilt
    );
    // Both clips still pose the models.
    d.animated_snapshot(0, 1., ImportLimits::default(), &c)
        .unwrap();

    // Undo both: the file, byte for byte.
    s.undo(s.document().tag(), &c).unwrap();
    s.undo(s.document().tag(), &c).unwrap();
    let d = s.document();
    assert!(d.primitives()[0].normals.is_none());
    assert!(
        d.view().morph(MeshId(0)).unwrap().targets[0]
            .normals
            .is_none()
    );
    let undone =
        ad_formats::prepare_glb(d, d.tag(), Default::default(), Default::default(), &c).unwrap();
    assert!(Arc::ptr_eq(undone.bytes(), &source));
}

fn base_of(d: &AssetDocument, mesh: usize) -> Vec<[f32; 3]> {
    d.primitives()[mesh].normals.clone().unwrap()
}

/// The refusals of the contract, before «Применить», with their reason.
#[test]
fn ambiguous_normals_are_refused_with_the_reason() {
    let c = Cancellation::default();
    let plan = |bytes: Arc<[u8]>, mesh: usize, kind: RepairKind| {
        let d = open(bytes);
        plan_normals(&d, d.tag(), MeshId(mesh), kind, Default::default(), &c)
            .err()
            .map(|e| e.message)
    };
    // «Shade» with its own delta at the zero-normal vertex v0.
    let shade = [0., 0., 0., 0., 0., 0., 0.5, 0., 0., 0., 0., 0.];
    let error = plan(patched(shade, &[(0, 0.25)]), 1, RepairKind::ZeroNormals).expect("refused");
    assert!(
        error.contains("Shade") && error.contains("вершины 0"),
        "{error}"
    );
    // «Lean» moving v1 onto v0 (delta (-1,0,0)): v0's only face has no area
    // in that shape.
    let lean = [0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 0.];
    let collapsed = patched(lean, &[(3, -1.), (5, 0.)]);
    let error = plan(collapsed, 1, RepairKind::ZeroNormals).expect("refused");
    assert!(
        error.contains("Lean") && error.contains("площадью"),
        "{error}"
    );
    // The file as it is plans both.
    assert!(plan(Arc::from(SOURCE), 0, RepairKind::MissingNormals).is_none());
    assert!(plan(Arc::from(SOURCE), 1, RepairKind::ZeroNormals).is_none());
}

/// G004 with a target that already has NORMAL deltas, and a target with
/// TANGENT (R9): refused; without targets the normals plan as before.
#[test]
fn g004_with_authored_target_normals_and_tangent_targets_refuse() {
    let c = Cancellation::default();
    let base = || crate::tests::domain(vec![vec![[0, 1, 2], [3, 4, 5]]]);
    let nodes = base().nodes().len();
    let morphs = |normals: bool, tangents: bool| ad_document::Morphs {
        primitives: vec![Some(Arc::new(ad_document::MorphPrimitive {
            targets: vec![ad_document::MorphTarget {
                positions: vec![[0.; 3]; 6],
                normals: normals.then(|| vec![[0.; 3]; 6]),
                tangents,
            }],
            weights: Arc::from([0.]),
            names: Arc::from(vec!["Face".to_owned()]),
        }))],
        nodes: vec![None; nodes],
    };
    for (normals, tangents, reason) in [(true, false, "G004"), (false, true, "TANGENT")] {
        let d = base().with_morphs(morphs(normals, tangents), &c).unwrap();
        let error = plan_normals(
            &d,
            d.tag(),
            MeshId(0),
            RepairKind::MissingNormals,
            Default::default(),
            &c,
        )
        .err()
        .map(|e| e.message)
        .unwrap_or_default();
        assert!(error.contains(reason), "{error}");
    }
    let d = base().with_morphs(morphs(false, false), &c).unwrap();
    assert!(
        plan_normals(
            &d,
            d.tag(),
            MeshId(0),
            RepairKind::MissingNormals,
            Default::default(),
            &c
        )
        .is_ok()
    );
}
