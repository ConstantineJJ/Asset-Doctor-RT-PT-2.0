//! ADR-0078 acceptance on the fixtures: the address names the finding's
//! elements, the set digest and fingerprint agree with the analysis, the
//! kept triangle / representative vertex are right, instances are listed,
//! and a card from another revision is refused.
use super::*;
use ad_analysis::SetDigest;
use ad_document::{DocumentId, ImportLimits};

fn load(name: &str) -> AssetDocument {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name);
    let bytes = std::fs::read(path).unwrap();
    ad_formats::import_glb(
        bytes.into(),
        name.into(),
        DocumentId(1),
        ImportLimits::default(),
        &Cancellation::default(),
    )
    .unwrap()
}

fn report(document: &AssetDocument) -> Report {
    ad_analysis::analyze(document, Default::default(), &Cancellation::default()).unwrap()
}

const FIXTURES: [&str; 7] = [
    "Geometry_Findings.glb",
    "Edge_Topology.glb",
    "Components_Checker.glb",
    "UV_Checker.glb",
    "Duplicate_Heal.glb",
    "Vertex_Weld.glb",
    "Twin_Cubes.glb",
];

/// Every finding of every fixture: a card whose address and samples are the
/// finding's, whose set hash and fingerprint are the analysis's, whose text
/// is made from it, and which reads back as the same JSON.
#[test]
fn every_finding_gets_a_card_that_names_its_elements() {
    let c = Cancellation::default();
    let mut seen = std::collections::BTreeSet::new();
    for name in FIXTURES {
        let document = load(name);
        let report = report(&document);
        let cards = Cards::new(&document, &report, 7, &c).unwrap();
        assert_eq!(cards.source().sha256.len(), 64);
        let all = cards.all(&c).unwrap();
        assert_eq!(all.len(), report.findings.len(), "{name}");
        for (finding, card) in report.findings.iter().zip(&all) {
            let rule = format!("G{:03}", finding.code as usize + 1);
            seen.insert(rule.clone());
            assert_eq!(card["schema"], SCHEMA);
            assert_eq!(card["finding"]["rule"], rule.as_str());
            assert_eq!(card["finding"]["count"], finding.count);
            assert_eq!(card["snapshot"]["session"], 7);
            assert_eq!(card["snapshot"]["revision"], document.revision());
            assert_eq!(card["finding"]["set_hash"], finding.set.text().as_str());
            assert_eq!(
                card["finding"]["fingerprint"],
                ad_analysis::fingerprint(&document.view(), finding)
                    .unwrap()
                    .as_str()
            );
            let file = document.file_primitive(finding.mesh).unwrap();
            assert_eq!(card["address"]["mesh"], file.mesh);
            assert_eq!(card["address"]["primitive"], file.primitive);
            // The address's elements are the finding's samples, and a
            // complete list hashes to the set digest.
            let keys: Vec<u64> = match &finding.samples {
                Samples::Indices { indices, .. } | Samples::Uv { indices, .. } => {
                    assert_eq!(card["address"]["ordinals"], json!(indices));
                    indices.iter().map(|&i| u64::from(i)).collect()
                }
                Samples::Edges(edges) => edges
                    .iter()
                    .map(|e| {
                        let (a, b) = (e[0].min(e[1]), e[0].max(e[1]));
                        (u64::from(a) << 32) | u64::from(b)
                    })
                    .collect(),
                Samples::Components(c) => c
                    .iter()
                    .map(|c| u64::from(c.representative_vertex))
                    .collect(),
                Samples::MissingUv { .. } => Vec::new(),
            };
            if card["finding"]["list"] == "complete" && !keys.is_empty() {
                assert_eq!(
                    SetDigest::of(keys).text(),
                    finding.set.text(),
                    "{name} {rule}"
                );
            } else if card["finding"]["list"] == "sample" {
                assert!(finding.count > 16);
                assert!(card["finding"]["cursor"]["after"].is_u64());
            }
            // Edges list their incident faces, each holding both ends.
            if let Some(samples) = card["finding"]["samples"].as_array() {
                let mesh = document.view();
                let indices = mesh.indices(finding.mesh);
                for s in samples {
                    if let Some(edge) = s["edge"].as_array() {
                        let (a, b) = (
                            edge[0].as_u64().unwrap() as u32,
                            edge[1].as_u64().unwrap() as u32,
                        );
                        for face in s["faces"].as_array().unwrap() {
                            let t = face.as_u64().unwrap() as usize;
                            let f = &indices[t * 3..t * 3 + 3];
                            assert!(f.contains(&a) && f.contains(&b));
                        }
                    }
                    // Nothing was edited: every origin is the file's own.
                    if s.get("vertex").is_some() || s.get("triangle").is_some() {
                        assert!(s["origin"]["file"].is_u64(), "{name} {rule} {s}");
                    }
                }
            }
            // The text is made from the card and reads it back.
            let text = text(card);
            assert!(text.starts_with(&rule), "{text}");
            assert!(text.contains(&format!(
                "meshes[{}].primitives[{}]",
                file.mesh, file.primitive
            )));
            let parsed: Value = serde_json::from_str(&card.to_string()).unwrap();
            assert_eq!(&parsed, card);
        }
    }
    for rule in ["G001", "G002", "G006", "G008", "G012"] {
        assert!(seen.contains(rule), "no fixture gave {rule}: {seen:?}");
    }
}

/// G002 names the kept (earlier, same face) triangle; G012 the
/// representative vertex, equal on every stream.
#[test]
fn duplicates_name_what_stays() {
    let c = Cancellation::default();
    let mut checked = (0, 0);
    for name in FIXTURES {
        let document = load(name);
        let report = report(&document);
        let cards = Cards::new(&document, &report, 1, &c).unwrap();
        for finding in &report.findings {
            let card = cards.card(finding, &c).unwrap();
            let view = document.view();
            let indices = view.indices(finding.mesh);
            let face = |t: u64| {
                let t = t as usize * 3;
                rotation_key([indices[t], indices[t + 1], indices[t + 2]])
            };
            for s in card["finding"]["samples"].as_array().unwrap() {
                if finding.code == Code::DuplicateTriangle {
                    let (t, keep) = (
                        s["triangle"].as_u64().unwrap(),
                        s["keeps"].as_u64().unwrap(),
                    );
                    assert!(keep < t);
                    assert_eq!(face(keep), face(t));
                    checked.0 += 1;
                }
                if finding.code == Code::DuplicateVertex {
                    let (v, r) = (
                        s["vertex"].as_u64().unwrap(),
                        s["representative"].as_u64().unwrap(),
                    );
                    assert!(r < v);
                    let streams = ad_analysis::VertexStreams::of(&document, finding.mesh)
                        .unwrap()
                        .unwrap();
                    assert!(streams.same(r as u32, v as u32));
                    checked.1 += 1;
                }
            }
        }
    }
    assert!(checked.0 > 0 && checked.1 > 0, "{checked:?}");
}

/// Every node that draws the primitive is an instance with its chain and
/// world matrix.
#[test]
fn instances_list_every_node_that_draws_the_primitive() {
    let c = Cancellation::default();
    let mut most = 0;
    for name in FIXTURES {
        let document = load(name);
        let report = report(&document);
        let cards = Cards::new(&document, &report, 1, &c).unwrap();
        for finding in &report.findings {
            let card = cards.card(finding, &c).unwrap();
            most = most.max(card["primitive"]["shared"].as_u64().unwrap());
            let drawing = document
                .nodes()
                .iter()
                .filter(|n| n.meshes.contains(&finding.mesh))
                .count();
            let instances = card["primitive"]["instances"].as_array().unwrap();
            assert_eq!(instances.len(), drawing, "{name}");
            assert_eq!(card["primitive"]["shared"], drawing);
            for i in instances {
                assert_eq!(i["world_from_mesh"].as_array().unwrap().len(), 16);
                let chain = i["chain"].as_array().unwrap();
                assert_eq!(chain.last().unwrap(), &i["node"]);
                let root = chain[0].as_u64().unwrap() as usize;
                assert!(document.roots().iter().any(|r| r.0 == root));
            }
        }
    }
    assert!(
        most >= 2,
        "no fixture shares a primitive with findings: {most}"
    );
}

/// ADR-0078 §2: a report of another revision gives no cards.
#[test]
fn a_report_of_another_revision_is_refused() {
    let document = load("Geometry_Findings.glb");
    let mut report = report(&document);
    report.revision += 1;
    assert!(Cards::new(&document, &report, 1, &Cancellation::default()).is_err());
}

/// The export: one card per JSON line, the text with a header and every
/// card.
#[test]
fn the_export_has_one_line_per_card_and_their_text() {
    let c = Cancellation::default();
    let document = load("Geometry_Findings.glb");
    let report = report(&document);
    let cards = Cards::new(&document, &report, 1, &c).unwrap();
    let all = cards.all(&c).unwrap();
    let (jsonl, text) = export(&cards, &all);
    let lines: Vec<&str> = jsonl.lines().collect();
    assert_eq!(lines.len(), all.len());
    for (line, card) in lines.iter().zip(&all) {
        assert_eq!(&serde_json::from_str::<Value>(line).unwrap(), card);
    }
    assert!(text.starts_with("Asset Doctor "));
    assert_eq!(text.matches("Отпечаток: sha256:").count(), all.len());
}
