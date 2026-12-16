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

    /// Calibration picture (not run by default): AD_MOTION_PICTURE =
    /// "model.glb|clip name part|seconds|out.png" — the posed model.
    #[test]
    #[ignore]
    fn motion_picture() {
        let Ok(spec) = std::env::var("AD_MOTION_PICTURE") else {
            return;
        };
        let parts: Vec<&str> = spec.split('|').collect();
        let cancel = ad_document::Cancellation::default();
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::PathBuf::from(parts[0]),
            cancel: cancel.clone(),
        })
        .unwrap();
        let document = asset.document();
        let clip = document
            .animation_clips()
            .iter()
            .position(|c| c.name.contains(parts[1]))
            .unwrap();
        let time: f32 = parts[2].parse().unwrap();
        let scene = document
            .view()
            .animated_snapshot(
                clip,
                time,
                None,
                ad_document::ImportLimits::default(),
                &cancel,
            )
            .unwrap();
        let focus = crate::finding_focus::Focus {
            document: document.id(),
            revision: document.revision(),
            mesh: ad_document::MeshId(0),
            title: String::new(),
            count: 0,
            fetched: 0,
            drawn: 0,
            instances: 0,
            segments: Vec::new(),
            points: Vec::new(),
            bounds: None,
        };
        for (suffix, back) in [("front", [0., 0.1, 1.]), ("side", [1., 0.1, 0.])] {
            let shot = crate::snapshot::render_from(
                &scene,
                &focus,
                back,
                [255, 220, 0],
                520,
                640,
                &cancel,
            )
            .unwrap();
            let out = parts[3].replace(".png", &format!("-{suffix}.png"));
            std::fs::write(out, crate::snapshot::png(&shot).unwrap()).unwrap();
        }
        println!(
            "picture clip={} t={time}",
            document.animation_clips()[clip].name
        );
        // Ground truth: hand vertices inside the rest of the mesh (ray parity).
        let view = document.view();
        let layout = view
            .skin_layout_without_morphs(ad_document::ImportLimits::default(), &cancel)
            .unwrap()
            .unwrap();
        let skeleton = ad_analysis::bones::Skeleton::of(document, &cancel).unwrap();
        let map =
            ad_analysis::bones::map(&skeleton, ad_analysis::bones::Profile::humanoid().unwrap());
        let rig = document.rig();
        let owner: Vec<Option<ad_document::NodeId>> = layout
            .vertices
            .iter()
            .map(|v| {
                let (k, w) = v
                    .weights
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.total_cmp(b.1))?;
                (*w >= 0.5)
                    .then(|| layout.slot_node(v.slots[k], rig))
                    .flatten()
            })
            .collect();
        for side in [
            ad_analysis::bones::Side::Left,
            ad_analysis::bones::Side::Right,
        ] {
            let Some(hand) = map.get("hand", side) else {
                continue;
            };
            let under: Vec<ad_document::NodeId> = (0..skeleton.joints.len())
                .filter(|&j| {
                    let mut at = Some(j);
                    while let Some(i) = at {
                        if i == hand.joint {
                            return true;
                        }
                        at = skeleton.joints[i].parent;
                    }
                    false
                })
                .map(|j| skeleton.joints[j].node)
                .collect();
            let is_hand = |v: usize| owner[v].is_some_and(|n| under.contains(&n));
            let hand_verts: Vec<usize> =
                (0..layout.vertices.len()).filter(|&v| is_hand(v)).collect();
            let pos = &scene.positions;
            let mut inside = 0;
            for &v in &hand_verts {
                let p = pos[v];
                let mut crossings = 0;
                for tri in scene.indices.as_chunks::<3>().0 {
                    let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                    if is_hand(a) && is_hand(b) && is_hand(c) {
                        continue;
                    }
                    let (pa, pb, pc) = (pos[a], pos[b], pos[c]);
                    let d = |u: [f32; 3], w: [f32; 3]| {
                        (u[1] - p[1]) * (w[2] - p[2]) - (u[2] - p[2]) * (w[1] - p[1])
                    };
                    let (s1, s2, s3) = (d(pa, pb), d(pb, pc), d(pc, pa));
                    if !((s1 > 0. && s2 > 0. && s3 > 0.) || (s1 < 0. && s2 < 0. && s3 < 0.)) {
                        continue;
                    }
                    let n = [
                        (pb[1] - pa[1]) * (pc[2] - pa[2]) - (pb[2] - pa[2]) * (pc[1] - pa[1]),
                        (pb[2] - pa[2]) * (pc[0] - pa[0]) - (pb[0] - pa[0]) * (pc[2] - pa[2]),
                        (pb[0] - pa[0]) * (pc[1] - pa[1]) - (pb[1] - pa[1]) * (pc[0] - pa[0]),
                    ];
                    if n[0].abs() < 1e-12 {
                        continue;
                    }
                    let x = pa[0] + (n[1] * (pa[1] - p[1]) + n[2] * (pa[2] - p[2])) / n[0];
                    if x > p[0] {
                        crossings += 1;
                    }
                }
                if crossings % 2 == 1 {
                    inside += 1;
                }
            }
            println!(
                "truth side={side:?} hand_vertices={} inside_mesh={inside} ({:.0}%)",
                hand_verts.len(),
                inside as f32 * 100. / hand_verts.len().max(1) as f32
            );
        }
    }
}
