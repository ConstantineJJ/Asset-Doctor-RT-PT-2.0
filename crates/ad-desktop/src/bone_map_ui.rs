//! ADR-0087 §3 (step 7.1): the bone map of the open model — computed once
//! per revision, shown in «Параметры» · Rig and given to agents (`bone_map`).
use ad_analysis::bones::{BoneMap, Confidence, Profile, Side, Skeleton, Verdict};
use egui::{Color32, RichText};
use serde_json::{Value, json};
use std::sync::Arc;

/// The skeleton and its map, of one document revision.
pub struct BoneMapView {
    pub document: ad_document::DocumentId,
    pub revision: u64,
    pub skeleton: Skeleton,
    pub map: BoneMap,
}

/// The bone map of an asset (None: no skin).
pub fn compute(asset: &crate::imports::PreparedAsset) -> Option<Arc<BoneMapView>> {
    let document = asset.document();
    let skeleton = Skeleton::of(document, &ad_document::Cancellation::default()).ok()?;
    if skeleton.joints.is_empty() {
        return None;
    }
    let profile = Profile::humanoid().ok()?;
    let map = ad_analysis::bones::map(&skeleton, profile);
    eprintln!(
        "bone_map joints={} mapped={} verdict={:?} missing={} unmapped={}",
        map.joints,
        map.mapped.len(),
        map.verdict,
        map.missing.len(),
        map.unmapped.len()
    );
    Some(Arc::new(BoneMapView {
        document: document.id(),
        revision: document.revision(),
        skeleton,
        map,
    }))
}

fn confidence_color(c: Confidence) -> Color32 {
    match c {
        Confidence::Name => Color32::from_rgb(130, 210, 140),
        Confidence::Chain | Confidence::Position => Color32::from_rgb(140, 185, 240),
        Confidence::Helper | Confidence::Topology => Color32::from_rgb(255, 190, 120),
    }
}
fn bone_title(profile: Option<&Profile>, bone: &str, side: Side) -> String {
    let title = profile
        .and_then(|p| p.bone(bone))
        .map_or_else(|| bone.to_owned(), |b| b.title.clone());
    match side {
        Side::Center => title,
        _ => format!("{title} ({})", side.label()),
    }
}

/// «Параметры» · Rig: the bone map.
pub fn section(ui: &mut egui::Ui, view: Option<&BoneMapView>) {
    let Some(view) = view else {
        ui.weak("У модели нет скелета со скином — таблицы костей нет.");
        return;
    };
    let map = &view.map;
    let profile = Profile::humanoid().ok();
    let (verdict, color) = match map.verdict {
        Verdict::Full => ("полное соответствие", Color32::from_rgb(130, 210, 140)),
        Verdict::Partial => ("частичное соответствие", Color32::from_rgb(255, 190, 120)),
        Verdict::None => ("не похоже", Color32::from_rgb(170, 176, 190)),
    };
    ui.label(RichText::new(format!("Профиль «{}»: {verdict}", map.title)).color(color))
        .on_hover_text("Какая кость модели — таз, стопа, кисть… На этой таблице стоят проверки движения (ADR-0087).");
    ui.weak(format!(
        "Суставов {} · сопоставлено {} · доп. позвонков {} · вспомогательных {} · не сопоставлено {}",
        map.joints,
        map.mapped.len(),
        map.spine_extra.len(),
        map.auxiliary.len(),
        map.unmapped.len()
    ));
    if !map.missing.is_empty() {
        let missing: Vec<String> = map
            .missing
            .iter()
            .map(|(b, s)| bone_title(profile, b, *s))
            .collect();
        ui.colored_label(
            Color32::from_rgb(255, 190, 120),
            format!("Не найдено: {}", missing.join(", ")),
        );
    }
    for note in &map.notes {
        ui.colored_label(Color32::from_rgb(255, 190, 120), note);
    }
    egui::CollapsingHeader::new(format!("Сопоставление · {}", map.mapped.len()))
        .id_salt("bone_map_rows")
        .default_open(false)
        .show(ui, |ui| {
            egui::Grid::new("bone_map_grid")
                .num_columns(3)
                .spacing([10., 3.])
                .striped(true)
                .show(ui, |ui| {
                    for m in &map.mapped {
                        ui.label(bone_title(profile, &m.bone, m.side));
                        ui.label(&m.name);
                        ui.label(
                            RichText::new(m.confidence.label())
                                .color(confidence_color(m.confidence)),
                        );
                        ui.end_row();
                    }
                });
        });
    if !map.unmapped.is_empty() {
        egui::CollapsingHeader::new(format!("Не сопоставлены · {}", map.unmapped.len()))
            .id_salt("bone_map_unmapped")
            .default_open(false)
            .show(ui, |ui| {
                for (j, why) in &map.unmapped {
                    let name = view
                        .skeleton
                        .joints
                        .get(*j)
                        .map_or("?", |j| j.name.as_str());
                    ui.label(format!("{name} — {why}"));
                }
            });
    }
}

/// The agent's `bone_map` answer.
pub fn to_json(view: &BoneMapView) -> Value {
    let map = &view.map;
    let name = |j: usize| view.skeleton.joints.get(j).map(|j| j.name.clone());
    json!({
        "profile": map.profile,
        "verdict": match map.verdict { Verdict::Full => "full", Verdict::Partial => "partial", Verdict::None => "none" },
        "joints": map.joints,
        "mapped": map.mapped.iter().map(|m| json!({
            "bone": m.bone, "side": m.side.key(), "joint": m.name, "node": m.node.0,
            "confidence": m.confidence.key(),
        })).collect::<Vec<_>>(),
        "spine_extra": map.spine_extra.iter().filter_map(|j| name(*j)).collect::<Vec<_>>(),
        "auxiliary": map.auxiliary.iter().filter_map(|j| name(*j)).collect::<Vec<_>>(),
        "unmapped": map.unmapped.iter().map(|(j, why)| json!({"joint": name(*j), "reason": why})).collect::<Vec<_>>(),
        "missing": map.missing.iter().map(|(b, s)| json!({"bone": b, "side": s.key()})).collect::<Vec<_>>(),
        "notes": map.notes,
    })
}

#[cfg(test)]
mod tests {
    /// Calibration on the owner's models (not run by default): the file
    /// named by AD_CALIBRATION_LIST holds one GLB path per line.
    #[test]
    #[ignore]
    fn bone_map_calibration() {
        let Ok(list) = std::env::var("AD_CALIBRATION_LIST") else {
            return;
        };
        let profile = ad_analysis::bones::Profile::humanoid().unwrap();
        for path in std::fs::read_to_string(list)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
        {
            let asset = match crate::imports::prepare(&crate::worker::Request {
                ticket: 1,
                input: std::path::PathBuf::from(path.trim()),
                cancel: ad_document::Cancellation::default(),
            }) {
                Ok(asset) => asset,
                Err(error) => {
                    println!("SKIP {path}: {error}");
                    continue;
                }
            };
            let skeleton = ad_analysis::bones::Skeleton::of(
                asset.document(),
                &ad_document::Cancellation::default(),
            )
            .unwrap();
            let map = ad_analysis::bones::map(&skeleton, profile);
            let name = std::path::Path::new(path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string();
            println!(
                "{name}: joints={} verdict={:?} mapped={} extra_spine={} aux={} unmapped={} missing={:?} notes={:?}",
                map.joints,
                map.verdict,
                map.mapped.len(),
                map.spine_extra.len(),
                map.auxiliary.len(),
                map.unmapped.len(),
                map.missing
                    .iter()
                    .map(|(b, s)| format!("{b}:{}", s.key()))
                    .collect::<Vec<_>>(),
                map.notes
            );
            let topo: Vec<String> = map
                .mapped
                .iter()
                .filter(|m| m.confidence != ad_analysis::bones::Confidence::Name)
                .map(|m| {
                    format!(
                        "{}:{}={}({})",
                        m.bone,
                        m.side.key(),
                        m.name,
                        m.confidence.key()
                    )
                })
                .collect();
            println!("   non-name: {topo:?}");
            if std::env::var("AD_CALIBRATION_JOINTS").is_ok_and(|n| name.contains(&n)) {
                for j in &skeleton.joints {
                    println!("   joint {} rest={:?}", j.name, j.rest);
                }
            }
            let un: Vec<&str> = map
                .unmapped
                .iter()
                .take(12)
                .map(|(j, _)| skeleton.joints[*j].name.as_str())
                .collect();
            println!("   unmapped: {un:?}");
        }
    }

    /// Motion check calibration on the owner's models (not run by default).
    #[test]
    #[ignore]
    fn motion_calibration() {
        let Ok(list) = std::env::var("AD_CALIBRATION_LIST") else {
            return;
        };
        let profile = ad_analysis::bones::Profile::humanoid().unwrap();
        let settings = ad_analysis::motion::Settings::bundled().unwrap();
        let cancel = ad_document::Cancellation::default();
        for path in std::fs::read_to_string(list)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
        {
            let Ok(asset) = crate::imports::prepare(&crate::worker::Request {
                ticket: 1,
                input: std::path::PathBuf::from(path.trim()),
                cancel: cancel.clone(),
            }) else {
                continue;
            };
            if asset.document().animation_clips().is_empty() {
                continue;
            }
            let skeleton = ad_analysis::bones::Skeleton::of(asset.document(), &cancel).unwrap();
            let map = ad_analysis::bones::map(&skeleton, profile);
            let report =
                ad_analysis::motion::check(asset.document(), &skeleton, &map, settings, &cancel)
                    .unwrap();
            let name = std::path::Path::new(path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string();
            println!(
                "{name}: clips={} height={:.3} ms={} findings={} uncertainty={:?}",
                report.clips.len(),
                report.height,
                report.millis,
                report.findings.len(),
                report.uncertainty
            );
            let mut counts = std::collections::BTreeMap::new();
            for f in &report.findings {
                *counts
                    .entry((f.code.code(), format!("{:?}", f.severity)))
                    .or_insert(0) += 1;
            }
            println!("   by code: {counts:?}");
            for f in report.findings.iter().take(
                std::env::var("AD_CALIBRATION_TOP")
                    .ok()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(6),
            ) {
                println!(
                    "   {} {:?} «{}» {:.2}-{:.2}s side={:?} joints={:?} — {}",
                    f.code.code(),
                    f.severity,
                    f.clip_name,
                    f.start,
                    f.end,
                    f.side,
                    f.joints,
                    f.note
                );
            }
        }
    }
}
