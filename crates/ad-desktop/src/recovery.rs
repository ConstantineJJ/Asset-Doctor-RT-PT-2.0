//! ADR-0076 P9.3 (owner 2026-12-10: after a crash AD offers the unsaved edits
//! back). While the model has unsaved edits, a verified copy of it — the
//! same verified export as «Сохранить копию…» — is kept in
//! `data\recovery\<pid>-<start>\<file name>` with `manifest.json` (source
//! path, time, revision). A save, a return to the saved state, another model
//! or a normal exit removes it; a copy left by a run that did not exit is
//! offered at the next start. The source file is never touched.
use crate::worker::{Request, Worker};
use ad_commands::Session;
use ad_document::{AssetError, AssetResult, DocumentStamp, ErrorCode, ImportLimits};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What a copy is of.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    /// The file the model was opened from (None: none, e.g. a restored copy).
    pub source: Option<PathBuf>,
    /// File name of the copy (the model's own name).
    pub name: String,
    /// Unix seconds of the copy.
    pub saved: u64,
    pub revision: u64,
}
impl Manifest {
    fn to_json(&self) -> Value {
        json!({
            "version": 1,
            "program": env!("CARGO_PKG_VERSION"),
            "source": self.source.as_ref().map(|p| p.to_string_lossy()),
            "name": self.name,
            "saved": self.saved,
            "revision": self.revision,
        })
    }
    fn from_json(value: &Value) -> Option<Self> {
        let name = value.get("name")?.as_str()?.to_owned();
        // Only a plain file name: the copy is read from its own folder.
        if name.is_empty()
            || name.contains(['/', '\\', ':'])
            || name == "."
            || name == ".."
            || name.eq_ignore_ascii_case("manifest.json")
        {
            return None;
        }
        Some(Self {
            source: value
                .get("source")
                .and_then(Value::as_str)
                .map(PathBuf::from),
            name,
            saved: value.get("saved")?.as_u64()?,
            revision: value.get("revision")?.as_u64()?,
        })
    }
}

pub struct AutosaveInput {
    pub session: Arc<Session>,
    pub base: DocumentStamp,
    pub folder: PathBuf,
    pub manifest: Manifest,
}

pub type Autosaves = Worker<AutosaveInput, DocumentStamp>;
pub fn new_autosaves() -> Autosaves {
    Worker::new(
        |request: &Request<AutosaveInput>| autosave_job(&request.input, &request.cancel),
        "The automatic copy stopped unexpectedly",
    )
}

fn io(e: std::io::Error) -> AssetError {
    AssetError::new(ErrorCode::Io, format!("Automatic copy: {e}"))
}

/// Writes the verified copy, then its manifest, each through a temporary
/// file and a rename (a crash in the middle leaves the previous pair).
fn autosave_job(
    input: &AutosaveInput,
    cancel: &ad_document::Cancellation,
) -> AssetResult<DocumentStamp> {
    let document = input.session.document();
    if !input.base.is_current(document) {
        return Err(AssetError::new(
            ErrorCode::Conflict,
            "The model changed before the automatic copy",
        ));
    }
    let verified = ad_formats::prepare_glb(
        document,
        input.base.tag(),
        ad_formats::ExportLimits::default(),
        ImportLimits::default(),
        cancel,
    )?;
    std::fs::create_dir_all(&input.folder).map_err(io)?;
    // A previous copy under another name (the model was replaced) goes.
    if let Ok(entries) = std::fs::read_dir(&input.folder) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name != *input.manifest.name && name != *"manifest.json" {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let replace = |name: &str, bytes: &[u8]| -> AssetResult<()> {
        let target = input.folder.join(name);
        let temporary = input.folder.join(format!("{name}.part"));
        std::fs::write(&temporary, bytes).map_err(io)?;
        std::fs::rename(&temporary, &target).map_err(io)
    };
    replace(&input.manifest.name, verified.bytes())?;
    let manifest = serde_json::to_vec_pretty(&input.manifest.to_json())
        .map_err(|e| AssetError::new(ErrorCode::Io, format!("Automatic copy: {e}")))?;
    replace("manifest.json", &manifest)?;
    Ok(input.base.clone())
}

/// A copy left by a run that did not exit.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub folder: PathBuf,
    pub manifest: Manifest,
}
impl Found {
    pub fn model(&self) -> PathBuf {
        self.folder.join(&self.manifest.name)
    }
}

/// This run's folder: `<pid>-<start unix seconds>` (a reused process id
/// cannot meet an old folder).
pub fn session_folder(root: &Path) -> PathBuf {
    let start = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    root.join(format!("{}-{start}", std::process::id()))
}

/// Copies in `root` whose run is no longer alive (`alive(pid)` false), the
/// newest first; folders without a readable manifest and model are removed.
pub fn find(root: &Path, own: &Path, alive: impl Fn(&str) -> bool) -> Vec<Found> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return found;
    };
    for entry in entries.flatten() {
        let folder = entry.path();
        if folder == own || !folder.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let pid = name.split('-').next().unwrap_or_default().to_owned();
        if alive(&pid) {
            continue;
        }
        let manifest = std::fs::read(folder.join("manifest.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .as_ref()
            .and_then(Manifest::from_json);
        match manifest {
            Some(manifest) if folder.join(&manifest.name).is_file() => {
                found.push(Found { folder, manifest });
            }
            // Half-written or damaged: nothing to offer.
            _ => {
                let _ = std::fs::remove_dir_all(&folder);
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.manifest.saved));
    found
}

/// Removes a copy's folder (after it was restored, saved or discarded).
pub fn discard(folder: &Path) {
    let _ = std::fs::remove_dir_all(folder);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ad-recovery-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn left(root: &Path, folder: &str, manifest: &Manifest, model: bool) {
        let folder = root.join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("manifest.json"),
            serde_json::to_vec(&manifest.to_json()).unwrap(),
        )
        .unwrap();
        if model {
            std::fs::write(folder.join(&manifest.name), b"glb").unwrap();
        }
    }

    #[test]
    fn copies_of_dead_runs_are_found_newest_first_and_broken_ones_go() {
        let root = temp();
        let manifest = |name: &str, saved| Manifest {
            source: Some(PathBuf::from(format!("D:/models/{name}"))),
            name: name.into(),
            saved,
            revision: 4,
        };
        left(&root, "11-100", &manifest("old.glb", 100), true);
        left(&root, "12-200", &manifest("new.glb", 200), true);
        left(&root, "13-300", &manifest("alive.glb", 300), true);
        left(&root, "14-400", &manifest("broken.glb", 400), false);
        let own = root.join("15-500");
        left(&root, "15-500", &manifest("mine.glb", 500), true);
        let found = find(&root, &own, |pid| pid == "13");
        let names: Vec<_> = found.iter().map(|f| f.manifest.name.as_str()).collect();
        assert_eq!(names, ["new.glb", "old.glb"]);
        assert_eq!(found[0].model(), root.join("12-200").join("new.glb"));
        assert_eq!(
            found[0].manifest.source,
            Some(PathBuf::from("D:/models/new.glb"))
        );
        assert!(!root.join("14-400").exists(), "a half-written copy goes");
        assert!(root.join("13-300").exists() && own.exists());
        discard(&found[0].folder);
        assert!(!root.join("12-200").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The job writes the verified bytes and the manifest, replaces an old
    /// copy under another name, and refuses a model that changed.
    #[test]
    fn the_automatic_copy_is_the_verified_model_with_its_manifest() {
        let root = temp();
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Duplicate_Heal.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        let folder = root.join("9-1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("older.glb"), b"old").unwrap();
        let input = AutosaveInput {
            session: asset.session.clone(),
            base: asset.document().stamp(),
            folder: folder.clone(),
            manifest: Manifest {
                source: Some(PathBuf::from("D:/models/Duplicate_Heal.glb")),
                name: "Duplicate_Heal.glb".into(),
                saved: 1_765_000_000,
                revision: 0,
            },
        };
        let c = ad_document::Cancellation::default();
        autosave_job(&input, &c).unwrap();
        let bytes = std::fs::read(folder.join("Duplicate_Heal.glb")).unwrap();
        assert_eq!(bytes.as_slice(), asset.document().source().as_ref());
        assert!(!folder.join("older.glb").exists(), "an old copy goes");
        assert!(!folder.join("Duplicate_Heal.glb.part").exists());
        let found = find(&root, &root.join("other"), |_| false);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest, input.manifest);
        // A stamp of another document is refused, nothing written.
        let other = crate::imports::prepare(&crate::worker::Request {
            ticket: 2,
            input: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Twin_Cubes.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        let stale = AutosaveInput {
            base: other.document().stamp(),
            ..input
        };
        assert!(autosave_job(&stale, &c).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_manifest_name_must_be_a_plain_file_name() {
        for bad in ["..\\x.glb", "a/b.glb", "C:x.glb", "", "manifest.json", ".."] {
            let value = json!({"name": bad, "saved": 1, "revision": 1});
            assert!(Manifest::from_json(&value).is_none(), "{bad}");
        }
        let value = json!({"name": "Робот.glb", "saved": 1, "revision": 2});
        assert_eq!(Manifest::from_json(&value).unwrap().name, "Робот.glb");
    }
}
