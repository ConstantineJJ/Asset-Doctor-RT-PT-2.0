//! ADR-0076 P9.1 (owner 2026-12-10: «Папку настроек надо перенести с
//! системного диска в папку, куда установлена программа»): the program's own
//! files — view settings, keys, repair history, logs, downloaded updates —
//! live in `data\` next to the program. When that folder cannot be written
//! (the program sits in a protected place), `%LOCALAPPDATA%\AssetDoctorRTPT`
//! is used as before. The updater copies only the package's files, so
//! `data\` survives updates (and a package that carries `data\` is refused).
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Name of the data folder next to the program.
pub const FOLDER: &str = "data";

/// The files moved from the old place on the first start (logs as a folder).
const MOVED: [&str; 3] = [
    "view-settings.json",
    "input-bindings.json",
    "repair-history.jsonl",
];

static CHOSEN: OnceLock<PathBuf> = OnceLock::new();

/// `--data-folder` (smoke runs): this run's data folder instead of the one
/// next to the program. Only before the first `root()`.
pub fn choose(folder: PathBuf) {
    let _ = CHOSEN.set(folder);
}
/// A data folder was chosen on the command line.
pub fn chosen() -> bool {
    CHOSEN.get().is_some()
}

/// The data folder of this run (created on first use).
pub fn root() -> Option<PathBuf> {
    static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    ROOT.get_or_init(|| {
        if let Some(chosen) = CHOSEN.get() {
            return writable(chosen).then(|| chosen.clone());
        }
        let beside = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join(FOLDER)));
        beside.filter(|dir| writable(dir)).or_else(legacy)
    })
    .clone()
}

/// The folder the program used before (`%LOCALAPPDATA%\AssetDoctorRTPT`).
pub fn legacy() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("AssetDoctorRTPT"))
}

/// The folder exists (or can be made) and takes a file.
fn writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".write-probe-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Moves the settings, keys, repair history and logs from `from` (the old
/// place) to `to` once: a file already in `to` is not overwritten (and the
/// old one stays). Returns how many files moved; empty old folders go.
pub fn migrate(from: &Path, to: &Path) -> std::io::Result<usize> {
    if from == to || !from.is_dir() {
        return Ok(0);
    }
    std::fs::create_dir_all(to)?;
    let mut moved = 0;
    for name in MOVED {
        moved += move_file(&from.join(name), &to.join(name))?;
    }
    let logs = from.join("logs");
    if logs.is_dir() {
        std::fs::create_dir_all(to.join("logs"))?;
        for entry in std::fs::read_dir(&logs)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                moved += move_file(&entry.path(), &to.join("logs").join(entry.file_name()))?;
            }
        }
        let _ = std::fs::remove_dir(&logs);
    }
    let _ = std::fs::remove_dir(from);
    Ok(moved)
}

/// Copy, check the length, then remove the old file (a rename cannot cross
/// drives). 1 when moved, 0 when there was nothing or the new place has it.
fn move_file(from: &Path, to: &Path) -> std::io::Result<usize> {
    if !from.is_file() || to.exists() {
        return Ok(0);
    }
    let copied = std::fs::copy(from, to)?;
    if copied != std::fs::metadata(from)?.len() {
        let _ = std::fs::remove_file(to);
        return Err(std::io::Error::other(format!(
            "{}: copied length differs",
            to.display()
        )));
    }
    std::fs::remove_file(from)?;
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_logs_and_history_move_once_and_nothing_is_overwritten() {
        let base = std::env::temp_dir().join(format!(
            "ad-data-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (old, new) = (base.join("old"), base.join("new"));
        std::fs::create_dir_all(old.join("logs")).unwrap();
        std::fs::create_dir_all(old.join("updates")).unwrap();
        std::fs::write(old.join("view-settings.json"), b"{\"version\":1}").unwrap();
        std::fs::write(old.join("input-bindings.json"), b"old keys").unwrap();
        std::fs::write(old.join("logs").join("a.log"), b"log").unwrap();
        std::fs::create_dir_all(&new).unwrap();
        // The new place already has keys: they stay, the old file too.
        std::fs::write(new.join("input-bindings.json"), b"new keys").unwrap();
        assert_eq!(migrate(&old, &new).unwrap(), 2);
        assert_eq!(
            std::fs::read(new.join("view-settings.json")).unwrap(),
            b"{\"version\":1}"
        );
        assert_eq!(
            std::fs::read(new.join("logs").join("a.log")).unwrap(),
            b"log"
        );
        assert_eq!(
            std::fs::read(new.join("input-bindings.json")).unwrap(),
            b"new keys"
        );
        assert!(!old.join("view-settings.json").exists());
        assert!(old.join("input-bindings.json").exists());
        // Updates are downloads, not settings: they are not moved.
        assert!(old.join("updates").is_dir());
        // Second start: nothing left to move.
        assert_eq!(migrate(&old, &new).unwrap(), 0);
        assert_eq!(migrate(&new, &new).unwrap(), 0);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
