//! ADR-0087 (step 7.2): the motion check of the open model — run in the
//! background, shown in «Параметры» · Animation, given to agents.
use ad_analysis::motion::{MotionFinding, MotionReport, Settings, Severity};
use egui::{Color32, RichText};
use serde_json::{Value, json};
use std::sync::Arc;

/// What a background motion check reads.
pub struct MotionInput {
    pub session: Arc<ad_commands::Session>,
    /// None for a model without a skin (a mechanism): its parts are checked.
    pub bones: Option<Arc<crate::bone_map_ui::BoneMapView>>,
}
pub type Motions = crate::worker::Worker<MotionInput, MotionReport>;
pub fn new_motions() -> Motions {
    crate::worker::Worker::new(
        |request: &crate::worker::Request<MotionInput>| {
            let settings = Settings::bundled().map_err(|e| {
                ad_document::AssetError::new(ad_document::ErrorCode::InvalidFormat, e)
            })?;
            let input = &request.input;
            match &input.bones {
                Some(bones) => ad_analysis::motion::check(
                    input.session.document(),
                    &bones.skeleton,
                    &bones.map,
                    settings,
                    &request.cancel,
                ),
                None => {
                    let skeleton = ad_analysis::bones::Skeleton::default();
                    let profile = ad_analysis::bones::Profile::humanoid().map_err(|e| {
                        ad_document::AssetError::new(ad_document::ErrorCode::InvalidFormat, e)
                    })?;
                    let map = ad_analysis::bones::map(&skeleton, profile);
                    ad_analysis::motion::check(
                        input.session.document(),
                        &skeleton,
                        &map,
                        settings,
                        &request.cancel,
                    )
                }
            }
        },
        "Проверка движения прервана внутренней ошибкой",
    )
}

const WARNING: Color32 = Color32::from_rgb(255, 170, 110);
const INFO: Color32 = Color32::from_rgb(140, 185, 240);

fn time(f: &MotionFinding) -> String {
    if f.clip.is_none() {
        "поза покоя".into()
    } else if (f.end - f.start).abs() < 1e-3 {
        format!("{:.2} с", f.start)
    } else {
        format!("{:.2}–{:.2} с", f.start, f.end)
    }
}
fn side(f: &MotionFinding) -> &'static str {
    match f.side {
        Some(ad_analysis::bones::Side::Left) => " · левая",
        Some(ad_analysis::bones::Side::Right) => " · правая",
        _ => "",
    }
}
fn row(ui: &mut egui::Ui, f: &MotionFinding) {
    let color = if f.severity == Severity::Warning {
        WARNING
    } else {
        INFO
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(f.code.code()).color(color).strong());
        ui.label(format!("{}{} · {}", f.code.title(), side(f), time(f)));
    });
    let mut note = f.note.clone();
    if !f.joints.is_empty() {
        note.push_str(&format!(" · {}", f.joints.join(", ")));
    }
    ui.weak(note);
}

/// «Параметры» · Animation: «Проверка движения».
pub fn section(
    ui: &mut egui::Ui,
    icons: &crate::icons::Icons,
    asset: Option<&crate::imports::PreparedAsset>,
    report: Option<&MotionReport>,
    running: bool,
    check: &mut bool,
) {
    if asset.is_none_or(|a| a.document().animation_clips().is_empty()) {
        ui.weak("У модели нет клипов — проверять движение нечем.");
        return;
    }
    ui.horizontal(|ui| {
        let button = ui
            .add_enabled(!running, icons.button(crate::icons::Icon::MotionCheck, 18., "Проверить движение"))
            .on_hover_text("Каждый клип по кадрам (30 в секунду): стопа под полом, висит, скользит, стоит не ровно, ноги перекрещены, кисть в теле, деталь механизма в детали, рывки, незамкнутые циклы. Пол — Y = 0. Модель не меняется.");
        if button.clicked() {
            *check = true;
        }
        if running {
            ui.spinner();
            ui.weak("проверяется…");
        }
    });
    let current = asset.map(|a| (a.document().id(), a.document().revision()));
    let Some(report) = report.filter(|r| Some((r.document, r.revision)) == current) else {
        return;
    };
    let warnings = report
        .findings
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .count();
    let infos = report.findings.len() - warnings;
    ui.label(
        RichText::new(format!(
            "Клипов {} · замечаний {warnings} · сведений {infos} · {} мс",
            report.clips.len(),
            report.millis
        ))
        .color(if warnings > 0 {
            WARNING
        } else {
            Color32::from_rgb(130, 210, 140)
        }),
    );
    for u in &report.uncertainty {
        ui.weak(u);
    }
    for f in report.findings.iter().filter(|f| f.clip.is_none()) {
        row(ui, f);
    }
    for clip in &report.clips {
        let found: Vec<&MotionFinding> = report
            .findings
            .iter()
            .filter(|f| f.clip == Some(clip.clip))
            .collect();
        let title = format!(
            "{}{} · {}",
            clip.name,
            if clip.cycle { " (цикл)" } else { "" },
            if found.is_empty() {
                "чисто".to_owned()
            } else {
                found.len().to_string()
            }
        );
        if found.is_empty() {
            ui.weak(title);
            continue;
        }
        egui::CollapsingHeader::new(title)
            .id_salt(("motion_clip", clip.clip))
            .default_open(false)
            .show(ui, |ui| {
                for f in found {
                    row(ui, f);
                }
            });
    }
}

fn finding_json(f: &MotionFinding, height: f32) -> Value {
    let h = height.max(1e-6);
    json!({
        "rule": f.code.code(),
        "title": f.code.title(),
        "severity": if f.severity == Severity::Warning { "warning" } else { "information" },
        "clip": f.clip,
        "clip_name": f.clip_name,
        "start": f.start,
        "end": f.end,
        "episodes": f.episodes,
        "side": f.side.map(ad_analysis::bones::Side::key),
        "joints": f.joints,
        "value": f.value,
        "value_share_of_height": f.value / h,
        "limit": f.limit,
        "note": f.note,
    })
}

/// The agent's `motion_findings` answer (optionally one clip or rule).
pub fn to_json(report: &MotionReport, clip: Option<&str>, rule: Option<&str>) -> Value {
    let keep = |f: &&MotionFinding| {
        clip.is_none_or(|c| {
            f.clip_name.eq_ignore_ascii_case(c) || f.clip.is_some_and(|i| i.to_string() == c)
        }) && rule.is_none_or(|r| f.code.code().eq_ignore_ascii_case(r))
    };
    json!({
        "height": report.height,
        "clips": report.clips.iter().map(|c| json!({
            "clip": c.clip, "name": c.name, "duration": c.duration, "samples": c.samples, "cycle": c.cycle,
        })).collect::<Vec<_>>(),
        "findings": report.findings.iter().filter(keep).map(|f| finding_json(f, report.height)).collect::<Vec<_>>(),
        "millis": report.millis as u64,
    })
}
