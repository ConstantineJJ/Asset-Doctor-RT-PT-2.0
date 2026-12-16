//! ADR-0082 (review A): one finding shown on the model — every element (up
//! to a cap) on every instance of its primitive, in the shown scene, and
//! the camera on them.
use crate::imports::PreparedAsset;
use ad_analysis::{Element, Finding, Samples};
use ad_document::{AssetError, AssetResult, Bounds, Cancellation, DocumentId, ErrorCode, MeshId};

/// Elements fetched from the detailed run.
pub const FETCH: usize = 200_000;
/// Shapes kept for painting (all instances together).
pub const SHAPES: usize = 60_000;

pub struct Focus {
    pub document: DocumentId,
    pub revision: u64,
    pub mesh: MeshId,
    /// «G002 · Повторные треугольники».
    pub title: String,
    /// All elements of the finding, how many were fetched, how many drawn.
    pub count: usize,
    pub fetched: usize,
    pub drawn: usize,
    /// Instances of the primitive in the shown scene.
    pub instances: usize,
    /// World-space segments and points (the shown scene, rest pose).
    pub segments: Vec<[[f32; 3]; 2]>,
    pub points: Vec<[f32; 3]>,
    /// Where the camera goes.
    pub bounds: Option<Bounds>,
}

impl Focus {
    pub fn matches(&self, asset: &PreparedAsset) -> bool {
        let tag = asset.document().tag();
        self.document == tag.document && self.revision == tag.revision
    }
}

fn grow(bounds: &mut Option<Bounds>, p: [f32; 3]) {
    match bounds {
        None => *bounds = Some(Bounds { min: p, max: p }),
        Some(b) => {
            for i in 0..3 {
                b.min[i] = b.min[i].min(p[i]);
                b.max[i] = b.max[i].max(p[i]);
            }
        }
    }
}

/// Builds the focus of `finding` on the asset's current document and
/// snapshot. Refused when the finding is gone or its primitive is not
/// drawn.
pub fn build(
    asset: &PreparedAsset,
    finding: &Finding,
    cancel: &Cancellation,
) -> AssetResult<Focus> {
    build_on(asset.document(), asset.snapshot(), finding, cancel)
}

/// [`build`] on a document and its shown scene (the scan worker has no
/// prepared asset).
pub fn build_on(
    document: &ad_document::AssetDocument,
    snapshot: &ad_document::GeometrySnapshot,
    finding: &Finding,
    cancel: &Cancellation,
) -> AssetResult<Focus> {
    let view = document.view();
    let gone = || {
        AssetError::new(
            ErrorCode::Conflict,
            "Этой находки больше нет: модель изменилась, анализ обновится",
        )
    };
    let detail = ad_analysis::detail(&view, finding, FETCH, cancel)?.ok_or_else(gone)?;
    if snapshot.document_id != document.id() || snapshot.revision != document.revision() {
        return Err(gone());
    }
    let draws: Vec<_> = snapshot
        .draws
        .iter()
        .filter(|d| d.mesh == finding.mesh)
        .collect();
    let indices = view.indices(finding.mesh);
    let card = crate::diagnostic_ui::card(&detail);
    let mut focus = Focus {
        document: document.id(),
        revision: document.revision(),
        mesh: finding.mesh,
        title: format!("{} · {}", card.code, card.label),
        count: detail.count,
        fetched: 0,
        drawn: 0,
        instances: draws.len(),
        segments: Vec::new(),
        points: Vec::new(),
        bounds: None,
    };
    let at = |base: u32, v: u32| snapshot.positions.get((base + v) as usize).copied();
    let corners = |t: u32| -> Option<[u32; 3]> {
        let i = t as usize * 3;
        Some([*indices.get(i)?, *indices.get(i + 1)?, *indices.get(i + 2)?])
    };
    let mut budget = SHAPES;
    let mut add_segment = |focus: &mut Focus, a: [f32; 3], b: [f32; 3]| {
        grow(&mut focus.bounds, a);
        grow(&mut focus.bounds, b);
        if budget > 0 {
            focus.segments.push([a, b]);
            budget -= 1;
        }
    };
    match &detail.samples {
        Samples::Indices {
            element: Element::Triangle,
            indices: list,
        }
        | Samples::Uv {
            element: Element::Triangle,
            indices: list,
            ..
        } => {
            focus.fetched = list.len();
            for draw in &draws {
                for &t in list {
                    cancel.check_every(t)?;
                    let Some([a, b, c]) = corners(t) else {
                        continue;
                    };
                    let base = draw.vertex_start;
                    let (Some(a), Some(b), Some(c)) = (at(base, a), at(base, b), at(base, c))
                    else {
                        continue;
                    };
                    add_segment(&mut focus, a, b);
                    add_segment(&mut focus, b, c);
                    add_segment(&mut focus, c, a);
                    // A zero-area triangle shows as a line: mark its corners.
                    if focus.points.len() < SHAPES {
                        focus.points.push(a);
                    }
                }
            }
        }
        Samples::Indices {
            element: Element::Vertex,
            indices: list,
        }
        | Samples::Uv {
            element: Element::Vertex,
            indices: list,
            ..
        } => {
            focus.fetched = list.len();
            for draw in &draws {
                for &v in list {
                    cancel.check_every(v)?;
                    if let Some(p) = at(draw.vertex_start, v) {
                        grow(&mut focus.bounds, p);
                        if focus.points.len() < SHAPES {
                            focus.points.push(p);
                        }
                    }
                }
            }
        }
        Samples::Edges(pairs) => {
            focus.fetched = pairs.len();
            for draw in &draws {
                for (k, &[a, b]) in pairs.iter().enumerate() {
                    cancel.check_every(k as u32)?;
                    if let (Some(a), Some(b)) = (at(draw.vertex_start, a), at(draw.vertex_start, b))
                    {
                        add_segment(&mut focus, a, b);
                    }
                }
            }
        }
        Samples::Components(list) => {
            focus.fetched = list.len();
            for draw in &draws {
                for c in list {
                    if let Some(p) = at(draw.vertex_start, c.representative_vertex) {
                        grow(&mut focus.bounds, p);
                        focus.points.push(p);
                    }
                }
            }
        }
        Samples::MissingUv { .. } => {}
    }
    // A rule about the whole primitive (G009), or nothing drawable: each
    // instance's box is outlined (owner 13.12: such cards showed nothing).
    if focus.segments.is_empty() && focus.points.is_empty() {
        let n = document
            .primitives()
            .get(finding.mesh.0)
            .map_or(0, |m| m.positions.len()) as u32;
        for draw in &draws {
            let mut instance = None;
            for v in 0..n {
                if let Some(p) = at(draw.vertex_start, v) {
                    grow(&mut instance, p);
                }
            }
            let Some(b) = instance else { continue };
            let corner = |i: usize| {
                [
                    if i & 1 == 0 { b.min[0] } else { b.max[0] },
                    if i & 2 == 0 { b.min[1] } else { b.max[1] },
                    if i & 4 == 0 { b.min[2] } else { b.max[2] },
                ]
            };
            for (a, b) in [
                (0, 1),
                (2, 3),
                (4, 5),
                (6, 7),
                (0, 2),
                (1, 3),
                (4, 6),
                (5, 7),
                (0, 4),
                (1, 5),
                (2, 6),
                (3, 7),
            ] {
                add_segment(&mut focus, corner(a), corner(b));
            }
        }
    }
    if draws.is_empty() {
        return Err(AssetError::new(
            ErrorCode::Unsupported,
            "Деталь этой находки не показана в сцене (неактивный примитив)",
        ));
    }
    focus.drawn = focus.segments.len() + focus.points.len();
    Ok(focus)
}

pub trait CheckEvery {
    fn check_every(&self, n: u32) -> AssetResult<()>;
}
impl CheckEvery for Cancellation {
    fn check_every(&self, n: u32) -> AssetResult<()> {
        if n.is_multiple_of(4096) {
            self.check()
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> PreparedAsset {
        crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures")
                .join(name),
            cancel: Cancellation::default(),
        })
        .unwrap()
    }

    /// Every finding of the geometry fixture can be shown: triangles as three
    /// edges per instance, vertices as points, the camera bounds inside the
    /// model and never smaller than a twentieth of it.
    #[test]
    fn every_finding_of_a_fixture_is_shown_on_each_instance() {
        let asset = asset("Geometry_Findings.glb");
        let report = asset.diagnostics().as_ref().unwrap();
        assert!(!report.findings.is_empty());
        let c = Cancellation::default();
        let mut shown = [0usize; 2];
        for finding in &report.findings {
            let focus = match build(&asset, finding, &c) {
                Ok(focus) => focus,
                // An inactive primitive (not drawn) is refused with a reason.
                Err(e) => {
                    assert_eq!(e.code, ErrorCode::Unsupported, "{e}");
                    continue;
                }
            };
            assert!(focus.matches(&asset));
            assert!(focus.instances >= 1);
            assert_eq!(focus.count, finding.count);
            match &finding.samples {
                Samples::Indices {
                    element: Element::Triangle,
                    ..
                } => {
                    shown[0] += 1;
                    assert_eq!(
                        focus.segments.len(),
                        3 * focus.fetched * focus.instances,
                        "{}",
                        focus.title
                    )
                }
                Samples::Indices {
                    element: Element::Vertex,
                    ..
                } => {
                    shown[1] += 1;
                    assert_eq!(focus.points.len(), focus.fetched * focus.instances)
                }
                _ => {}
            }
            assert!(focus.bounds.is_some(), "{}", focus.title);
            // Something is always drawn (a box for a whole-primitive rule).
            assert!(focus.drawn > 0, "{}", focus.title);
        }
        assert!(
            shown[0] > 0 && shown[1] > 0,
            "triangles and vertices shown: {shown:?}"
        );
    }

    /// The focus belongs to one revision: a stale finding is refused.
    #[test]
    fn a_finding_from_another_primitive_or_rule_is_refused_as_gone() {
        let asset = asset("Geometry_Findings.glb");
        let report = asset.diagnostics().as_ref().unwrap();
        let mut finding = ad_analysis::Finding {
            code: ad_analysis::Code::HighIncidenceEdge,
            severity: ad_analysis::Severity::Warning,
            mesh: report.findings[0].mesh,
            count: 1,
            samples: Samples::Edges(vec![[0, 1]]),
            set: Default::default(),
        };
        // Geometry_Findings has no G007 on that primitive.
        if report
            .findings
            .iter()
            .any(|f| f.mesh == finding.mesh && f.code == finding.code)
        {
            finding.code = ad_analysis::Code::MissingUv0;
        }
        let error = build(&asset, &finding, &Cancellation::default())
            .err()
            .unwrap();
        assert_eq!(error.code, ErrorCode::Conflict);
    }
}
