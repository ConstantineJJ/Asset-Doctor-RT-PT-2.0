//! ADR-0039: repair report history storage.
use super::*;
use std::{fs, path::PathBuf};

fn dir() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/history-tests");
    fs::create_dir_all(&root).unwrap();
    for n in 0..64 {
        let path = root.join(format!(
            "h-{}-{}-{n}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        if fs::create_dir(&path).is_ok() {
            return path;
        }
    }
    panic!("no test directory")
}
fn record(n: u64) -> Record {
    Record {
        time: 1_763_530_000 + n,
        session: 7,
        model: "Vertex_Weld.glb".into(),
        source_bytes: 1176,
        action: "apply".into(),
        rule: "G012".into(),
        mesh: Some(0),
        triangles: (3, 3),
        vertices: (9, 7),
        normals: 0,
        left: Some(0),
        complete: true,
        revision: n,
        actor: Actor::Owner,
    }
}

#[test]
fn records_round_trip_and_corrupt_lines_are_skipped_and_counted() {
    let d = dir();
    let history = History::at(d.join("h.jsonl"), 7);
    history.append(&record(1)).unwrap();
    history.append(&record(2)).unwrap();
    let mut text = fs::read_to_string(d.join("h.jsonl")).unwrap();
    text.push_str("{not json}\n{\"time\":\"x\"}\n");
    fs::write(d.join("h.jsonl"), text).unwrap();
    history.append(&record(3)).unwrap();
    let (records, corrupt) = history.load().unwrap();
    assert_eq!(corrupt, 2);
    assert_eq!(
        records.iter().map(|r| r.revision).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert_eq!(records[0], record(1));
}

#[test]
fn rotation_keeps_the_newest_records() {
    let d = dir();
    let history = History::at(d.join("h.jsonl"), 7);
    for n in 0..(MAX_LINES as u64 + 5) {
        history.append(&record(n)).unwrap();
    }
    let (records, _) = history.load().unwrap();
    assert!(records.len() <= MAX_LINES);
    assert_eq!(records.last().unwrap().revision, MAX_LINES as u64 + 4);
    assert!(records.len() >= KEEP_LINES);
}

#[test]
fn unwritable_storage_is_an_error_and_clear_empties_history() {
    let d = dir();
    fs::write(d.join("file"), b"x").unwrap();
    let blocked = History::at(d.join("file").join("h.jsonl"), 7);
    assert!(blocked.append(&record(1)).is_err());
    let history = History::at(d.join("h.jsonl"), 7);
    history.append(&record(1)).unwrap();
    history.clear().unwrap();
    assert!(history.load().unwrap().0.is_empty());
    // A missing file is simply an empty history.
    assert!(
        History::at(d.join("none.jsonl"), 7)
            .load()
            .unwrap()
            .0
            .is_empty()
    );
}

#[test]
fn utc_time_is_formatted_without_a_calendar_dependency() {
    assert_eq!(format_utc(0), "1970-01-01 00:00 UTC");
    assert_eq!(format_utc(1_763_530_620), "2025-11-19 05:37 UTC");
    assert_eq!(format_utc(951_782_400), "2000-02-29 00:00 UTC");
}

/// ADR-0080 (А3): the actor round-trips; a line written before А3 (no
/// `actor`) reads as the owner's; an unknown or malformed actor makes the
/// line corrupt, not the owner's.
#[test]
fn the_actor_round_trips_and_old_lines_read_as_the_owners() {
    let d = dir();
    let history = History::at(d.join("h.jsonl"), 7);
    let mut by_agent = record(2);
    by_agent.actor = Actor::agent("surgeon-1.v2").unwrap();
    history.append(&record(1)).unwrap();
    history.append(&by_agent).unwrap();
    let written = fs::read_to_string(d.join("h.jsonl")).unwrap();
    assert!(written.contains("\"actor\":\"owner\""));
    assert!(written.contains("\"actor\":\"agent:surgeon-1.v2\""));
    // A P9-era line: the same record without the field.
    let mut old: serde_json::Value = serde_json::from_str(written.lines().next().unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("actor");
    old["revision"] = serde_json::json!(3);
    let mut bad = old.clone();
    bad["revision"] = serde_json::json!(4);
    bad["actor"] = serde_json::json!("robot");
    let mut empty = old.clone();
    empty["actor"] = serde_json::json!("agent:");
    let mut spaced = old.clone();
    spaced["actor"] = serde_json::json!("agent:a b");
    let mut text = written;
    for line in [&old, &bad, &empty, &spaced] {
        text.push_str(&line.to_string());
        text.push('\n');
    }
    fs::write(d.join("h.jsonl"), text).unwrap();
    let (records, corrupt) = history.load().unwrap();
    assert_eq!(corrupt, 3);
    assert_eq!(records.len(), 3);
    assert_eq!(records[0].actor, Actor::Owner);
    assert_eq!(records[1], by_agent);
    assert_eq!((records[2].revision, &records[2].actor), (3, &Actor::Owner));
    // Names: ASCII letters, digits, '-', '_', '.', 1–64 long.
    assert!(Actor::agent("").is_none());
    assert!(Actor::agent(&"a".repeat(65)).is_none());
    assert!(Actor::agent("агент").is_none());
    assert_eq!(Actor::from_key("owner"), Some(Actor::Owner));
    assert_eq!(
        Actor::from_key("agent:x").map(|a| a.key()),
        Some("agent:x".into())
    );
}
