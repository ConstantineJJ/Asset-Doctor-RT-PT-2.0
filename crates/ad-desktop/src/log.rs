//! Program log: every diagnostic line the program prints (the crate's
//! `eprintln!` also lands here) and every status message, kept in memory for
//! the log window and, when the owner turns it on, appended to
//! `logs\asset-doctor-<UTC date and time>.log` in the data folder (ADR-0076).
use std::{
    collections::VecDeque,
    io::Write,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Instant,
};

/// Lines kept in memory.
pub const CAPACITY: usize = 5000;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Seconds since the program started.
    pub at: f32,
    pub text: String,
    pub warning: bool,
}

struct Log {
    started: Instant,
    lines: VecDeque<Line>,
    /// Lines written since the start (also those dropped from memory).
    total: u64,
    warnings: u64,
    file: Option<(PathBuf, std::fs::File)>,
}
fn log() -> &'static Mutex<Log> {
    static LOG: OnceLock<Mutex<Log>> = OnceLock::new();
    LOG.get_or_init(|| {
        Mutex::new(Log {
            started: Instant::now(),
            lines: VecDeque::new(),
            total: 0,
            warnings: 0,
            file: None,
        })
    })
}

/// A refusal, failure or error by its words.
fn is_warning(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "error",
        "failed",
        "ok=false",
        "ошибк",
        "не удалось",
        "не загружен",
        "отказ",
        "не сохранен",
        "не подготовлен",
    ]
    .iter()
    .any(|w| lower.contains(w))
}

pub fn push(text: impl Into<String>) {
    let text = text.into();
    let Ok(mut log) = log().lock() else {
        return;
    };
    let at = log.started.elapsed().as_secs_f32();
    let warning = is_warning(&text);
    if let Some((_, file)) = log.file.as_mut() {
        let _ = writeln!(file, "{at:10.3} {text}");
    }
    if log.lines.len() == CAPACITY {
        log.lines.pop_front();
    }
    log.total += 1;
    log.warnings += u64::from(warning);
    log.lines.push_back(Line { at, text, warning });
}
/// Lines in memory, oldest first, with the totals since start.
pub fn snapshot() -> (Vec<Line>, u64, u64) {
    log().lock().map_or((Vec::new(), 0, 0), |log| {
        (log.lines.iter().cloned().collect(), log.total, log.warnings)
    })
}
pub fn counts() -> (u64, u64) {
    log().lock().map_or((0, 0), |log| (log.total, log.warnings))
}
pub fn clear() {
    if let Ok(mut log) = log().lock() {
        log.lines.clear();
    }
}
/// `logs` in the data folder (ADR-0076 P9.1).
pub fn default_folder() -> Option<PathBuf> {
    crate::history::History::default_path().and_then(|p| p.parent().map(|d| d.join("logs")))
}
/// UTC «YYYY-MM-DD_HH-MM-SS» of a Unix time.
fn stamp(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}_{:02}-{:02}-{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}
/// Starts (Some folder) or stops (None) writing to a new file in `folder`;
/// the lines already in memory are written first. Returns the file path.
pub fn write_to(folder: Option<PathBuf>) -> std::io::Result<Option<PathBuf>> {
    let Ok(mut log) = log().lock() else {
        return Ok(None);
    };
    log.file = None;
    let Some(folder) = folder else {
        return Ok(None);
    };
    std::fs::create_dir_all(&folder)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let path = folder.join(format!("asset-doctor-{}.log", stamp(now)));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    writeln!(
        file,
        "Asset Doctor RT-PT {} log, UTC {}",
        env!("CARGO_PKG_VERSION"),
        stamp(now)
    )?;
    for line in &log.lines {
        writeln!(file, "{:10.3} {}", line.at, line.text)?;
    }
    log.file = Some((path.clone(), file));
    Ok(Some(path))
}
/// ADR-0076 P9.3: UTC «YYYY-MM-DD HH:MM:SS» of Unix seconds (shown).
pub fn stamp_of(seconds: u64) -> String {
    let text = stamp(seconds);
    let (date, time) = text.split_once('_').unwrap_or((&text, ""));
    format!("{date} {} UTC", time.replace('-', ":"))
}

/// ADR-0076 P9.2: UTC «YYYY-MM-DD_HH-MM-SS» now (file names).
pub fn now_stamp() -> String {
    stamp(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    )
}

/// ADR-0076 P9.2: the newest `count` lines, for a crash report. It waits
/// for the log at most about 0.1 s: a panic while the log is held gives no
/// lines rather than a hang.
pub fn last_lines(count: usize) -> Vec<Line> {
    for _ in 0..50 {
        if let Ok(log) = log().try_lock() {
            let skip = log.lines.len().saturating_sub(count);
            return log.lines.iter().skip(skip).cloned().collect();
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    Vec::new()
}

/// ADR-0076 P9.2: a line from the panic hook — dropped rather than waited
/// for when the log is held (the panic may have happened inside it).
pub fn try_push(text: impl Into<String>) {
    if let Ok(mut log) = log().try_lock() {
        let at = log.started.elapsed().as_secs_f32();
        let text = text.into();
        if let Some((_, file)) = log.file.as_mut() {
            let _ = writeln!(file, "{at:10.3} {text}");
        }
        if log.lines.len() == CAPACITY {
            log.lines.pop_front();
        }
        log.total += 1;
        log.warnings += 1;
        log.lines.push_back(Line {
            at,
            text,
            warning: true,
        });
    }
}

/// ADR-0076 P9.2: keeps the newest `keep` log and crash files of `folder`
/// and at most `budget` bytes of them (the file being written stays).
/// Returns how many were removed.
pub fn prune(folder: &std::path::Path, keep: usize, budget: u64) -> std::io::Result<usize> {
    let current = file();
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = (name.starts_with("asset-doctor-") && name.ends_with(".log"))
            || (name.starts_with("crash-") && name.ends_with(".txt"));
        if !ours || current.as_deref() == Some(path.as_path()) {
            continue;
        }
        let meta = entry.metadata()?;
        if meta.is_file() {
            files.push((meta.modified()?, meta.len(), path));
        }
    }
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    let mut removed = 0;
    let mut used = 0u64;
    for (index, (_, len, path)) in files.into_iter().enumerate() {
        used = used.saturating_add(len);
        if index >= keep || used > budget {
            std::fs::remove_file(&path)?;
            removed += 1;
        }
    }
    Ok(removed)
}

pub fn file() -> Option<PathBuf> {
    log()
        .lock()
        .ok()
        .and_then(|log| log.file.as_ref().map(|f| f.0.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    /// ADR-0076 P9.2: the newest files stay within the count and the size;
    /// other files in the folder are not touched.
    #[test]
    fn prune_keeps_the_newest_logs_within_count_and_size() {
        let dir = std::env::temp_dir().join(format!(
            "ad-prune-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let base = std::time::SystemTime::now() - std::time::Duration::from_secs(1000);
        for i in 0..6u64 {
            let path = dir.join(format!("asset-doctor-{i}.log"));
            std::fs::write(&path, vec![b'x'; 100]).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(base + std::time::Duration::from_secs(i * 10))
                .unwrap();
        }
        std::fs::write(dir.join("crash-a-1.txt"), b"report").unwrap();
        std::fs::write(dir.join("notes.txt"), b"owner's").unwrap();
        // Count: the newest 4 stay (the crash report is the newest).
        assert_eq!(prune(&dir, 4, u64::MAX).unwrap(), 3);
        assert!(dir.join("crash-a-1.txt").exists() && dir.join("asset-doctor-5.log").exists());
        assert!(!dir.join("asset-doctor-2.log").exists());
        // Size: 205 bytes keep the report and one log (6 + 100 + 100 > 205).
        assert_eq!(prune(&dir, 20, 205).unwrap(), 2);
        assert!(
            dir.join("asset-doctor-5.log").exists() && !dir.join("asset-doctor-4.log").exists()
        );
        assert!(dir.join("notes.txt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn lines_are_kept_marked_and_written_to_a_file() {
        assert_eq!(stamp(0), "1970-01-01_00-00-00");
        assert_eq!(stamp(1_795_219_200 + 3_725), "2026-11-21_01-02-05");
        push("view_settings_saved ok=true");
        push("edit_failed code=Unsupported");
        let (lines, total, warnings) = snapshot();
        assert!(total >= 2 && warnings >= 1);
        let last = &lines[lines.len() - 1];
        assert!(last.warning && last.text.contains("edit_failed"));
        assert!(!lines[lines.len() - 2].warning);
        let dir = std::env::temp_dir().join(format!("ad-log-{}", std::process::id()));
        let path = write_to(Some(dir.clone())).unwrap().unwrap();
        push("after the file opened");
        assert_eq!(file(), Some(path.clone()));
        write_to(None).unwrap();
        assert_eq!(file(), None);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("edit_failed") && text.contains("after the file opened"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
