//! ADR-0076 P9.2: a crash of the program leaves a report, and the next start
//! says so.
//!
//! - A panic on the main thread writes `crash-<UTC time>-<pid>.txt` into the
//!   logs folder: version, time, thread, message, place, backtrace and the
//!   last log lines. A panic of a worker thread is already caught by its
//!   worker (the job fails with an error): it only adds a log line.
//! - Every run holds `session-<pid>.lock` in the data folder open without
//!   sharing and removes it on a normal exit. A marker the next start can
//!   delete belonged to a run that ended without exiting — a crash, a killed
//!   process or a power cut; a marker still held is another running copy.
use std::io::Write;
use std::path::{Path, PathBuf};

/// Lines of the log copied into a crash report.
const LOG_LINES: usize = 300;

/// How the previous run ended, when it did not exit normally.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Previous {
    /// Its crash report (None: it ended without one — a killed process, a
    /// driver failure or a power cut).
    pub report: Option<PathBuf>,
}

/// This run's marker; removing it says the run exited normally.
pub struct Session {
    path: PathBuf,
    file: Option<std::fs::File>,
}
impl Session {
    /// Normal exit: the marker goes.
    pub fn end(mut self) {
        self.file = None;
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Starts this run's marker in `data`, after looking for markers of runs that
/// ended without exiting (their newest crash report in `logs`, if any).
pub fn begin(data: &Path, logs: &Path) -> (Option<Session>, Option<Previous>) {
    let mut previous = None;
    if let Ok(entries) = std::fs::read_dir(data) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(pid) = name
                .strip_prefix("session-")
                .and_then(|rest| rest.strip_suffix(".lock"))
            else {
                continue;
            };
            // Held by a running copy: the delete is refused.
            if std::fs::remove_file(entry.path()).is_ok() {
                eprintln!("previous_run ended=abnormally pid={pid}");
                previous = Some(Previous {
                    report: newest_report(logs, pid),
                });
            }
        }
    }
    let path = data.join(format!("session-{}.lock", std::process::id()));
    let file = open_exclusive(&path).ok();
    if file.is_none() {
        eprintln!("session_marker ok=false path={}", path.display());
    }
    let session = file.map(|file| Session {
        path,
        file: Some(file),
    });
    (session, previous)
}

#[cfg(windows)]
fn open_exclusive(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .share_mode(0)
        .open(path)?;
    writeln!(file, "Asset Doctor RT-PT {}", env!("CARGO_PKG_VERSION"))?;
    Ok(file)
}
#[cfg(not(windows))]
fn open_exclusive(path: &Path) -> std::io::Result<std::fs::File> {
    let mut file = std::fs::File::create(path)?;
    writeln!(file, "Asset Doctor RT-PT {}", env!("CARGO_PKG_VERSION"))?;
    Ok(file)
}

/// The newest `crash-*-<pid>.txt` in `logs`.
fn newest_report(logs: &Path, pid: &str) -> Option<PathBuf> {
    let suffix = format!("-{pid}.txt");
    std::fs::read_dir(logs)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("crash-") && n.ends_with(&suffix))
        })
        .max()
}

/// Installs the panic hook: a main-thread panic writes a report into `logs`
/// (then the default hook prints it as before).
pub fn install(logs: PathBuf) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed").to_owned();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".to_owned());
        let place = info
            .location()
            .map_or_else(|| "?".to_owned(), |l| format!("{}:{}", l.file(), l.line()));
        if name == "main" {
            let report = write_report(
                &logs,
                &name,
                &message,
                &place,
                &crate::log::last_lines(LOG_LINES),
            );
            crate::log::try_push(format!(
                "crash_report written={} message={message} place={place}",
                report
                    .as_ref()
                    .map_or_else(|e| e.to_string(), |p| p.display().to_string())
            ));
        } else {
            crate::log::try_push(format!(
                "worker_panic thread={name} message={message} place={place}"
            ));
        }
        default(info);
    }));
}

fn write_report(
    logs: &Path,
    thread: &str,
    message: &str,
    place: &str,
    lines: &[crate::log::Line],
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(logs)?;
    let stamp = crate::log::now_stamp();
    let path = logs.join(format!("crash-{stamp}-{}.txt", std::process::id()));
    let mut file = std::fs::File::create(&path)?;
    writeln!(
        file,
        "Asset Doctor RT-PT {} crash report",
        env!("CARGO_PKG_VERSION")
    )?;
    writeln!(
        file,
        "UTC {stamp}, process {}, thread {thread}",
        std::process::id()
    )?;
    writeln!(file, "Message: {message}")?;
    writeln!(file, "Place: {place}")?;
    writeln!(file)?;
    writeln!(file, "Backtrace:")?;
    writeln!(file, "{}", std::backtrace::Backtrace::force_capture())?;
    writeln!(file)?;
    writeln!(file, "Last log lines:")?;
    for line in lines {
        writeln!(file, "{:10.3} {}", line.at, line.text)?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ad-crash-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        dir
    }

    #[test]
    fn a_left_marker_reports_the_previous_run_and_a_held_one_does_not() {
        let data = temp("marker");
        let logs = data.join("logs");
        // A run that ended without exiting, with its report.
        std::fs::write(data.join("session-4242.lock"), b"old").unwrap();
        std::fs::write(logs.join("crash-2026-12-11_10-00-00-4242.txt"), b"r").unwrap();
        std::fs::write(logs.join("crash-2026-12-10_10-00-00-99.txt"), b"other").unwrap();
        let (session, previous) = begin(&data, &logs);
        assert_eq!(
            previous,
            Some(Previous {
                report: Some(logs.join("crash-2026-12-11_10-00-00-4242.txt"))
            })
        );
        assert!(!data.join("session-4242.lock").exists());
        let session = session.expect("this run's marker");
        // A second copy started now: this run's marker is held, not reported.
        let (second, none) = begin(&data, &logs);
        assert_eq!(none, None);
        // A normal exit removes the marker: the next start reports nothing.
        drop(second);
        session.end();
        for entry in std::fs::read_dir(&data).unwrap().flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
        let (session, none) = begin(&data, &logs);
        assert_eq!(none, None);
        session.unwrap().end();
        // Ended without a report (a power cut): reported, no report.
        std::fs::write(data.join("session-7.lock"), b"old").unwrap();
        let (session, previous) = begin(&data, &logs);
        assert_eq!(previous, Some(Previous { report: None }));
        session.unwrap().end();
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_report_has_the_message_place_and_last_log_lines() {
        let data = temp("report");
        let lines = [crate::log::Line {
            at: 1.5,
            text: "crash_test_line marker=17".into(),
            warning: false,
        }];
        let path = write_report(&data.join("logs"), "main", "boom", "src/x.rs:3", &lines).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("Message: boom") && text.contains("Place: src/x.rs:3"));
        assert!(text.contains("crash_test_line marker=17"));
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(&format!("-{}.txt", std::process::id()))
        );
        std::fs::remove_dir_all(&data).unwrap();
    }
}
