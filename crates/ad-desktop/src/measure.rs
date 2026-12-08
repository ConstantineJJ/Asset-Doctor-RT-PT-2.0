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
    /// Models in Compare before a round removed some (to compare after).
    pub before: Vec<PathBuf>,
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
            before: Vec::new(),
            pose_ms: Vec::new(),
            redraw_ms: Vec::new(),
            view_ms: Vec::new(),
            refusals: Vec::new(),
            incomplete: Vec::new(),
            failed: Vec::new(),
            status: Status::Running,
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
    /// Compares the models Compare holds with those wanted at `phase`.
    pub fn check_models(&mut self, phase: &str, wanted: &[PathBuf], accepted: &[PathBuf]) {
        let missing = missing(wanted, accepted);
        eprintln!(
            "measure_models phase={phase} expected={} accepted={} missing={}",
            wanted.len(),
            accepted.len(),
            missing.len()
        );
        if !missing.is_empty() {
            let names: Vec<String> = missing
                .iter()
                .map(|p| crate::compare::file_name(p))
                .collect();
            self.incomplete(
                phase,
                format!(
                    "{}/{} models; missing: {}; refused: {}",
                    wanted.len() - missing.len(),
                    wanted.len(),
                    names.join(", "),
                    if self.refusals.is_empty() {
                        "-".to_owned()
                    } else {
                        self.refusals.join(" | ")
                    }
                ),
            );
        }
    }
    /// Ends the measurement: `finished` when every phase ran.
    pub fn finish(&mut self, finished: bool) -> Status {
        self.status = verdict(finished, !self.incomplete.is_empty(), self.has_failed());
        let reasons: Vec<String> = self
            .failed
            .iter()
            .chain(&self.incomplete)
            .map(|(phase, reason)| format!("{phase}: {reason}"))
            .collect();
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
        let wanted = m.paths.clone();
        m.check_models("load", &wanted, &paths(&["valid.glb"]));
        assert_eq!(m.finish(true), Status::Incomplete);
    }

    #[test]
    fn all_models_and_all_phases_pass() {
        let mut m = Measure::new(paths(&["a.glb", "b.glb"]));
        let wanted = m.paths.clone();
        m.check_models("load", &wanted, &wanted.clone());
        assert_eq!(m.finish(true), Status::Passed);
        assert_eq!(Measure::new(paths(&["a.glb"])).finish(true), Status::Failed);
    }

    #[test]
    fn unmeasured_memory_is_not_zero() {
        assert_eq!(megabytes(None), "unavailable");
        assert_eq!(megabytes(Some(3 << 20)), "3");
    }
}
