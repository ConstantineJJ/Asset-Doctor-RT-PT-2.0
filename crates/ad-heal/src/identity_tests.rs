//! ADR-0079 (А2): a finding keeps its fingerprint across edits of other
//! primitives (and back after Undo); its set digest covers every element,
//! not only the 16 samples.
use super::*;
use ad_analysis::{Code, Finding, SetDigest, fingerprint};
use ad_commands::{HistoryLimits, Session};
use ad_document::{Cancellation, ImportLimits, MeshId};

fn report(document: &ad_document::AssetDocument) -> ad_analysis::Report {
    let report =
        ad_analysis::analyze(document, Default::default(), &Cancellation::default()).unwrap();
    assert!(report.is_complete());
    report
}
fn find(report: &ad_analysis::Report, mesh: usize, code: Code) -> Option<&Finding> {
    report
        .findings
        .iter()
        .find(|f| f.mesh == MeshId(mesh) && f.code == code)
}
fn print(document: &ad_document::AssetDocument, finding: &Finding) -> String {
    fingerprint(&document.view(), finding).unwrap()
}

#[test]
fn a_finding_keeps_its_fingerprint_when_another_primitive_is_repaired_and_undone() {
    let c = Cancellation::default();
    // Primitive 0 repeats a triangle (G002 on ordinal 1); primitive 1 too,
    // rotated (the same face, ordinal 1).
    let document = crate::tests::domain(vec![
        vec![[0, 1, 2], [0, 1, 2]],
        vec![[0, 1, 2], [1, 2, 0], [3, 4, 5]],
    ]);
    let mut s = Session::new(document, HistoryLimits::default(), ImportLimits::default()).unwrap();
    let before = report(s.document());
    let first = find(&before, 0, Code::DuplicateTriangle).unwrap();
    let other = find(&before, 1, Code::DuplicateTriangle).unwrap();
    assert_eq!(first.set, SetDigest::of([1]));
    assert_eq!(other.set, SetDigest::of([1]));
    let (first_print, other_print) = (print(s.document(), first), print(s.document(), other));
    assert!(first_print.starts_with("sha256:") && first_print.len() == 7 + 64);
    // The same rule and ordinals on two different primitives: not the same.
    assert_ne!(first_print, other_print);
    // Repeating the analysis gives the same fingerprints.
    assert_eq!(
        print(
            s.document(),
            find(&report(s.document()), 1, Code::DuplicateTriangle).unwrap()
        ),
        other_print
    );
    // Repair primitive 0: its finding goes, primitive 1's stays the same.
    let tag = s.document().tag();
    let plan = plan_duplicates(s.document(), tag, MeshId(0), Default::default(), &c).unwrap();
    s.commit(plan.prepare(&s, Default::default(), &c).unwrap(), &c)
        .unwrap();
    let after = report(s.document());
    assert!(find(&after, 0, Code::DuplicateTriangle).is_none());
    let kept = find(&after, 1, Code::DuplicateTriangle).unwrap();
    assert_eq!(print(s.document(), kept), other_print);
    // Undo: primitive 0's finding is back, with its old fingerprint (the
    // same content and set); the revision is new, so an old card is stale.
    let revision = s.document().revision();
    s.undo(s.document().tag(), &c).unwrap();
    assert!(s.document().revision() > revision);
    let undone = report(s.document());
    assert_eq!(
        print(
            s.document(),
            find(&undone, 0, Code::DuplicateTriangle).unwrap()
        ),
        first_print
    );
}

#[test]
fn the_set_digest_covers_every_element_beyond_the_sixteen_samples() {
    // One triangle repeated 21 times: G002 reports ordinals 1..=20.
    let document = crate::tests::domain(vec![vec![[0, 1, 2]; 21]]);
    let r = report(&document);
    let finding = find(&r, 0, Code::DuplicateTriangle).unwrap();
    assert_eq!(finding.count, 20);
    match &finding.samples {
        ad_analysis::Samples::Indices { indices, .. } => assert_eq!(indices.len(), 16),
        other => panic!("{other:?}"),
    }
    assert_eq!(finding.set, SetDigest::of(1..=20));
    assert_ne!(finding.set, SetDigest::of(1..=16));
    // Equal triangles with other ordinals are another set.
    assert_ne!(SetDigest::of([1]), SetDigest::of([2]));
    // The order of the keys does not matter; the text is stable.
    assert_eq!(SetDigest::of([3, 1, 2]), SetDigest::of([1, 2, 3]));
    assert_eq!(
        SetDigest::of([1, 2, 3]).text(),
        SetDigest::of([2, 3, 1]).text()
    );
    assert!(SetDigest::of([1, 2, 3]).text().starts_with("ms1-3-"));
}

#[test]
fn another_rule_on_the_same_elements_is_another_fingerprint() {
    // G002 → G012: the same ordinal set under another rule must not match.
    let document = crate::tests::domain(vec![vec![[0, 1, 2], [0, 1, 2]]]);
    let r = report(&document);
    let g002 = find(&r, 0, Code::DuplicateTriangle).unwrap();
    let as_g012 = Finding {
        code: Code::DuplicateVertex,
        severity: g002.severity,
        mesh: g002.mesh,
        count: g002.count,
        samples: ad_analysis::Samples::Indices {
            element: ad_analysis::Element::Vertex,
            indices: vec![1],
        },
        set: g002.set,
    };
    assert_ne!(print(&document, g002), print(&document, &as_g012));
    // A finding naming a primitive the document does not have is refused.
    let missing = Finding {
        mesh: MeshId(9),
        ..as_g012
    };
    assert!(fingerprint(&document.view(), &missing).is_err());
}

/// ADR-0082: the detailed run over one primitive finds the same set (the
/// same digest and fingerprint) and keeps every element up to its cap.
#[test]
fn a_detailed_finding_has_every_element_and_the_same_identity() {
    let c = Cancellation::default();
    let document = crate::tests::domain(vec![vec![[0, 1, 2]; 3], vec![[0, 1, 2]; 21]]);
    let r = report(&document);
    let finding = find(&r, 1, Code::DuplicateTriangle).unwrap();
    let view = document.view();
    let detail = ad_analysis::detail(&view, finding, 100_000, &c)
        .unwrap()
        .unwrap();
    assert_eq!((detail.count, detail.set), (finding.count, finding.set));
    match &detail.samples {
        ad_analysis::Samples::Indices { indices, .. } => {
            assert_eq!(indices, &(1..=20).collect::<Vec<u32>>())
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        fingerprint(&view, &detail).unwrap(),
        fingerprint(&view, finding).unwrap()
    );
    // A cap below the count keeps that many, and says so by its count.
    let short = ad_analysis::detail(&view, finding, 18, &c)
        .unwrap()
        .unwrap();
    match &short.samples {
        ad_analysis::Samples::Indices { indices, .. } => assert_eq!(indices.len(), 18),
        other => panic!("{other:?}"),
    }
    assert_eq!(short.count, 20);
}
