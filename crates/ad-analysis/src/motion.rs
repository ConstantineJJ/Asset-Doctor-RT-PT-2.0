//! ADR-0087 §2, §4 (step 7.2): the motion check. Each clip is sampled on a
//! uniform grid; at every sample the feet are skinned exactly as the
//! renderer does (only their vertices, `skin_reference`) and every joint's
//! world position is read from the same pose. The rules then work on these
//! tracks, so keyed, procedural and IK motion are judged the same way.
//!
//! Limits are shares of the model's rest height (`assets/skeletons/
//! motion.json`); the floor is AD's floor, Y = 0 (owner 2026-12-16).
use crate::bones::{BoneMap, Side, Skeleton};
use ad_document::{AssetDocument, AssetResult, Cancellation, ImportLimits, NodeId};
use serde_json::Value;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MotionCode {
    /// M001: a foot under the floor.
    UnderFloor,
    /// M002: a still foot above the floor.
    Floating,
    /// M003: a planted foot sliding.
    Sliding,
    /// M004: a planted, still foot not flat.
    NotFlat,
    /// M005: the legs crossed (or through each other).
    LegsCross,
    /// M006: a hand inside the body.
    HandInBody,
    /// M007: a part of a mechanism inside another.
    PartInPart,
    /// M008: a pose jump between neighbouring samples.
    Jerk,
    /// M009: a cycle whose last pose is not its first.
    OpenLoop,
    /// M010: the rest pose is not on the floor.
    RestOffFloor,
}
impl MotionCode {
    pub fn code(self) -> &'static str {
        match self {
            Self::UnderFloor => "M001",
            Self::Floating => "M002",
            Self::Sliding => "M003",
            Self::NotFlat => "M004",
            Self::LegsCross => "M005",
            Self::HandInBody => "M006",
            Self::PartInPart => "M007",
            Self::Jerk => "M008",
            Self::OpenLoop => "M009",
            Self::RestOffFloor => "M010",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::UnderFloor => "Стопа под полом",
            Self::Floating => "Стопа висит над полом",
            Self::Sliding => "Опорная стопа скользит",
            Self::NotFlat => "Опорная стопа стоит не ровно",
            Self::LegsCross => "Ноги перекрещены",
            Self::HandInBody => "Кисть в теле",
            Self::PartInPart => "Деталь в детали",
            Self::Jerk => "Рывок",
            Self::OpenLoop => "Цикл не замкнут",
            Self::RestOffFloor => "Поза покоя не на полу",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// Always an error.
    Warning,
    /// An error unless intended.
    Information,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MotionFinding {
    pub code: MotionCode,
    pub severity: Severity,
    /// None for the rest pose.
    pub clip: Option<usize>,
    pub clip_name: String,
    /// Seconds.
    pub start: f32,
    pub end: f32,
    pub side: Option<Side>,
    /// The joints concerned (names).
    pub joints: Vec<String>,
    /// The measured value (model units) and the limit it broke.
    pub value: f32,
    pub limit: f32,
    pub note: String,
    /// Every episode merged into this finding: (start, end) seconds.
    pub episodes: Vec<(f32, f32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClipSummary {
    pub clip: usize,
    pub name: String,
    pub duration: f32,
    pub samples: usize,
    pub cycle: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MotionReport {
    pub document: ad_document::DocumentId,
    pub revision: u64,
    /// Rest height (model units): every limit is a share of it.
    pub height: f32,
    pub clips: Vec<ClipSummary>,
    pub findings: Vec<MotionFinding>,
    /// What the check could not see.
    pub uncertainty: Vec<String>,
    pub millis: u128,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    pub rest_floor: f32,
    pub under_floor: f32,
    pub contact: f32,
    pub floating: f32,
    pub still_speed: f32,
    pub still_samples: usize,
    pub slide: f32,
    pub tilt: f32,
    pub jerk_factor: f32,
    pub jerk_min: f32,
    pub loop_gap: f32,
    /// M006: how much deeper than at rest a hand may go into the body.
    pub inside: f32,
    /// M005: how far the feet may swap sides.
    pub cross: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub fps: f32,
    pub max_samples: usize,
    pub cycle_words: Vec<String>,
    pub limits: Limits,
}
impl Settings {
    pub fn parse(text: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if v["schema"] != "ad.motion/1" {
            return Err("not an ad.motion/1 file".into());
        }
        let l = &v["limits"];
        let f = |k: &str| {
            l[k].as_f64()
                .map(|x| x as f32)
                .filter(|x| x.is_finite() && *x >= 0.)
                .ok_or_else(|| format!("limits.{k} must be a number"))
        };
        Ok(Self {
            fps: v["fps"].as_f64().unwrap_or(30.).clamp(1., 240.) as f32,
            max_samples: v["max_samples"].as_u64().unwrap_or(240).clamp(2, 4096) as usize,
            cycle_words: v["cycle_words"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_lowercase)
                        .collect()
                })
                .unwrap_or_default(),
            limits: Limits {
                rest_floor: f("rest_floor")?,
                under_floor: f("under_floor")?,
                contact: f("contact")?,
                floating: f("floating")?,
                still_speed: f("still_speed")?,
                still_samples: f("still_samples")?.max(2.) as usize,
                slide: f("slide")?,
                tilt: f("tilt")?,
                jerk_factor: f("jerk_factor")?,
                jerk_min: f("jerk_min")?,
                loop_gap: f("loop")?,
                inside: f("inside")?,
                cross: f("cross")?,
            },
        })
    }
    /// The settings bundled with AD.
    pub fn bundled() -> Result<&'static Settings, String> {
        static SETTINGS: OnceLock<Result<Settings, String>> = OnceLock::new();
        SETTINGS
            .get_or_init(|| Settings::parse(include_str!("../../../assets/skeletons/motion.json")))
            .as_ref()
            .map_err(Clone::clone)
    }
    /// A clip treated as a cycle: by its name (owner 2026-12-16).
    pub fn is_cycle(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.cycle_words.iter().any(|w| name.contains(w.as_str()))
    }
}

/// One foot at one sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FootSample {
    /// The lowest point of the foot (Y).
    pub lowest: f32,
    /// Where the sole touches (X, Z): the mean of its lowest vertices.
    pub contact: [f32; 2],
    /// Heel against toe height while the sole is down.
    pub tilt: f32,
    /// How far the part of the sole touching the floor now and at the next
    /// sample moves meanwhile (X, Z); None when no part touches at both
    /// (a roll from heel to toe). Without it the contact point is used.
    pub step: Option<[f32; 2]>,
}

/// One clip sampled: the feet (left, right) and every joint.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub times: Vec<f32>,
    pub feet: [Vec<Option<FootSample>>; 2],
    /// Per joint, per sample: world position.
    pub joints: Vec<Vec<[f32; 3]>>,
    pub names: Vec<String>,
    /// The joint the loop is measured from (the hips, else a root).
    pub reference: Option<usize>,
    /// Some when the feet carry measured steps (`FootSample::step`); None
    /// lets the rules use the contact point instead.
    pub feet_have_steps: Option<()>,
    /// The body's main joints (mapped, no fingers or helpers): the loop is
    /// judged on them; empty — on every joint.
    pub core: Vec<usize>,
    /// ADR-0087 (7.3): the body at every sample, at rest, and the names of
    /// its capsules.
    pub body: Vec<Option<crate::body::BodySample>>,
    pub body_rest: Option<crate::body::BodySample>,
    pub capsules: Vec<String>,
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}
fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 0.;
    }
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}
/// Runs of consecutive indices where `on` holds: (first, last).
fn runs(n: usize, on: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for i in 0..=n {
        match (start, i < n && on(i)) {
            (None, true) => start = Some(i),
            (Some(s), false) => {
                out.push((s, i - 1));
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// One stance that travelled: side, sample range, velocity, distance.
type Slide = (Side, (usize, usize), [f32; 2], f32);

/// The rules on one sampled clip.
pub fn rules(
    clip: &ClipSummary,
    track: &Track,
    height: f32,
    settings: &Settings,
) -> Vec<MotionFinding> {
    let l = &settings.limits;
    let h = height.max(1e-6);
    let n = track.times.len();
    let mut out = Vec::new();
    let finding = |code: MotionCode,
                   severity,
                   (a, b): (usize, usize),
                   side,
                   joints: Vec<String>,
                   value: f32,
                   limit: f32,
                   note: String| MotionFinding {
        code,
        severity,
        clip: Some(clip.clip),
        clip_name: clip.name.clone(),
        start: track.times.get(a).copied().unwrap_or(0.),
        end: track.times.get(b).copied().unwrap_or(0.),
        side,
        joints,
        value,
        limit,
        note,
        episodes: Vec::new(),
    };
    let dt = |i: usize| {
        (track.times.get(i + 1).copied().unwrap_or(0.) - track.times.get(i).copied().unwrap_or(0.))
            .max(1e-4)
    };
    // (side, sample range, mean velocity, net travel)
    let mut slides: Vec<Slide> = Vec::new();
    for (k, side) in [Side::Left, Side::Right].into_iter().enumerate() {
        let foot = &track.feet[k];
        if foot.iter().all(Option::is_none) {
            continue;
        }
        let at = |i: usize| foot.get(i).copied().flatten();
        // M001: under the floor.
        for (a, b) in runs(n, |i| at(i).is_some_and(|f| f.lowest < -l.under_floor * h)) {
            let depth = (a..=b)
                .filter_map(at)
                .map(|f| -f.lowest)
                .fold(0f32, f32::max);
            out.push(finding(
                MotionCode::UnderFloor,
                Severity::Warning,
                (a, b),
                Some(side),
                Vec::new(),
                depth,
                l.under_floor * h,
                format!("глубже пола на {:.1}% высоты", depth / h * 100.),
            ));
        }
        // Still: the sole hardly moves (horizontally and vertically).
        let speed = |i: usize| -> Option<f32> {
            let (a, b) = (at(i)?, at(i + 1)?);
            let d = ((b.contact[0] - a.contact[0]).powi(2)
                + (b.contact[1] - a.contact[1]).powi(2)
                + (b.lowest - a.lowest).powi(2))
            .sqrt();
            Some(d / dt(i))
        };
        let still = |i: usize| {
            speed(i).is_some_and(|s| s < l.still_speed * h)
                || (i > 0 && speed(i - 1).is_some_and(|s| s < l.still_speed * h))
        };
        let planted = |i: usize| at(i).is_some_and(|f| f.lowest <= l.contact * h);
        // M002: still above the floor.
        for (a, b) in runs(n, |i| {
            still(i) && at(i).is_some_and(|f| f.lowest > l.floating * h)
        }) {
            if b + 1 - a < l.still_samples {
                continue;
            }
            let gap = (a..=b)
                .filter_map(at)
                .map(|f| f.lowest)
                .fold(f32::INFINITY, f32::min);
            out.push(finding(
                MotionCode::Floating,
                Severity::Information,
                (a, b),
                Some(side),
                Vec::new(),
                gap,
                l.floating * h,
                format!(
                    "стоит неподвижно на {:.1}% высоты над полом",
                    gap / h * 100.
                ),
            ));
        }
        // M004: planted and still, but heel and toe at different heights.
        for (a, b) in runs(n, |i| still(i) && planted(i)) {
            if b + 1 - a < l.still_samples {
                continue;
            }
            let tilt = (a..=b).filter_map(at).map(|f| f.tilt).fold(0f32, f32::max);
            if tilt > l.tilt * h {
                out.push(finding(
                    MotionCode::NotFlat,
                    Severity::Information,
                    (a, b),
                    Some(side),
                    Vec::new(),
                    tilt,
                    l.tilt * h,
                    format!("пятка и носок разнятся на {:.1}% высоты", tilt / h * 100.),
                ));
            }
        }
        // M003 candidates: planted, yet the part of the sole on the floor
        // travels (a roll from heel to toe is not a slide).
        let step = |i: usize| -> [f32; 2] {
            match (at(i), at(i + 1)) {
                (Some(f), Some(_)) if f.step.is_some() => f.step.unwrap_or([0.; 2]),
                (Some(f), Some(g)) if f.step.is_none() && track.feet_have_steps.is_none() => {
                    [g.contact[0] - f.contact[0], g.contact[1] - f.contact[1]]
                }
                _ => [0.; 2],
            }
        };
        // A stance lasts a few samples (a swing that skims the floor does
        // not); its net travel counts, so jitter cancels and a real slide
        // adds up.
        for (a, b) in runs(n, planted) {
            if b + 1 - a < l.still_samples {
                continue;
            }
            let mut net = [0f32; 2];
            for i in a..b {
                let d = step(i);
                net = [net[0] + d[0], net[1] + d[1]];
            }
            let len = (net[0] * net[0] + net[1] * net[1]).sqrt();
            if len > l.slide * h {
                let t = (track.times[b] - track.times[a]).max(1e-4);
                slides.push((side, (a, b), [net[0] / t, net[1] / t], len));
            }
        }
    }
    // M003: a treadmill (an in-place cycle: every planted foot travels the
    // same way at the same speed) is information; anything else a warning.
    let treadmill = slides.len() >= 2 && {
        let mean = slides
            .iter()
            .fold([0f32; 2], |m, s| [m[0] + s.2[0], m[1] + s.2[1]]);
        let mlen = (mean[0].powi(2) + mean[1].powi(2)).sqrt() / slides.len() as f32;
        // A walk's speed, not a drift.
        mlen > 0.2 * h
            && slides.iter().all(|s| {
                let len = (s.2[0].powi(2) + s.2[1].powi(2)).sqrt();
                let cos = (s.2[0] * mean[0] + s.2[1] * mean[1])
                    / (len * mlen * slides.len() as f32).max(1e-9);
                cos > 0.85 && (len / mlen - 1.).abs() < 0.5
            })
    };
    for (side, range, velocity, len) in slides {
        out.push(finding(
            MotionCode::Sliding,
            if treadmill {
                Severity::Information
            } else {
                Severity::Warning
            },
            range,
            Some(side),
            Vec::new(),
            len,
            l.slide * h,
            if treadmill {
                format!(
                    "шаг на месте: опорная стопа едет со скоростью {:.0}% высоты в секунду — нормально для клипа без перемещения корня",
                    (velocity[0].powi(2) + velocity[1].powi(2)).sqrt() / h * 100.
                )
            } else {
                format!("проскальзывает на {:.1}% высоты", len / h * 100.)
            },
        ));
    }
    // M006: a hand deeper in the body than it is at rest.
    for (k, side) in [Side::Left, Side::Right].into_iter().enumerate() {
        let base = track
            .body_rest
            .and_then(|b| b.hands[k])
            .map_or(0., |(d, _)| d.max(0.));
        let excess = |i: usize| {
            track
                .body
                .get(i)
                .copied()
                .flatten()
                .and_then(|b| b.hands[k])
                .map(|(d, c)| (d - base, c))
        };
        for (a, b) in runs(n, |i| excess(i).is_some_and(|(e, _)| e > l.inside * h)) {
            if b == a {
                continue; // one sample is a graze, not a pose
            }
            let (worst, capsule) = (a..=b)
                .filter_map(excess)
                .max_by(|x, y| x.0.total_cmp(&y.0))
                .unwrap_or((0., 0));
            out.push(finding(
                MotionCode::HandInBody,
                Severity::Warning,
                (a, b),
                Some(side),
                track.capsules.get(capsule).cloned().into_iter().collect(),
                worst,
                l.inside * h,
                format!(
                    "входит в тело на {:.1}% высоты глубже, чем в покое",
                    worst / h * 100.
                ),
            ));
        }
    }
    // M005: the feet swap sides; through each other when the shins meet.
    let legs = |i: usize| track.body.get(i).copied().flatten().and_then(|b| b.legs);
    for (a, b) in runs(n, |i| {
        legs(i).is_some_and(|(swap, _, _)| swap > l.cross * h)
    }) {
        let worst = (a..=b)
            .filter_map(legs)
            .map(|(s, _, _)| s)
            .fold(0f32, f32::max);
        let through = (a..=b)
            .filter_map(legs)
            .any(|(_, gap, radii)| radii > 0. && gap < radii * 0.5);
        out.push(finding(
            MotionCode::LegsCross,
            if through {
                Severity::Warning
            } else {
                Severity::Information
            },
            (a, b),
            None,
            Vec::new(),
            worst,
            l.cross * h,
            if through {
                format!(
                    "стопы поменялись сторонами на {:.1}% высоты, голени проходят друг сквозь друга",
                    worst / h * 100.
                )
            } else {
                format!(
                    "стопы поменялись сторонами на {:.1}% высоты (если не задумано)",
                    worst / h * 100.
                )
            },
        ));
    }
    // M008: an isolated jump of joints between two samples.
    if n >= 3 {
        let mut spikes: Vec<(usize, Vec<(usize, f32)>)> = Vec::new();
        for (j, path) in track.joints.iter().enumerate() {
            let steps: Vec<f32> = path.windows(2).map(|w| dist(w[0], w[1])).collect();
            let med = median(steps.clone());
            for i in 0..steps.len() {
                let around = steps
                    .get(i.wrapping_sub(1))
                    .copied()
                    .unwrap_or(0.)
                    .max(steps.get(i + 1).copied().unwrap_or(0.));
                if steps[i] > (l.jerk_factor * med).max(l.jerk_min * h) && steps[i] > 3. * around {
                    match spikes.iter_mut().find(|s| s.0 == i) {
                        Some(s) => s.1.push((j, steps[i])),
                        None => spikes.push((i, vec![(j, steps[i])])),
                    }
                }
            }
        }
        for (i, mut joints) in spikes {
            joints.sort_by(|a, b| b.1.total_cmp(&a.1));
            let worst = joints[0].1;
            out.push(finding(
                MotionCode::Jerk,
                Severity::Warning,
                (i, i + 1),
                None,
                joints
                    .iter()
                    .take(5)
                    .filter_map(|(j, _)| track.names.get(*j).cloned())
                    .collect(),
                worst,
                l.jerk_min * h,
                format!(
                    "{} сустав(ов) прыгают за один кадр, до {:.1}% высоты",
                    joints.len(),
                    worst / h * 100.
                ),
            ));
        }
    }
    // M009: a cycle ends where it began (measured from the hips, so a
    // cycle that walks forward still closes).
    if clip.cycle && n >= 2 && !track.joints.is_empty() {
        // From the hips; a mechanism without one: where things are.
        let rel = |j: usize, i: usize| {
            let p = track.joints[j][i];
            let o = track.reference.map_or([0.; 3], |r| track.joints[r][i]);
            [p[0] - o[0], p[1] - o[1], p[2] - o[2]]
        };
        let (mut worst, mut joint) = (0f32, 0);
        let judged: Vec<usize> = if track.core.is_empty() {
            (0..track.joints.len()).collect()
        } else {
            track.core.clone()
        };
        for j in judged {
            let gap = dist(rel(j, 0), rel(j, n - 1));
            if gap > worst {
                (worst, joint) = (gap, j);
            }
        }
        if let Some(r) = track.reference {
            let rise = (track.joints[r][0][1] - track.joints[r][n - 1][1]).abs();
            if rise > worst {
                (worst, joint) = (rise, r);
            }
        }
        if worst > l.loop_gap * h {
            out.push(finding(
                MotionCode::OpenLoop,
                Severity::Information,
                (0, n - 1),
                None,
                track.names.get(joint).cloned().into_iter().collect(),
                worst,
                l.loop_gap * h,
                format!(
                    "последняя поза отличается от первой на {:.1}% высоты",
                    worst / h * 100.
                ),
            ));
        }
    }
    merge(out)
}

/// One finding per (rule, side) of a clip: the worst episode leads, the
/// others are counted (owner's cards stay readable).
fn merge(found: Vec<MotionFinding>) -> Vec<MotionFinding> {
    let mut out: Vec<MotionFinding> = Vec::new();
    for f in found {
        match out.iter_mut().find(|o| {
            o.code == f.code
                && o.side == f.side
                && o.severity == f.severity
                && (f.code != MotionCode::PartInPart || o.joints == f.joints)
        }) {
            None => {
                let mut f = f;
                f.episodes = vec![(f.start, f.end)];
                out.push(f);
            }
            Some(o) => {
                o.episodes.push((f.start, f.end));
                for j in f.joints.iter() {
                    if !o.joints.contains(j) && o.joints.len() < 5 {
                        o.joints.push(j.clone());
                    }
                }
                if f.value > o.value {
                    (o.value, o.note) = (f.value, f.note);
                }
                o.start = o.start.min(f.start);
                o.end = o.end.max(f.end);
            }
        }
    }
    for o in &mut out {
        if o.episodes.len() > 1 {
            let total: f32 = o.episodes.iter().map(|(a, b)| (b - a).max(1. / 30.)).sum();
            o.note = format!(
                "{} · эпизодов {}, всего {:.1} с",
                o.note,
                o.episodes.len(),
                total
            );
        }
    }
    out
}

/// Samples every clip and applies the rules.
pub fn check(
    document: &AssetDocument,
    skeleton: &Skeleton,
    map: &BoneMap,
    settings: &Settings,
    cancel: &Cancellation,
) -> AssetResult<MotionReport> {
    let started = std::time::Instant::now();
    let view = document.view();
    let mut report = MotionReport {
        document: document.id(),
        revision: document.revision(),
        height: 0.,
        clips: Vec::new(),
        findings: Vec::new(),
        uncertainty: Vec::new(),
        millis: 0,
    };
    let Some(layout) = view.skin_layout_without_morphs(ImportLimits::default(), cancel)? else {
        report
            .uncertainty
            .push("модель не раскладывается для скиннинга: проверка движения не выполнена".into());
        return Ok(report);
    };
    if document.morphs().is_some() {
        report
            .uncertainty
            .push("смещения морф-целей не учтены: стопы проверяются по скелету".into());
    }
    let rig = document.rig();
    // Which joint each vertex follows (its largest weight, at least half).
    let owner: Vec<Option<NodeId>> = layout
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
    // The feet: the foot and toes joints with every joint under them.
    let feet: [Vec<usize>; 2] = [Side::Left, Side::Right].map(|side| {
        let roots: Vec<usize> = ["foot", "toes"]
            .iter()
            .filter_map(|b| map.get(b, side).map(|m| m.joint))
            .collect();
        if roots.is_empty() {
            return Vec::new();
        }
        let nodes: Vec<NodeId> = (0..skeleton.joints.len())
            .filter(|&j| {
                let mut at = Some(j);
                let mut steps = 0;
                while let Some(i) = at {
                    if roots.contains(&i) {
                        return true;
                    }
                    at = skeleton.joints[i].parent;
                    steps += 1;
                    if steps > skeleton.joints.len() {
                        break;
                    }
                }
                false
            })
            .map(|j| skeleton.joints[j].node)
            .collect();
        owner
            .iter()
            .enumerate()
            .filter(|(_, o)| o.is_some_and(|n| nodes.contains(&n)))
            .map(|(v, _)| v)
            .collect()
    });
    let foot_joint = [Side::Left, Side::Right].map(|s| map.get("foot", s).map(|m| m.node));
    if feet.iter().all(Vec::is_empty) {
        report
            .uncertainty
            .push("стопы не найдены в таблице костей: правила стоп не применялись".into());
    }
    // The rest pose: the height every limit is measured by, and M010.
    let rest = view.pose_matrices(&layout, None, cancel)?;
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for (i, v) in layout.vertices.iter().enumerate() {
        if i % 8192 == 0 {
            cancel.check()?;
        }
        let y = ad_document::skin_reference(v, &rest).0[1];
        lo = lo.min(y);
        hi = hi.max(y);
    }
    let height = (hi - lo).max(0.);
    report.height = height;
    if height.is_nan() || height <= 1e-6 {
        report
            .uncertainty
            .push("у модели нет высоты в позе покоя".into());
        return Ok(report);
    }
    let l = &settings.limits;
    if lo.abs() > l.rest_floor * height {
        report.findings.push(MotionFinding {
            code: MotionCode::RestOffFloor,
            severity: Severity::Information,
            clip: None,
            clip_name: String::new(),
            start: 0.,
            end: 0.,
            side: None,
            joints: Vec::new(),
            value: lo,
            limit: l.rest_floor * height,
            episodes: Vec::new(),
            note: if lo > 0. {
                format!(
                    "модель стоит выше пола на {:.1}% высоты («На пол» поставит её)",
                    lo / height * 100.
                )
            } else {
                format!(
                    "модель ниже пола на {:.1}% высоты («На пол» поставит её)",
                    -lo / height * 100.
                )
            },
        });
    }
    let body = crate::body::Body::build(skeleton, map, &layout, &owner, &rest);
    let body_rest = (!body.is_empty()).then(|| body.sample(&layout, &rest));
    let capsule_names: Vec<String> = body.capsules.iter().map(|c| c.name.clone()).collect();
    // M007: the rigid parts of a mechanism.
    let msettings = crate::mechanism::Settings::bundled().ok();
    let (parts, too_big) = msettings.map_or((Vec::new(), Vec::new()), |s| {
        crate::mechanism::parts(document, s)
    });
    if !too_big.is_empty() {
        report.uncertainty.push(format!(
            "крупные детали не проверялись на «деталь в детали»: {}",
            too_big
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let world = |m: &[[[f32; 4]; 4]], node: NodeId| {
        m.get(node.0)
            .map_or(glam::Mat4::IDENTITY, glam::Mat4::from_cols_array_2d)
    };
    let part_rest: Vec<glam::Mat4> = parts.iter().map(|p| world(&rest, p.node)).collect();
    // A mechanism without a skeleton: its parts are the points followed
    // (jerks, cycles).
    let by_parts = skeleton.joints.is_empty();
    let reference = if by_parts {
        None
    } else {
        map.get("hips", Side::Center)
            .map(|m| m.joint)
            .or_else(|| skeleton.joints.iter().position(|j| j.parent.is_none()))
    };
    let names: Vec<String> = if by_parts {
        parts.iter().map(|p| p.name.clone()).collect()
    } else {
        skeleton.joints.iter().map(|j| j.name.clone()).collect()
    };
    let core: Vec<usize> = map
        .mapped
        .iter()
        .filter(|m| {
            !["thumb", "index", "middle", "ring", "little"]
                .iter()
                .any(|f| m.bone.starts_with(f))
        })
        .map(|m| m.joint)
        .collect();
    let mut capped = 0;
    for (c, clip) in document.animation_clips().iter().enumerate() {
        cancel.check()?;
        let duration = clip.duration.max(0.);
        let wanted = (duration * settings.fps).floor() as usize + 1;
        let n = wanted.clamp(1, settings.max_samples);
        if wanted > settings.max_samples {
            capped += 1;
        }
        let summary = ClipSummary {
            clip: c,
            name: clip.name.clone(),
            duration,
            samples: n,
            cycle: settings.is_cycle(&clip.name),
        };
        let mut track = Track {
            times: (0..n)
                .map(|i| {
                    if n > 1 {
                        duration * i as f32 / (n - 1) as f32
                    } else {
                        0.
                    }
                })
                .collect(),
            joints: vec![Vec::with_capacity(n); names.len()],
            names: names.clone(),
            reference,
            feet_have_steps: Some(()),
            core: core.clone(),
            body_rest,
            capsules: capsule_names.clone(),
            ..Track::default()
        };
        // The sole points of each sample (at most 256 per foot, the same
        // vertices every time) give the steps of the part on the floor.
        let mut soles: [Vec<Vec<[f32; 3]>>; 2] = [Vec::new(), Vec::new()];
        let mut part_worlds: Vec<Vec<glam::Mat4>> = Vec::new();
        for &t in &track.times.clone() {
            cancel.check()?;
            let m = view.pose_matrices(&layout, Some((c, t, None)), cancel)?;
            if by_parts {
                for (j, part) in parts.iter().enumerate() {
                    let w = world(&m, part.node);
                    track.joints[j].push(w.w_axis.truncate().to_array());
                }
            } else {
                for (j, joint) in skeleton.joints.iter().enumerate() {
                    let w = m.get(joint.node.0).copied().unwrap_or([[0.; 4]; 4]);
                    track.joints[j].push([w[3][0], w[3][1], w[3][2]]);
                }
            }
            if parts.len() >= 2 {
                part_worlds.push(parts.iter().map(|p| world(&m, p.node)).collect());
            }
            track
                .body
                .push((!body.is_empty()).then(|| body.sample(&layout, &m)));
            for k in 0..2 {
                let (sample, points) = foot_sample(
                    &feet[k],
                    &layout,
                    &m,
                    foot_joint[k]
                        .and_then(|n| m.get(n.0))
                        .map(|w| [w[3][0], w[3][1], w[3][2]]),
                    height,
                );
                track.feet[k].push(sample);
                soles[k].push(points);
            }
        }
        let band = settings.limits.contact * height * 0.5;
        for k in 0..2 {
            for i in 0..track.times.len().saturating_sub(1) {
                let (Some(a), Some(b)) = (track.feet[k][i], track.feet[k][i + 1]) else {
                    continue;
                };
                let (pa, pb) = (&soles[k][i], &soles[k][i + 1]);
                let mut dx = Vec::new();
                let mut dz = Vec::new();
                for (p, q) in pa.iter().zip(pb) {
                    if p[1] <= a.lowest + band && q[1] <= b.lowest + band {
                        dx.push(q[0] - p[0]);
                        dz.push(q[2] - p[2]);
                    }
                }
                if let Some(f) = track.feet[k][i].as_mut() {
                    f.step = (!dx.is_empty()).then(|| [median(dx), median(dz)]);
                }
            }
        }
        report
            .findings
            .extend(rules(&summary, &track, height, settings));
        if let Some(ms) = msettings {
            let mut found = part_findings(
                &summary,
                &track.times,
                &parts,
                &part_rest,
                &part_worlds,
                ms,
                cancel,
            )?;
            if found.len() > ms.shown_per_clip {
                found.sort_by(|a, b| b.value.total_cmp(&a.value));
                let hidden = found.len() - ms.shown_per_clip;
                found.truncate(ms.shown_per_clip);
                report.uncertainty.push(format!(
                    "клип «{}»: показаны {} худших пар «деталь в детали», ещё {hidden} не показаны",
                    summary.name, ms.shown_per_clip
                ));
            }
            report.findings.extend(found);
        }
        report.clips.push(summary);
    }
    if capped > 0 {
        report.uncertainty.push(format!(
            "{capped} клип(ов) длиннее {} кадров: проверены с шагом крупнее 1/{} с",
            settings.max_samples, settings.fps
        ));
    }
    if report.clips.is_empty() {
        report
            .uncertainty
            .push("у модели нет клипов: проверена только поза покоя".into());
    }
    report.millis = started.elapsed().as_millis();
    Ok(report)
}

/// M007 on one clip: pairs of parts that move against each other and go
/// further into each other than at rest (allowed pairs skipped).
fn part_findings(
    clip: &ClipSummary,
    times: &[f32],
    parts: &[crate::mechanism::Part],
    rest: &[glam::Mat4],
    worlds: &[Vec<glam::Mat4>],
    settings: &crate::mechanism::Settings,
    cancel: &Cancellation,
) -> AssetResult<Vec<MotionFinding>> {
    use crate::mechanism::{inside, points, world_bounds};
    let mut out = Vec::new();
    if parts.len() < 2 || worlds.is_empty() {
        return Ok(out);
    }
    let overlap = |a: (glam::Vec3, glam::Vec3), b: (glam::Vec3, glam::Vec3)| {
        a.0.cmple(b.1).all() && b.0.cmple(a.1).all()
    };
    let moved = |i: usize, j: usize| {
        let base = worlds[0][j].inverse() * worlds[0][i];
        worlds.iter().any(|w| {
            let rel = w[j].inverse() * w[i];
            !rel.abs_diff_eq(base, 1e-4)
        })
    };
    let mut pairs = 0;
    for i in 0..parts.len() {
        for j in 0..parts.len() {
            if i == j || settings.allows(&parts[i].name, &parts[j].name) || !moved(i, j) {
                continue;
            }
            pairs += 1;
            if pairs > 2000 {
                return Ok(out);
            }
            cancel.check()?;
            let n = points(&parts[i]).max(1) as f32;
            let at_rest = inside(&parts[i], &rest[i], &parts[j], &rest[j].inverse()) as f32 / n;
            let share: Vec<f32> = worlds
                .iter()
                .map(|w| {
                    if overlap(
                        world_bounds(&parts[i], &w[i]),
                        world_bounds(&parts[j], &w[j]),
                    ) {
                        inside(&parts[i], &w[i], &parts[j], &w[j].inverse()) as f32 / n
                    } else {
                        0.
                    }
                })
                .collect();
            let deeper = |k: usize| share[k] - at_rest > settings.part_inside;
            let mut episodes = Vec::new();
            let mut worst = 0f32;
            for (a, b) in runs(share.len(), deeper) {
                if b == a {
                    continue;
                }
                episodes.push((times[a], times[b]));
                worst = (a..=b).map(|k| share[k] - at_rest).fold(worst, f32::max);
            }
            if let (Some(first), Some(last)) = (episodes.first(), episodes.last()) {
                out.push(MotionFinding {
                    code: MotionCode::PartInPart,
                    severity: Severity::Warning,
                    clip: Some(clip.clip),
                    clip_name: clip.name.clone(),
                    start: first.0,
                    end: last.1,
                    side: None,
                    joints: vec![parts[i].name.clone(), parts[j].name.clone()],
                    value: worst,
                    limit: settings.part_inside,
                    note: format!(
                        "«{}» входит в «{}»: {:.0}% её точек глубже, чем в покое{}{}",
                        parts[i].name,
                        parts[j].name,
                        worst * 100.,
                        if episodes.len() > 1 {
                            format!(" · эпизодов {}", episodes.len())
                        } else {
                            String::new()
                        },
                        if crate::mechanism::twin(&parts[i].name, &parts[j].name) {
                            " · похоже на двойника детали (копия с .001): одна движется, другая нет"
                        } else {
                            ""
                        }
                    ),
                    episodes,
                });
            }
        }
    }
    Ok(out)
}

/// The foot's lowest point, contact and heel/toe tilt in one pose, and up
/// to 256 of its vertices (the same ones every sample).
fn foot_sample(
    vertices: &[usize],
    layout: &ad_document::SkinLayout,
    matrices: &[[[f32; 4]; 4]],
    joint: Option<[f32; 3]>,
    height: f32,
) -> (Option<FootSample>, Vec<[f32; 3]>) {
    if vertices.is_empty() {
        return (None, Vec::new());
    }
    let points: Vec<[f32; 3]> = vertices
        .iter()
        .map(|&v| ad_document::skin_reference(&layout.vertices[v], matrices).0)
        .collect();
    let lowest = points.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
    let sole: Vec<&[f32; 3]> = points
        .iter()
        .filter(|p| p[1] <= lowest + height * 0.005)
        .collect();
    let contact = [
        sole.iter().map(|p| p[0]).sum::<f32>() / sole.len() as f32,
        sole.iter().map(|p| p[2]).sum::<f32>() / sole.len() as f32,
    ];
    // Heel and toe: the foot's far ends along its length from the ankle.
    let tilt = joint.map_or(0., |ankle| {
        let far = points
            .iter()
            .max_by(|a, b| {
                let d = |p: &[f32; 3]| (p[0] - ankle[0]).powi(2) + (p[2] - ankle[2]).powi(2);
                d(a).total_cmp(&d(b))
            })
            .copied()
            .unwrap_or(ankle);
        let dir = [far[0] - ankle[0], far[2] - ankle[2]];
        let len2 = (dir[0] * dir[0] + dir[1] * dir[1]).max(1e-12);
        let along = |p: &[f32; 3]| ((p[0] - ankle[0]) * dir[0] + (p[2] - ankle[2]) * dir[1]) / len2;
        let low = |keep: &dyn Fn(f32) -> bool| {
            points
                .iter()
                .filter(|p| keep(along(p)))
                .map(|p| p[1])
                .fold(f32::INFINITY, f32::min)
        };
        let (heel, toe) = (low(&|a| a < 0.15), low(&|a| a > 0.7));
        if heel.is_finite() && toe.is_finite() {
            (heel - toe).abs()
        } else {
            0.
        }
    });
    let stride = points.len().div_ceil(256).max(1);
    let kept = points.iter().step_by(stride).copied().collect();
    (
        Some(FootSample {
            lowest,
            contact,
            tilt,
            step: None,
        }),
        kept,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> &'static Settings {
        Settings::bundled().unwrap()
    }
    fn clip(cycle: bool) -> ClipSummary {
        ClipSummary {
            clip: 0,
            name: "walk".into(),
            duration: 1.,
            samples: 31,
            cycle,
        }
    }
    /// A clip of 31 samples over a second; `foot(i)` per side, two joints
    /// (hips, hand) moving by `joint(i)`.
    fn track(
        foot: impl Fn(usize, usize) -> Option<FootSample>,
        joint: impl Fn(usize, usize) -> [f32; 3],
    ) -> Track {
        let n = 31;
        Track {
            times: (0..n).map(|i| i as f32 / 30.).collect(),
            feet: [0, 1].map(|k| (0..n).map(|i| foot(k, i)).collect()),
            joints: (0..2)
                .map(|j| (0..n).map(|i| joint(j, i)).collect())
                .collect(),
            names: vec!["hips".into(), "hand".into()],
            reference: Some(0),
            feet_have_steps: None,
            core: Vec::new(),
            body: Vec::new(),
            body_rest: None,
            capsules: Vec::new(),
        }
    }
    fn on_floor(x: f32) -> Option<FootSample> {
        Some(FootSample {
            lowest: 0.,
            contact: [x, 0.],
            tilt: 0.,
            step: None,
        })
    }
    fn codes(f: &[MotionFinding]) -> Vec<(&'static str, Severity)> {
        f.iter().map(|f| (f.code.code(), f.severity)).collect()
    }

    #[test]
    fn the_bundled_settings_parse_and_name_cycles() {
        let s = settings();
        assert_eq!(s.fps, 30.);
        assert!(s.is_cycle("mixamo.com|Walking_InPlace"));
        assert!(s.is_cycle("idle_neutral"));
        assert!(!s.is_cycle("front_kick_01"));
    }

    #[test]
    fn a_clean_stance_has_no_findings() {
        let t = track(|k, _| on_floor(k as f32 * 0.2), |j, _| [0., j as f32, 0.]);
        assert!(rules(&clip(true), &t, 1.8, settings()).is_empty());
    }

    #[test]
    fn a_foot_under_the_floor_and_a_floating_foot_are_found() {
        let t = track(
            |k, i| {
                Some(FootSample {
                    lowest: if k == 0 && (10..15).contains(&i) {
                        -0.05
                    } else if k == 1 {
                        0.2
                    } else {
                        0.
                    },
                    contact: [k as f32 * 0.2, 0.],
                    tilt: 0.,
                    step: None,
                })
            },
            |j, _| [0., j as f32, 0.],
        );
        let f = rules(&clip(false), &t, 1.8, settings());
        let under: Vec<_> = f
            .iter()
            .filter(|f| f.code == MotionCode::UnderFloor)
            .collect();
        assert_eq!(under.len(), 1);
        assert_eq!(under[0].side, Some(Side::Left));
        assert!((under[0].value - 0.05).abs() < 1e-6);
        assert!((under[0].start - 10. / 30.).abs() < 1e-5);
        assert!(
            f.iter()
                .any(|f| f.code == MotionCode::Floating && f.side == Some(Side::Right))
        );
    }

    #[test]
    fn one_sliding_foot_is_a_warning_a_treadmill_is_information() {
        // Left planted foot slides 0.2 forward; the right stays.
        let slide = track(
            |k, i| on_floor(if k == 0 { i as f32 * 0.2 / 30. } else { 0.3 }),
            |j, _| [0., j as f32, 0.],
        );
        assert_eq!(
            codes(&rules(&clip(false), &slide, 1.8, settings())),
            [("M003", Severity::Warning)]
        );
        // Both feet travel backwards together: a walk in place.
        let treadmill = track(
            |k, i| on_floor(k as f32 * 0.2 - i as f32 * 0.6 / 30.),
            |j, _| [0., j as f32, 0.],
        );
        let f = rules(&clip(false), &treadmill, 1.8, settings());
        assert_eq!(f.len(), 2);
        // A slow drift of both feet is no walk in place: a warning.
        let drift = track(
            |k, i| on_floor(k as f32 * 0.2 - i as f32 * 0.07 / 30.),
            |j, _| [0., j as f32, 0.],
        );
        assert!(
            rules(&clip(false), &drift, 1.8, settings())
                .iter()
                .all(|f| f.severity == Severity::Warning)
        );
        assert!(
            f.iter()
                .all(|f| f.code == MotionCode::Sliding && f.severity == Severity::Information)
        );
    }

    #[test]
    fn a_hand_deeper_than_at_rest_and_crossed_legs_are_found() {
        use crate::body::BodySample;
        let mut t = track(|k, _| on_floor(k as f32 * 0.2), |j, _| [0., j as f32, 0.]);
        t.capsules = vec!["chest".into()];
        // At rest the left hand already touches (depth 0.01): only more counts.
        t.body_rest = Some(BodySample {
            hands: [Some((0.01, 0)), Some((-0.2, 0))],
            legs: Some((-0.2, 0.3, 0.2)),
        });
        t.body = (0..31)
            .map(|i| {
                Some(BodySample {
                    hands: [
                        Some((if (10..14).contains(&i) { 0.12 } else { 0.02 }, 0)),
                        Some((if i == 20 { 0.2 } else { -0.2 }, 0)),
                    ],
                    legs: Some(if (5..9).contains(&i) {
                        (0.1, if i == 6 { 0.05 } else { 0.3 }, 0.2)
                    } else {
                        (-0.2, 0.3, 0.2)
                    }),
                })
            })
            .collect();
        let f = rules(&clip(false), &t, 1.8, settings());
        let hands: Vec<_> = f
            .iter()
            .filter(|f| f.code == MotionCode::HandInBody)
            .collect();
        assert_eq!(hands.len(), 1, "one sample is a graze: {hands:?}");
        assert_eq!(hands[0].side, Some(Side::Left));
        assert_eq!(hands[0].joints, ["chest"]);
        assert!((hands[0].value - 0.11).abs() < 1e-5);
        let legs: Vec<_> = f
            .iter()
            .filter(|f| f.code == MotionCode::LegsCross)
            .collect();
        assert_eq!(legs.len(), 1);
        assert_eq!(legs[0].severity, Severity::Warning, "the shins met");
    }

    #[test]
    fn a_jump_between_two_samples_is_a_jerk() {
        let t = track(
            |k, _| on_floor(k as f32 * 0.2),
            |j, i| {
                let wave = (i as f32 * 0.2).sin() * 0.01;
                [if j == 1 && i >= 16 { 0.5 } else { wave }, j as f32, 0.]
            },
        );
        let f = rules(&clip(false), &t, 1.8, settings());
        let jerk: Vec<_> = f.iter().filter(|f| f.code == MotionCode::Jerk).collect();
        assert_eq!(jerk.len(), 1, "{f:?}");
        assert_eq!(jerk[0].joints, ["hand"]);
        assert!((jerk[0].start - 15. / 30.).abs() < 1e-5);
    }

    #[test]
    fn an_open_cycle_is_found_and_walking_forward_still_closes() {
        // Walking forward: everything moves together — closed.
        let forward = track(
            |k, _| on_floor(k as f32),
            |j, i| [0., j as f32, i as f32 * 0.05],
        );
        assert!(
            rules(&clip(true), &forward, 1.8, settings())
                .iter()
                .all(|f| f.code != MotionCode::OpenLoop)
        );
        // The hand ends 0.2 away from where it began.
        let open = track(
            |k, _| on_floor(k as f32),
            |j, i| [if j == 1 { i as f32 * 0.2 / 30. } else { 0. }, j as f32, 0.],
        );
        let f = rules(&clip(true), &open, 1.8, settings());
        let gap: Vec<_> = f
            .iter()
            .filter(|f| f.code == MotionCode::OpenLoop)
            .collect();
        assert_eq!(gap.len(), 1);
        assert_eq!(gap[0].joints, ["hand"]);
        // Not a cycle: not checked.
        assert!(
            rules(&clip(false), &open, 1.8, settings())
                .iter()
                .all(|f| f.code != MotionCode::OpenLoop)
        );
    }
}
