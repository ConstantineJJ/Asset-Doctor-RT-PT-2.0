//! ADR-0071: a triangle repair on a deforming model and the file's own
//! metadata — R7 (data tied to triangles or to the index accessor) and R8
//! (numbers that would change when the JSON is written again).
use super::*;
use ad_document::{Cancellation, DocumentId, ErrorCode, ImportLimits, MeshId};
use serde_json::Value;
use std::sync::Arc;

const SOURCE: &[u8] = include_bytes!("../../../tests/fixtures/Deforming_Heal.glb");

fn json_len() -> usize {
    u32::from_le_bytes(SOURCE[12..16].try_into().unwrap()) as usize
}
fn source_json() -> String {
    String::from_utf8(SOURCE[20..20 + json_len()].to_vec())
        .unwrap()
        .trim_end()
        .to_string()
}
/// The fixture with another JSON chunk and the same BIN chunk.
fn rebuild(json: &[u8]) -> Arc<[u8]> {
    let bin = &SOURCE[20 + json_len()..];
    let mut text = json.to_vec();
    text.resize(text.len().next_multiple_of(4), b' ');
    let total = 20 + text.len() + bin.len();
    let mut out = Vec::new();
    for word in [
        0x46546c67u32,
        2,
        total as u32,
        text.len() as u32,
        0x4e4f534a,
    ] {
        out.extend(word.to_le_bytes());
    }
    out.extend(&text);
    out.extend(bin);
    Arc::from(out)
}
fn edited(change: impl FnOnce(&mut Value)) -> Arc<[u8]> {
    let mut value: Value = serde_json::from_str(&source_json()).unwrap();
    change(&mut value);
    rebuild(&serde_json::to_vec(&value).unwrap())
}
/// Opens the bytes and removes T2 (the repeated triangle), as G002 does.
fn repaired(bytes: Arc<[u8]>) -> AssetResult<VerifiedGlb> {
    let (c, l) = (Cancellation::default(), ImportLimits::default());
    let mut doc = import_glb(bytes, "Deforming_Heal.glb".into(), DocumentId(4), l, &c).unwrap();
    let plan = doc
        .prepare_triangle_removal(doc.tag(), MeshId(0), &[2], l, &c)
        .unwrap();
    doc.apply_triangle_removal(plan, l, &c).unwrap();
    prepare_glb(&doc, doc.tag(), Default::default(), l, &c)
}
fn saved_json(glb: &VerifiedGlb) -> Value {
    let bytes = glb.bytes();
    let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&bytes[20..20 + len]).unwrap()
}

#[test]
fn primitive_extras_or_index_extensions_refuse_the_repair_with_the_reason() {
    let face_ids = edited(|v| {
        v["meshes"][0]["primitives"][0]["extras"] =
            serde_json::json!({"face_ids": ["a", "b", "c", "d"]});
    });
    let ext = edited(|v| {
        v["meshes"][0]["primitives"][0]["extensions"] = serde_json::json!({"EXT_faces": {"n": 4}});
    });
    let index_ext = edited(|v| {
        v["accessors"][4]["extensions"] = serde_json::json!({"EXT_faces": {"n": 4}});
    });
    for bytes in [face_ids, ext, index_ext] {
        let error = repaired(bytes).err().expect("refused");
        assert_eq!(error.code, ErrorCode::Unsupported);
        assert!(error.message.contains("метаданные"), "{}", error.message);
    }
}

#[test]
fn the_index_accessor_label_follows_the_new_active_accessor() {
    let bytes = edited(|v| {
        v["accessors"][4]["extras"] = serde_json::json!({"label": "quad faces"});
    });
    let glb = repaired(bytes).unwrap();
    let json = saved_json(&glb);
    let active = json["meshes"][0]["primitives"][0]["indices"]
        .as_u64()
        .unwrap() as usize;
    assert_ne!(active, 4);
    assert_eq!(json["accessors"][active]["extras"]["label"], "quad faces");
    // The old accessor stays as the file had it; mesh extras stay too.
    assert_eq!(json["accessors"][4]["extras"]["label"], "quad faces");
    assert_eq!(json["meshes"][0]["extras"]["targetNames"][0], "Lift");
}

#[test]
fn a_number_that_would_change_refuses_the_rewrite_and_an_untouched_file_saves() {
    let huge = source_json().replacen(
        "\"asset\":{",
        "\"asset\":{\"extras\":{\"reference\":18446744073709551617},",
        1,
    );
    let long = source_json().replacen(
        "\"asset\":{",
        "\"asset\":{\"extras\":{\"ratio\":0.1000000000000000055511151231257827},",
        1,
    );
    for text in [huge, long] {
        let error = repaired(rebuild(text.as_bytes())).err().expect("refused");
        assert_eq!(error.code, ErrorCode::Unsupported);
        assert!(error.message.contains("число"), "{}", error.message);
    }
    // Nothing changed: the source bytes are the save, no rewrite, no refusal.
    let (c, l) = (Cancellation::default(), ImportLimits::default());
    let bytes = rebuild(
        source_json()
            .replacen(
                "\"asset\":{",
                "\"asset\":{\"extras\":{\"reference\":18446744073709551617},",
                1,
            )
            .as_bytes(),
    );
    let doc = import_glb(bytes.clone(), "x.glb".into(), DocumentId(5), l, &c).unwrap();
    let same = prepare_glb(&doc, doc.tag(), Default::default(), l, &c).unwrap();
    assert!(Arc::ptr_eq(same.bytes(), &bytes));
}

#[test]
fn exact_numbers_are_those_that_survive_parsing_and_writing() {
    for token in [
        "0",
        "-0",
        "7",
        "-9223372036854775808",
        "18446744073709551615",
        "0.1",
        "1.0",
        "1e2",
        "2.5e-3",
        "-0.0",
        "0.30000000000000004",
        "1E+5",
        "3.4028234663852886e38",
        // ADR-0073: Python spells these ties …312; the writer, …313 — the
        // same f64.
        "2.9802322387695312e-08",
        "1.8312454223632812",
        "0.10000000000000001",
    ] {
        assert!(metadata::exact_number(token), "{token}");
    }
    for token in [
        "18446744073709551616",
        "-9223372036854775809",
        "0.1000000000000000055511151231257827",
        // 17 digits, but not the f64's own rounding: more than the f64 holds.
        "1.0000000000000001",
        "123456789012345678901234567890.0",
        "1e400",
    ] {
        assert!(!metadata::exact_number(token), "{token}");
    }
}

#[test]
fn the_preflight_of_a_deforming_repair_reports_bin_growth_not_file_growth() {
    // ADR-0071: the contract names BIN bytes. Removing T2 writes a new
    // UNSIGNED_INT index accessor of 9 indices = 36 BIN bytes; the whole
    // file grows by more (the JSON grows too).
    let (c, l) = (Cancellation::default(), ImportLimits::default());
    let mut doc = import_glb(
        Arc::from(SOURCE),
        "Deforming_Heal.glb".into(),
        DocumentId(6),
        l,
        &c,
    )
    .unwrap();
    let plan = doc
        .prepare_triangle_removal(doc.tag(), MeshId(0), &[2], l, &c)
        .unwrap();
    doc.apply_triangle_removal(plan, l, &c).unwrap();
    let bin = preflight_changed_export(&doc.view(), Default::default(), l, &c).unwrap();
    assert_eq!(bin, 36);
    let file = prepare_glb(&doc, doc.tag(), Default::default(), l, &c).unwrap();
    assert!(file.bytes().len() - SOURCE.len() > bin);
}
