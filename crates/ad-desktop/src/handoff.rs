//! ADR-0085 (step 6): the Surgeon handoff. What AD cannot repair goes to the
//! Surgeon (the Blender-side agent) with the full description: a folder
//! `data\agent\handoff\<id>\` holding
//!
//! - `manifest.json` (`ad.handoff/1`): the model, its revision, the agent's
//!   note, every finding with its card line and picture;
//! - `cards.jsonl` / `cards.txt`: the `ad.card/1` cards and their text;
//! - `picture-NNN-GXXX.png`: where each finding is on the model;
//! - the model as AD shows it: the opened bytes at revision 0, otherwise a
//!   verified export of the current revision (export, re-import, compare).
//!
//! The working file is never touched. ConHub learns of the folder from the
//! `handoff/ready` notification.
use ad_analysis::Finding;
use ad_document::{AssetError, AssetResult, Cancellation, ErrorCode, GeometrySnapshot};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const SCHEMA: &str = "ad.handoff/1";
/// Pictures unless the agent asks otherwise, and the most it may ask for.
pub const PICTURES: u64 = 16;
pub const MAX_PICTURES: u64 = 64;
/// The agent's note is kept up to this many characters.
pub const NOTE: usize = 20_000;

pub struct Input {
    pub session: Arc<ad_commands::Session>,
    pub scene: Arc<GeometrySnapshot>,
    /// The findings chosen by the agent; None: every finding AD cannot
    /// repair on this model.
    pub findings: Option<Vec<crate::scan::FindingKey>>,
    pub note: String,
    pub agent: String,
    pub id: String,
    pub folder: PathBuf,
    /// The file the model was opened from (for the Surgeon's reference).
    pub source_path: Option<PathBuf>,
    pub unsaved: bool,
    pub pictures: usize,
    pub color: [u8; 3],
    pub run: u64,
}

#[derive(Debug)]
pub struct Handed {
    pub id: String,
    pub folder: PathBuf,
    pub manifest: PathBuf,
    pub findings: usize,
    pub pictures: usize,
    pub model: String,
    pub exported: bool,
    pub millis: u128,
}

fn failed(what: &str, e: impl std::fmt::Display) -> AssetError {
    AssetError::new(ErrorCode::Io, format!("{what}: {e}"))
}
fn write(path: &Path, bytes: &[u8]) -> AssetResult<()> {
    std::fs::write(path, bytes).map_err(|e| failed(&path.display().to_string(), e))
}
fn sha256(bytes: &[u8]) -> String {
    let mut h = ad_document::sha256::Sha256::new();
    h.update(bytes);
    ad_document::sha256::hex(&h.finish())
}
/// A file name from the model's name: no folders, no reserved characters.
fn file_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(120)
        .collect();
    let clean = clean.trim().trim_matches('.').to_owned();
    let stem = if clean.is_empty() {
        "model".into()
    } else {
        clean
    };
    if stem.to_lowercase().ends_with(".glb") {
        stem
    } else {
        format!("{stem}.glb")
    }
}
/// Whether AD repairs this finding on this model itself.
pub fn repairable(finding: &Finding, document: &ad_document::AssetDocument) -> bool {
    crate::diagnostic_ui::card(finding)
        .repair
        .is_some_and(|(kind, _)| kind.allowed_on(document))
}

/// Writes the handoff folder (a background job).
pub fn run(input: &Input, cancel: &Cancellation) -> AssetResult<Handed> {
    let started = std::time::Instant::now();
    let document = input.session.document();
    let report = ad_analysis::analyze(document, Default::default(), cancel)?;
    let chosen: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| match &input.findings {
            Some(keys) => keys.contains(&crate::scan::FindingKey::of(f)),
            None => !repairable(f, document),
        })
        .collect();
    if chosen.is_empty() {
        return Err(AssetError::new(
            ErrorCode::InvalidGeometry,
            "nothing to hand over: no chosen finding is in this revision (or AD repairs all of them)",
        ));
    }
    let cards = ad_card::Cards::new(document, &report, input.run, cancel)?;
    let list = chosen
        .iter()
        .map(|f| cards.card(f, cancel))
        .collect::<AssetResult<Vec<Value>>>()?;
    let (jsonl, text) = ad_card::export(&cards, &list);
    std::fs::create_dir_all(&input.folder)
        .map_err(|e| failed(&input.folder.display().to_string(), e))?;
    write(&input.folder.join("cards.jsonl"), jsonl.as_bytes())?;
    write(&input.folder.join("cards.txt"), text.as_bytes())?;
    // Pictures: where each finding is (the first `pictures` of them).
    let mut pictures = vec![None; chosen.len()];
    for (i, finding) in chosen.iter().enumerate().take(input.pictures) {
        cancel.check()?;
        let focus = crate::finding_focus::build_on(document, &input.scene, finding, cancel)?;
        let shot = crate::snapshot::render(
            &input.scene,
            &focus,
            input.color,
            crate::snapshot::WIDTH,
            crate::snapshot::HEIGHT,
            cancel,
        )?;
        let png = crate::snapshot::png(&shot).map_err(|e| failed("picture", e))?;
        let name = format!(
            "picture-{:03}-{}.png",
            i + 1,
            crate::diagnostic_ui::card_code(finding.code)
        );
        write(&input.folder.join(&name), &png)?;
        pictures[i] = Some(name);
    }
    // The model as AD shows it.
    let exported = document.revision() != 0;
    let bytes: Arc<[u8]> = if exported {
        let limits = ad_document::ImportLimits::default();
        let verified = ad_formats::prepare_glb(
            document,
            document.tag(),
            ad_formats::ExportLimits::default(),
            limits,
            cancel,
        )?;
        let reimported = ad_formats::import_glb(
            verified.bytes().clone(),
            "handoff".into(),
            ad_document::DocumentId(u64::MAX),
            limits,
            cancel,
        )?;
        ad_formats::compare_reimported(document, &reimported, cancel)?;
        verified.bytes().clone()
    } else {
        document.source().clone()
    };
    let model = file_name(document.name());
    write(&input.folder.join(&model), &bytes)?;
    let source = cards.source();
    let manifest = json!({
        "schema": SCHEMA,
        "id": input.id,
        "created": crate::history::now(),
        "from": {
            "app": "Asset Doctor RT-PT",
            "version": env!("CARGO_PKG_VERSION"),
            "agent": input.agent,
            "run": input.run,
        },
        "to": "surgeon",
        "model": {
            "name": document.name(),
            "file": model,
            "bytes": bytes.len(),
            "sha256": sha256(&bytes),
            "document": document.id().0,
            "revision": document.revision(),
            "exported": exported,
            "unsaved_in_ad": input.unsaved,
            "opened_from": input.source_path.as_ref().map(|p| p.display().to_string()),
            "opened_sha256": source.sha256,
        },
        "note": input.note,
        "cards": "cards.jsonl",
        "text": "cards.txt",
        "findings": chosen.iter().enumerate().map(|(i, f)| {
            let card = crate::diagnostic_ui::card(f);
            json!({
                "line": i + 1,
                "rule": card.code,
                "title": card.title,
                "severity": card.severity,
                "amount": card.amount,
                "count": f.count,
                "primitive": f.mesh.0,
                "repairable_in_ad": repairable(f, document),
                "picture": pictures[i],
            })
        }).collect::<Vec<_>>(),
        "coordinates": "each card's space.to_blender says how to bring its points into Blender",
        "rules": "the model file is a copy; the owner's working file is not changed",
    });
    let manifest_path = input.folder.join("manifest.json");
    write(
        &manifest_path,
        &serde_json::to_vec_pretty(&manifest).map_err(|e| failed("manifest", e))?,
    )?;
    Ok(Handed {
        id: input.id.clone(),
        folder: input.folder.clone(),
        manifest: manifest_path,
        findings: chosen.len(),
        pictures: pictures.iter().flatten().count(),
        model,
        exported,
        millis: started.elapsed().as_millis(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> crate::imports::PreparedAsset {
        crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures")
                .join(name),
            cancel: Cancellation::default(),
        })
        .unwrap()
    }

    #[test]
    fn the_handoff_folder_holds_cards_pictures_model_and_manifest() {
        let asset = asset("Geometry_Findings.glb");
        let folder = std::env::temp_dir().join(format!("ad-handoff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let input = Input {
            session: asset.session.clone(),
            scene: asset.snapshot().clone(),
            findings: None,
            note: "test".into(),
            agent: "agent:test".into(),
            id: "h1".into(),
            folder: folder.clone(),
            source_path: None,
            unsaved: false,
            pictures: 2,
            color: [255, 220, 0],
            run: 1,
        };
        let handed = run(&input, &Cancellation::default()).unwrap();
        assert!(handed.findings >= 1);
        assert_eq!(handed.pictures, handed.findings.min(2));
        assert!(!handed.exported, "revision 0: the opened bytes");
        let manifest: Value =
            serde_json::from_slice(&std::fs::read(&handed.manifest).unwrap()).unwrap();
        assert_eq!(manifest["schema"], SCHEMA);
        let model = std::fs::read(folder.join(&handed.model)).unwrap();
        assert_eq!(model.as_slice(), &asset.document().source()[..]);
        assert_eq!(manifest["model"]["sha256"], sha256(&model));
        let lines = std::fs::read_to_string(folder.join("cards.jsonl")).unwrap();
        assert_eq!(lines.lines().count(), handed.findings);
        // Only what AD cannot repair, by default.
        assert!(
            manifest["findings"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f["repairable_in_ad"] == false)
        );
        let picture = manifest["findings"][0]["picture"].as_str().unwrap();
        assert!(folder.join(picture).exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn model_file_names_are_safe() {
        assert_eq!(file_name("Robot.glb"), "Robot.glb");
        assert_eq!(file_name("a/b:c"), "a_b_c.glb");
        assert_eq!(file_name("..."), "model.glb");
    }
}
