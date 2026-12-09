//! ADR-0068 step 8: measurements with the owner's models (read only): load,
//! memory, frame times in each sub-mode with and without clips, and memory
//! over repeated removes and adds.
//!
//! R3 (review of v2.16.1): the measurement checks that every requested model
//! was taken (after the load and after each round), keeps the reasons models
//! were refused and ends with one result: Passed, Incomplete or Failed.
//! Frame-rate and memory thresholds are not part of the result.
use crate::compare::{SLOTS, SubMode};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The result of a measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    /// Every phase ran with every requested model.
    Passed,
    /// It ran out (timeout) or not every model was taken.
    Incomplete,
    /// An operation of the measurement failed (e.g. a model not removed).
    Failed,
}

pub struct Measure {
    pub paths: Vec<PathBuf>,
    pub stage: usize,
    pub started: Instant,
    pub phase_started: Instant,
    pub last_frame: Option<(u64, Instant)>,
    pub durations: Vec<f32>,
    pub round: u32,
    pub removed: Vec<PathBuf>,
    /// Milliseconds spent per tick on the Compare poses, per redraw (UI,
    /// recording, submit and present) and on building the Compare view.
    pub pose_ms: Vec<f32>,
    pub redraw_ms: Vec<f32>,
    pub view_ms: Vec<f32>,
    /// Reasons Compare gave for refusing a model.
    pub refusals: Vec<String>,
    /// (phase, reason) of a model missing or a run cut short.
    incomplete: Vec<(String, String)>,
    /// (phase, reason) of an operation that failed.
    failed: Vec<(String, String)>,
    pub status: Status,
    /// Result lines written (R13: exactly one per measurement).
    pub results: u32,
}

/// Frame phases: name, sub-mode, clips playing, comparison curtain open.
pub const PHASES: [(&str, SubMode, bool, bool); 5] = [
    ("lineup", SubMode::Lineup, false, false),
    ("lineup_curtain", SubMode::Lineup, false, true),
    ("lineup_clips", SubMode::Lineup, true, false),
    ("viewports_clips", SubMode::Viewports, true, false),
    ("free_clips", SubMode::Free, true, false),
];
pub const WARMUP: usize = 30;
pub const FRAMES: usize = 180;
pub const ROUNDS: u32 = 3;
pub const TIMEOUT_SECONDS: u64 = 900;

impl Measure {
    pub fn new(paths: Vec<PathBuf>) -> Self {
        let mut measure = Self {
            paths,
            stage: 0,
            started: Instant::now(),
            phase_started: Instant::now(),
            last_frame: None,
            durations: Vec::new(),
            round: 0,
            removed: Vec::new(),
            pose_ms: Vec::new(),
            redraw_ms: Vec::new(),
            view_ms: Vec::new(),
            refusals: Vec::new(),
            incomplete: Vec::new(),
            failed: Vec::new(),
            status: Status::Running,
            results: 0,
        };
        if !(2..=SLOTS).contains(&measure.paths.len()) {
            measure.fail(
                "start",
                format!("needs 2 to {SLOTS} models, got {}", measure.paths.len()),
            );
        }
        measure
    }
    pub fn incomplete(&mut self, phase: &str, reason: String) {
        eprintln!("measure_incomplete phase={phase} {reason}");
        self.incomplete.push((phase.to_owned(), reason));
    }
    pub fn fail(&mut self, phase: &str, reason: String) {
        eprintln!("measure_failed phase={phase} {reason}");
        self.failed.push((phase.to_owned(), reason));
    }
    pub fn has_failed(&self) -> bool {
        !self.failed.is_empty()
    }
    /// R13: compares the models Compare holds at `phase` with the requested
    /// files — always the original list, counting repeats — both ways:
    /// a requested model missing and a model nobody asked for are both
    /// reasons for Incomplete.
    pub fn check_models(&mut self, phase: &str, accepted: &[PathBuf]) {
        let wanted = self.paths.clone();
        let missing = missing(&wanted, accepted);
        let extra = missing_from(accepted, &wanted);
        eprintln!(
            "measure_models phase={phase} expected={} accepted={} missing={} extra={}",
            wanted.len(),
            accepted.len(),
            missing.len(),
            extra.len()
        );
        if missing.is_empty() && extra.is_empty() {
            return;
        }
        let names = |list: &[PathBuf]| -> String {
            if list.is_empty() {
                "-".to_owned()
            } else {
                list.iter()
                    .map(|p| crate::compare::file_name(p))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        };
        let refused = if self.refusals.is_empty() {
            "-".to_owned()
        } else {
            self.refusals.join(" | ")
        };
        self.incomplete(
            phase,
            format!(
                "{}/{} models; missing: {}; extra: {}; refused: {refused}",
                wanted.len() - missing.len(),
                wanted.len(),
                names(&missing),
                names(&extra),
            ),
        );
    }
    /// R13: the measurement ran out of time at `now` (Incomplete, ended).
    pub fn check_timeout(&mut self, now: Instant) -> bool {
        if now.saturating_duration_since(self.started).as_secs() <= TIMEOUT_SECONDS {
            return false;
        }
        self.incomplete(
            &format!("stage{}", self.stage),
            format!("timeout after {TIMEOUT_SECONDS} s"),
        );
        self.finish(false);
        true
    }
    /// R13: the program is closing: a measurement still running ends as
    /// Incomplete (a finished one keeps its result).
    pub fn abort(&mut self, why: &str) -> Status {
        if self.status == Status::Running {
            self.incomplete(&format!("stage{}", self.stage), why.to_owned());
            self.finish(false);
        }
        self.status
    }
    /// Ends the measurement: `finished` when every phase ran. Writes the
    /// result line once; a second call returns the first result.
    pub fn finish(&mut self, finished: bool) -> Status {
        if self.status != Status::Running {
            return self.status;
        }
        self.status = verdict(finished, !self.incomplete.is_empty(), self.has_failed());
        self.results += 1;
        let reasons = summary(self.failed.iter().chain(&self.incomplete));
        eprintln!(
            "measure_result status={:?} expected={} rounds={}/{ROUNDS} seconds={:.1} reasons={}",
            self.status,
            self.paths.len(),
            self.round,
            self.started.elapsed().as_secs_f32(),
            if reasons.is_empty() {
                "-".to_owned()
            } else {
                reasons.join(" | ")
            }
        );
        self.status
    }
}

/// The result from what happened: a failure wins, then anything missing.
pub fn verdict(finished: bool, incomplete: bool, failed: bool) -> Status {
    if failed {
        Status::Failed
    } else if incomplete || !finished {
        Status::Incomplete
    } else {
        Status::Passed
    }
}

/// The reasons for the result line: the same reason at several checks is
/// written once, with the first phase and how many more had it (each check
/// has its own `measure_incomplete` line above).
fn summary<'a>(reasons: impl Iterator<Item = &'a (String, String)>) -> Vec<String> {
    let mut grouped: Vec<(&str, &str, usize)> = Vec::new();
    for (phase, reason) in reasons {
        match grouped.iter_mut().find(|g| g.1 == reason) {
            Some(group) => group.2 += 1,
            None => grouped.push((phase, reason, 1)),
        }
    }
    grouped
        .into_iter()
        .map(|(phase, reason, n)| match n {
            1 => format!("{phase}: {reason}"),
            _ => format!("{phase} (+{} more): {reason}", n - 1),
        })
        .collect()
}

/// R13: the accepted paths nobody asked for (repeats counted).
pub fn missing_from(accepted: &[PathBuf], wanted: &[PathBuf]) -> Vec<PathBuf> {
    missing(accepted, wanted)
}

/// The wanted paths not among the accepted ones, counting repeats (the same
/// file asked twice must be there twice).
pub fn missing(wanted: &[PathBuf], accepted: &[PathBuf]) -> Vec<PathBuf> {
    let mut left: Vec<&Path> = accepted.iter().map(PathBuf::as_path).collect();
    wanted
        .iter()
        .filter(|path| match left.iter().position(|a| a == path) {
            Some(i) => {
                left.swap_remove(i);
                false
            }
            None => true,
        })
        .cloned()
        .collect()
}

/// Megabytes for the log, or `unavailable` when nothing was measured.
pub fn megabytes(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "unavailable".to_owned(), |b| (b >> 20).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn missing_counts_repeats() {
        let wanted = paths(&["a.glb", "b.glb", "a.glb"]);
        assert!(missing(&wanted, &paths(&["a.glb", "a.glb", "b.glb"])).is_empty());
        assert_eq!(
            missing(&wanted, &paths(&["a.glb", "b.glb"])),
            paths(&["a.glb"])
        );
        assert_eq!(
            missing(&paths(&["a.glb", "bad.glb"]), &paths(&["a.glb"])),
            paths(&["bad.glb"])
        );
    }

    #[test]
    fn verdict_prefers_failure_then_incomplete() {
        assert_eq!(verdict(true, false, false), Status::Passed);
        assert_eq!(verdict(false, false, false), Status::Incomplete);
        assert_eq!(verdict(true, true, false), Status::Incomplete);
        assert_eq!(verdict(true, true, true), Status::Failed);
    }

    #[test]
    fn half_the_models_is_incomplete() {
        let mut m = Measure::new(paths(&["valid.glb", "Bad_Truncated.glb"]));
        m.refusals.push("Bad_Truncated.glb: truncated".into());
        m.check_models("load", &paths(&["valid.glb"]));
        assert_eq!(m.finish(true), Status::Incomplete);
    }

    #[test]
    fn all_models_and_all_phases_pass() {
        let mut m = Measure::new(paths(&["a.glb", "b.glb"]));
        m.check_models("load", &paths(&["b.glb", "a.glb"]));
        assert_eq!(m.finish(true), Status::Passed);
        assert_eq!(Measure::new(paths(&["a.glb"])).finish(true), Status::Failed);
    }

    /// R13: the reference is the requested list (repeats counted), checked
    /// both ways, every time — not the models before a round.
    #[test]
    fn the_composition_is_checked_both_ways_against_the_request() {
        assert_eq!(
            missing_from(
                &paths(&["a.glb", "a.glb", "b.glb", "c.glb"]),
                &paths(&["a.glb", "a.glb", "b.glb"])
            ),
            paths(&["c.glb"])
        );
        // An extra model C: not a pass for another composition.
        let mut m = Measure::new(paths(&["a.glb", "b.glb"]));
        m.check_models("load", &paths(&["a.glb", "b.glb", "c.glb"]));
        assert_eq!(m.finish(true), Status::Incomplete);
        // [A, A, B]: both copies of A are needed.
        let mut m = Measure::new(paths(&["a.glb", "a.glb", "b.glb"]));
        m.check_models("load", &paths(&["a.glb", "a.glb", "b.glb"]));
        m.check_models("round1", &paths(&["a.glb", "b.glb"]));
        assert_eq!(m.finish(true), Status::Incomplete);
        // A round that loses a model stays Incomplete even if a later round
        // has the same reduced set again.
        let mut m = Measure::new(paths(&["a.glb", "b.glb"]));
        m.check_models("load", &paths(&["a.glb", "b.glb"]));
        m.check_models("round1", &paths(&["a.glb"]));
        m.check_models("round2", &paths(&["a.glb"]));
        assert_eq!(m.finish(true), Status::Incomplete);
    }

    /// R13: every end — passed, closed early, timed out — writes exactly
    /// one result line; an early close is Incomplete.
    #[test]
    fn every_end_has_one_result_and_an_early_close_is_incomplete() {
        let mut m = Measure::new(paths(&["a.glb", "b.glb"]));
        assert_eq!(m.abort("closed"), Status::Incomplete);
        assert_eq!(m.finish(true), Status::Incomplete, "the first result stays");
        assert_eq!(m.results, 1);
        // A finished measurement keeps its result when the window closes.
        let mut m = Measure::new(paths(&["a.glb", "b.glb"]));
        m.check_models("load", &paths(&["a.glb", "b.glb"]));
        assert_eq!(m.finish(true), Status::Passed);
        assert_eq!(m.abort("closed"), Status::Passed);
        assert_eq!(m.results, 1);
    }

    #[test]
    fn the_same_reason_is_written_once() {
        let list = [
            ("load".to_owned(), "1/2".to_owned()),
            ("round1".to_owned(), "1/2".to_owned()),
            ("stage9".to_owned(), "timeout".to_owned()),
        ];
        assert_eq!(
            summary(list.iter()),
            ["load (+1 more): 1/2", "stage9: timeout"]
        );
    }

    /// R13: the timeout with a controlled clock.
    #[test]
    fn the_timeout_ends_the_measurement_as_incomplete() {
        let mut m = Measure::new(paths(&["a.glb", "b.glb"]));
        let start = m.started;
        assert!(!m.check_timeout(start + std::time::Duration::from_secs(TIMEOUT_SECONDS)));
        assert_eq!(m.status, Status::Running);
        assert!(m.check_timeout(start + std::time::Duration::from_secs(TIMEOUT_SECONDS + 1)));
        assert_eq!(m.status, Status::Incomplete);
        assert_eq!(m.results, 1);
    }

    #[test]
    fn unmeasured_memory_is_not_zero() {
        assert_eq!(megabytes(None), "unavailable");
        assert_eq!(megabytes(Some(3 << 20)), "3");
    }
}
