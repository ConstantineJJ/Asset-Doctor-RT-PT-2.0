//! ADR-0034: G012 exact duplicate vertices (all decoded streams bitwise equal).
use super::tests::{from_primitives, primitive};
use super::*;
use ad_document::UvChannel;

/// v3 equals v1 on every stream; v4 differs from v0 only in UV; v5 differs
/// from v0 only by -0.0; v6 equals v1 too (second later twin).
fn document() -> AssetDocument {
    let mut mesh = primitive(
        vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 0., 0.],
            [0., 0., 0.],
            [-0., 0., 0.],
            [1., 0., 0.],
        ],
        false,
        vec![0, 1, 2, 3, 2, 4, 5, 2, 6],
    );
    mesh.normals = Some(vec![[0., 0., 1.]; 7]);
    mesh.uv_channels = vec![UvChannel {
        set: 0,
        values: vec![
            [0., 0.],
            [1., 0.],
            [0., 1.],
            [1., 0.],
            [0.5, 0.],
            [0., 0.],
            [1., 0.],
        ],
    }];
    from_primitives(vec![mesh])
}

#[test]
fn g012_counts_later_vertices_equal_on_every_stream() {
    assert_eq!(Code::ALL.len(), 12);
    assert_eq!(ALGORITHM_VERSION, 8);
    let doc = document();
    let report = analyze(&doc, Limits::default(), &Cancellation::default()).unwrap();
    let finding = report
        .findings
        .iter()
        .find(|f| f.code == Code::DuplicateVertex)
        .expect("G012 finding");
    assert_eq!(finding.count, 2);
    assert_eq!(
        finding.samples,
        Samples::Indices {
            element: Element::Vertex,
            indices: vec![3, 6]
        }
    );
    assert_eq!(finding.severity, Severity::Warning);
    let coverage = report.coverage[Code::DuplicateVertex as usize];
    assert!(coverage.is_complete());
    assert_eq!(coverage.completed_primitives, 1);
    assert!(report.is_complete());
    // The shared ordering is exact: v1 < v3 is a tie broken by ordinal.
    let mesh = &doc.primitives()[0];
    let streams = VertexStreams::new(mesh, None, None, MeshId(0)).unwrap();
    assert!(streams.same(1, 3) && streams.same(1, 6));
    assert!(!streams.same(0, 4) && !streams.same(0, 5));
    assert_eq!(streams.order(1, 3), std::cmp::Ordering::Equal);
}

#[test]
fn g012_scratch_refusal_is_explicit_and_keeps_other_rules() {
    // 20 vertices, one triangle: the shared admission needs 16 + 20 bytes,
    // G012 needs 20 * 4 = 80 bytes of ordinals.
    let positions = (0..20).map(|i| [i as f32, 0., 1.]).collect();
    let doc = from_primitives(vec![primitive(positions, false, vec![0, 1, 2])]);
    let limits = Limits {
        scratch_bytes: 60,
        ..Limits::default()
    };
    let report = analyze(&doc, limits, &Cancellation::default());
    let report = match report {
        Ok(r) => r,
        Err(e) => panic!("analysis refused entirely: {e}"),
    };
    let coverage = report.coverage[Code::DuplicateVertex as usize];
    assert_eq!(coverage.omitted_primitives, 1);
    assert_eq!(coverage.reason, Some(LimitReason::Scratch));
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.code == Code::DuplicateVertex)
    );
    assert!(report.coverage[Code::ZeroArea as usize].is_complete());
}

/// R2 (ADR-0070): three pairs of vertices equal on every static stream —
/// (0, 1) with other skin influences, (2, 3) with another morph delta,
/// (4, 5) equal in everything. Only the last pair is a duplicate.
fn deforming(rig: bool, morph: bool) -> AssetDocument {
    deforming_with(rig, morph, false)
}

fn deforming_with(rig: bool, morph: bool, tangents: bool) -> AssetDocument {
    use ad_document::{Influence, MorphPrimitive, MorphTarget, Morphs, NodeId, Rig, Skin};
    let positions = vec![
        [0., 0., 0.],
        [0., 0., 0.],
        [1., 0., 0.],
        [1., 0., 0.],
        [0., 1., 0.],
        [0., 1., 0.],
    ];
    let mut doc = from_primitives(vec![primitive(positions, false, vec![0, 2, 4, 1, 3, 5])]);
    let cancel = Cancellation::default();
    if rig {
        let identity = [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ];
        let mut influences = vec![
            Influence {
                joints: [0; 4],
                weights: [1., 0., 0., 0.],
            };
            6
        ];
        influences[1].joints = [1, 0, 0, 0];
        doc = doc
            .with_rig(
                Rig {
                    skins: vec![Skin {
                        name: "skin".into(),
                        joints: vec![NodeId(0), NodeId(1)],
                        inverse_bind: vec![identity; 2],
                        skeleton: None,
                    }],
                    node_skins: vec![Some(0), Some(0)],
                    influences: vec![Some(influences)],
                },
                ad_document::ImportLimits::default(),
                &cancel,
            )
            .unwrap();
    }
    if morph {
        let mut deltas = vec![[0.; 3]; 6];
        deltas[3] = [0., 0., 0.5];
        doc = doc
            .with_morphs(
                Morphs {
                    primitives: vec![Some(std::sync::Arc::new(MorphPrimitive {
                        targets: vec![MorphTarget {
                            positions: deltas,
                            normals: None,
                            tangents,
                        }],
                        weights: std::sync::Arc::from([0.]),
                        names: std::sync::Arc::from(Vec::<String>::new()),
                    }))],
                    nodes: vec![None, None],
                },
                &cancel,
            )
            .unwrap();
    }
    doc
}

fn g012(doc: &AssetDocument) -> Option<(usize, Vec<u32>)> {
    let report = analyze(doc, Limits::default(), &Cancellation::default()).unwrap();
    assert!(report.coverage[Code::DuplicateVertex as usize].is_complete());
    report
        .findings
        .iter()
        .find(|f| f.code == Code::DuplicateVertex)
        .map(|f| match &f.samples {
            Samples::Indices { indices, .. } => (f.count, indices.clone()),
            other => panic!("vertex samples expected, got {other:?}"),
        })
}

#[test]
fn g012_compares_skin_influences_and_morph_deltas() {
    // Static streams alone: all three pairs look like duplicates.
    assert_eq!(g012(&deforming(false, false)), Some((3, vec![1, 3, 5])));
    // Other joints: pair (0, 1) is not a duplicate.
    assert_eq!(g012(&deforming(true, false)), Some((2, vec![3, 5])));
    // Another morph delta: pair (2, 3) is not a duplicate.
    assert_eq!(g012(&deforming(false, true)), Some((2, vec![1, 5])));
    // Both: only the pair equal in everything remains.
    let doc = deforming(true, true);
    assert_eq!(g012(&doc), Some((1, vec![5])));
    let streams = VertexStreams::of(&doc, MeshId(0)).unwrap().unwrap();
    assert!(streams.influences.is_some() && streams.morph.is_some());
    assert!(!streams.same(0, 1) && !streams.same(2, 3) && streams.same(4, 5));
}

/// R9 (ADR-0071): a morph target that moves TANGENT (not read) makes exact
/// comparison impossible — G012 skips the primitive with that reason; the
/// same target without TANGENT still finds the pair equal in everything.
#[test]
fn g012_skips_a_primitive_whose_morph_moves_tangents() {
    let doc = deforming_with(false, true, true);
    let report = analyze(&doc, Limits::default(), &Cancellation::default()).unwrap();
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.code == Code::DuplicateVertex)
    );
    let coverage = report.coverage[Code::DuplicateVertex as usize];
    assert!(!coverage.is_complete());
    assert_eq!(coverage.reason, Some(LimitReason::MorphTangents));
    assert_eq!(coverage.omitted_samples(), [MeshId(0)]);
    assert!(matches!(
        VertexStreams::of(&doc, MeshId(0)),
        Some(Err(StreamGap::MorphTangents))
    ));
    // Positive control: without TANGENT the equal pairs are found again.
    assert_eq!(
        g012(&deforming_with(false, true, false)),
        Some((2, vec![1, 5]))
    );
}
