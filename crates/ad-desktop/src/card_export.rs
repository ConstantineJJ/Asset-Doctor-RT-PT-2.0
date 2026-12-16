//! ADR-0078 (step 4): exporting the diagnostic cards of the open model —
//! `<name>.cards.jsonl` (one `ad.card/1` per line) and `<name>.cards.txt`
//! (their text) — in the background. The analysis runs again on the
//! session's document, so the cards are of exactly that revision.
use ad_document::{AssetError, AssetResult, ErrorCode};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct ExportInput {
    pub session: Arc<ad_commands::Session>,
    /// The JSON Lines file; the text goes beside it (`.txt`).
    pub path: PathBuf,
    /// This AD run (the card's `snapshot.session`).
    pub run: u64,
}

#[derive(Debug)]
pub struct Exported {
    pub cards: usize,
    pub jsonl: PathBuf,
    pub text: PathBuf,
    pub millis: u128,
}

pub type Exports = crate::worker::Worker<ExportInput, Exported>;
pub fn new_exports() -> Exports {
    crate::worker::Worker::new(
        |request: &crate::worker::Request<ExportInput>| export(&request.input, &request.cancel),
        "Экспорт карточек прерван внутренней ошибкой",
    )
}

/// The text file beside the JSON Lines one: `X.cards.jsonl` → `X.cards.txt`.
pub fn text_path(jsonl: &Path) -> PathBuf {
    jsonl.with_extension("txt")
}

/// The suggested file name for a model: `Robot.glb` → `Robot.cards.jsonl`.
pub fn suggested(model: &str) -> String {
    let stem = model
        .strip_suffix(".glb")
        .or_else(|| model.strip_suffix(".GLB"))
        .unwrap_or(model);
    format!("{stem}.cards.jsonl")
}

pub fn write(path: &Path, text: impl AsRef<[u8]>) -> AssetResult<()> {
    let failed = |e: std::io::Error| {
        AssetError::new(
            ErrorCode::Io,
            format!("Файл карточек не записан ({}): {e}", path.display()),
        )
    };
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(failed)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        failed(e)
    })
}

pub fn export(input: &ExportInput, cancel: &ad_document::Cancellation) -> AssetResult<Exported> {
    let started = std::time::Instant::now();
    let document = input.session.document();
    let report = ad_analysis::analyze(document, Default::default(), cancel)?;
    let cards = ad_card::Cards::new(document, &report, input.run, cancel)?;
    let all = cards.all(cancel)?;
    let (jsonl, text) = ad_card::export(&cards, &all);
    cancel.check()?;
    let text_file = text_path(&input.path);
    write(&input.path, &jsonl)?;
    write(&text_file, &text)?;
    Ok(Exported {
        cards: all.len(),
        jsonl: input.path.clone(),
        text: text_file,
        millis: started.elapsed().as_millis(),
    })
}

/// Asks where to write the cards (the system asks before replacing a file).
pub fn choose_path(
    window: &winit::window::Window,
    suggested: &str,
) -> Result<Option<PathBuf>, String> {
    choose_save(
        window,
        suggested,
        "Карточки AD (*.jsonl)\0*.jsonl\0\0",
        "Экспорт карточек (рядом будет .txt)",
        "jsonl",
    )
}

/// The system's «Save as» dialog: `filter` is the dialog's NUL-separated
/// list, `extension` the one added when none is typed. The system asks
/// before replacing a file.
#[cfg(windows)]
pub fn choose_save(
    window: &winit::window::Window,
    suggested: &str,
    filter: &str,
    title: &str,
    extension: &str,
) -> Result<Option<PathBuf>, String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let handle = window.window_handle().map_err(|e| e.to_string())?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return Err("Expected Win32 file-dialog owner".into());
    };
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let extension: Vec<u16> = extension.encode_utf16().chain([0]).collect();
    let mut path = vec![0u16; 32768];
    for (slot, unit) in path.iter_mut().zip(suggested.encode_utf16().take(260)) {
        *slot = unit;
    }
    // SAFETY: every UTF-16 buffer is NUL-terminated as the dialog requires
    // and outlives the modal call; the structure is zeroed and sized.
    unsafe {
        let mut dialog: OPENFILENAMEW = std::mem::zeroed();
        dialog.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        dialog.hwndOwner = handle.hwnd.get();
        dialog.lpstrFilter = filter.as_ptr();
        dialog.lpstrTitle = title.as_ptr();
        dialog.lpstrDefExt = extension.as_ptr();
        dialog.lpstrFile = path.as_mut_ptr();
        dialog.nMaxFile = path.len() as u32;
        dialog.Flags = OFN_EXPLORER
            | OFN_PATHMUSTEXIST
            | OFN_OVERWRITEPROMPT
            | OFN_NOREADONLYRETURN
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT;
        if GetSaveFileNameW(&mut dialog) == 0 {
            let error = CommDlgExtendedError();
            if error == 0 {
                return Ok(None);
            }
            return Err(format!("Cannot open save dialog ({error})"));
        }
    }
    let end = path
        .iter()
        .position(|&value| value == 0)
        .ok_or("Save dialog returned an unterminated path")?;
    Ok(Some(OsString::from_wide(&path[..end]).into()))
}
#[cfg(not(windows))]
pub fn choose_save(
    _: &winit::window::Window,
    _: &str,
    _: &str,
    _: &str,
    _: &str,
) -> Result<Option<PathBuf>, String> {
    Err("Native save dialog currently targets Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Times the export of the file in `AD_CARDS_GLB` (release runs only).
    #[test]
    fn export_time_on_a_given_file() {
        let Ok(model) = std::env::var("AD_CARDS_GLB") else {
            return;
        };
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: model.into(),
            cancel: Default::default(),
        })
        .unwrap();
        let path =
            std::env::temp_dir().join(format!("ad-cards-time-{}.cards.jsonl", std::process::id()));
        let done = export(
            &ExportInput {
                session: asset.session.clone(),
                path: path.clone(),
                run: 1,
            },
            &Default::default(),
        )
        .unwrap();
        let bytes = std::fs::metadata(&path).unwrap().len();
        eprintln!(
            "cards {} · {} ms · {} bytes",
            done.cards, done.millis, bytes
        );
        if std::env::var("AD_CARDS_SHOW").is_ok() {
            let text = std::fs::read_to_string(text_path(&path)).unwrap();
            eprintln!(
                "{}",
                text.split("\n\n").take(3).collect::<Vec<_>>().join("\n\n")
            );
            let jsonl = std::fs::read_to_string(&path).unwrap();
            eprintln!("{}", jsonl.lines().next().unwrap());
        }
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(text_path(&path)).unwrap();
    }

    /// The export writes one card per line and the text beside it.
    #[test]
    fn the_export_writes_the_cards_and_their_text() {
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Geometry_Findings.glb"),
            cancel: Default::default(),
        })
        .unwrap();
        let dir = std::env::temp_dir().join(format!("ad-cards-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(suggested("Geometry_Findings.glb"));
        assert!(path.ends_with("Geometry_Findings.cards.jsonl"));
        let done = export(
            &ExportInput {
                session: asset.session.clone(),
                path: path.clone(),
                run: 5,
            },
            &Default::default(),
        )
        .unwrap();
        let findings = asset.diagnostics().as_ref().unwrap().findings.len();
        assert_eq!(done.cards, findings);
        let jsonl = std::fs::read_to_string(&path).unwrap();
        assert_eq!(jsonl.lines().count(), findings);
        let first: serde_json::Value = serde_json::from_str(jsonl.lines().next().unwrap()).unwrap();
        assert_eq!(first["schema"], "ad.card/1");
        assert_eq!(first["snapshot"]["session"], 5);
        let text = std::fs::read_to_string(text_path(&path)).unwrap();
        assert!(text.starts_with("Asset Doctor "));
        assert!(!dir.join("Geometry_Findings.cards.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
