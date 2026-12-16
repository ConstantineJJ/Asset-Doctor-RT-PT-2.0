//! ADR-0085 (step 6): AD's tools for agents — the registry, the owner's
//! switches, the endpoint file ConHub reads, and the read tools' answers.
//!
//! Every answer is taken from one snapshot of the shown model (document and
//! revision in the envelope). Edits and the Surgeon handoff are entry points
//! of later steps: their kinds and switches exist, their tools land with
//! their handlers.
use crate::imports::PreparedAsset;
use crate::scan::{self, FindingKey, Scan};
use ad_agent::rpc::{Code, Error};
use ad_agent::tools::{Call, Cursor, Kind, Registry, Tool, envelope};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// The owner's switches in «Настройки» → «Агенты» (all off by default).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Switches {
    /// The channel itself: the pipe exists only while this is on.
    pub channel: bool,
    /// «Сканирование»: `scan_run`.
    pub scan: bool,
    /// «Правки»: preview, apply, queue, Undo/Redo (their tools come later).
    pub edit: bool,
    /// «Передача Хирургу»: `surgeon_handoff`.
    pub handoff: bool,
}
impl Switches {
    /// Reading is on with the channel.
    pub fn allows(&self, kind: Kind) -> bool {
        match kind {
            Kind::Read => true,
            Kind::Analyse => self.scan,
            Kind::Edit => self.edit,
            Kind::Handoff => self.handoff,
        }
    }
    /// The switch a refused call names.
    pub fn label(kind: Kind) -> &'static str {
        match kind {
            Kind::Read => "Канал агентов",
            Kind::Analyse => "Сканирование",
            Kind::Edit => "Правки",
            Kind::Handoff => "Передача Хирургу",
        }
    }
}

/// Findings per page unless the agent asks otherwise.
pub const PAGE: u64 = 100;
/// The largest page an agent may ask for (larger asks are clamped).
pub const MAX_PAGE: u64 = 2000;

fn tool(name: &str, title: &str, kind: Kind, description: &str, schema: Value) -> Tool {
    Tool {
        name: name.into(),
        title: title.into(),
        description: description.into(),
        kind,
        input_schema: schema,
    }
}

/// Every tool AD offers now.
pub fn registry() -> Registry {
    let mut registry = Registry::new();
    let tools = [
        tool(
            "model_list",
            "Открытые модели",
            Kind::Read,
            "Models open in AD: the shown one, the Basic model and Multi Compare slots, with full file paths, document ids and revisions.",
            json!({"type": "object", "properties": {}}),
        ),
        tool(
            "model_summary",
            "Сводка модели",
            Kind::Read,
            "The shown model: file, revision, unsaved state, parts, primitives, triangles, vertices, findings by rule, the conclusion and recommendations, and the latest scan of this revision.",
            json!({"type": "object", "properties": {}}),
        ),
        tool(
            "findings_list",
            "Находки",
            Kind::Read,
            "Findings of the shown model's analysis, page by page. Each says its rule (G001…), the part, how many elements, and whether AD can repair it itself.",
            json!({
                "type": "object",
                "properties": {
                    "code": {"type": "string", "description": "Only this rule, e.g. G001."},
                    "primitive": {"type": "integer", "minimum": 0, "description": "Only this primitive."},
                    "repairable": {"type": "boolean", "description": "Only findings AD can (true) or cannot (false) repair."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": MAX_PAGE, "default": PAGE},
                    "cursor": {"type": "string", "description": "next_cursor of the previous page."}
                }
            }),
        ),
        tool(
            "finding_card",
            "Карточка находки",
            Kind::Read,
            "The full diagnostic card (ad.card/1) of one finding — file digest, snapshot, address, element samples with positions, instances, fingerprint — and its Russian text.",
            json!({
                "type": "object",
                "properties": {
                    "index": {"type": "integer", "minimum": 0, "description": "The finding's index from findings_list."}
                },
                "required": ["index"]
            }),
        ),
        tool(
            "scan_cards",
            "Карточки сканирования",
            Kind::Read,
            "The cards of the latest Balanced, Deep or Full scan of the shown revision (cross-checks such as seams versus real edges, «not run» tests), front and back text.",
            json!({"type": "object", "properties": {}}),
        ),
        tool(
            "history_list",
            "История правок",
            Kind::Read,
            "AD's repair history (newest first): who (owner or agent), what, the primitive, the counts before and after.",
            json!({
                "type": "object",
                "properties": {
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000, "default": 50},
                    "all_models": {"type": "boolean", "default": false, "description": "Every model's history, not only the shown one's."}
                }
            }),
        ),
        tool(
            "bone_map",
            "Таблица костей",
            Kind::Read,
            "Which joint of the shown model is the hips, each foot, each hand… (humanoid profile, ADR-0087): every mapped bone with how it was found (name, chain, position, helper, topology), the extra spine, helper and unmapped joints, the required bones not found, and notes (facing, collapsed skeleton, quadruped shape).",
            json!({"type": "object", "properties": {}}),
        ),
        tool(
            "motion_findings",
            "Находки движения",
            Kind::Read,
            "The latest motion check of the shown revision (ADR-0087): every finding — foot under the floor, floating, sliding, not flat, legs crossed, hand in the body, a mechanism's part in another, jerk, open cycle, rest pose off the floor — with clip, time, episodes, side, joints, the measured value and its limit. Filter by clip (name or index) and rule (M001…).",
            json!({
                "type": "object",
                "properties": {
                    "clip": {"type": "string"},
                    "rule": {"type": "string"}
                }
            }),
        ),
        tool(
            "motion_check",
            "Проверка движения",
            Kind::Analyse,
            "Checks every clip of the shown model in the background (the owner's «Сканирование» switch): the posed mesh after skinning, 30 samples per second, the floor at Y = 0. Answers at once with a task; task/finished brings the counts; read them with motion_findings.",
            json!({"type": "object", "properties": {}}),
        ),
        tool(
            "scan_run",
            "Сканирование",
            Kind::Analyse,
            "Runs a scan of the shown model in the background (the owner's «Сканирование» switch). Answers at once with a task id; task/finished follows. Read the result with scan_cards.",
            json!({
                "type": "object",
                "properties": {
                    "level": {"type": "string", "enum": ["fast", "balanced", "deep", "full"], "default": "deep"}
                }
            }),
        ),
    ];
    for t in tools
        .into_iter()
        .chain(crate::agent_edits::tools())
        .chain([crate::agent_edits::handoff_tool()])
    {
        if let Err(error) = registry.add(t) {
            // A programming error the tests catch; the tool is left out.
            eprintln!("agent_registry_error {error}");
        }
    }
    registry
}

/// `data\agent\endpoint.json`: how ConHub finds this AD.
pub fn endpoint_path(data: &Path) -> PathBuf {
    data.join("agent").join("endpoint.json")
}
pub fn endpoint(pipe: &str, version: &str, started: u64) -> Value {
    json!({
        "protocol": ad_agent::PROTOCOL,
        "pipe": pipe,
        "pid": std::process::id(),
        "version": version,
        "started": started,
    })
}
pub fn write_endpoint(path: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(value).unwrap_or_default())?;
    std::fs::rename(&tmp, path)
}
/// Removes the endpoint only if it is this process's (another AD may have
/// written its own since).
pub fn remove_endpoint(path: &Path) {
    let ours = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|v| {
            v.get("pid").and_then(Value::as_u64) == Some(u64::from(std::process::id()))
        });
    if ours {
        let _ = std::fs::remove_file(path);
    }
}

/// One model open in AD, for `model_list`.
pub struct ModelEntry {
    pub document: u64,
    pub revision: u64,
    pub name: String,
    pub path: Option<PathBuf>,
    /// "basic" or "compare".
    pub place: &'static str,
    pub slot: Option<usize>,
    pub shown: bool,
}

/// What the read tools see.
pub struct Context<'a> {
    pub asset: Option<&'a PreparedAsset>,
    /// ADR-0087: the bone map of the shown revision.
    pub bone_map: Option<&'a crate::bone_map_ui::BoneMapView>,
    /// ADR-0087 (7.2): the latest motion check.
    pub motion: Option<&'a ad_analysis::motion::MotionReport>,
    pub path: Option<&'a Path>,
    pub dirty: bool,
    pub read_only: bool,
    pub scan: Option<&'a Scan>,
    pub scan_running: Option<scan::Level>,
    pub models: Vec<ModelEntry>,
    pub history: Option<&'a crate::history::History>,
    pub run: u64,
}

fn not_found(what: &str) -> Error {
    Error::new(Code::NotFound, what.to_string())
}
fn no_model() -> Error {
    Error::new(Code::UnknownDocument, "AD shows no model; open one first")
}

/// Answers a read tool; `Err` with a reason the agent can act on.
pub fn answer(call: &Call, ctx: &Context) -> Result<Value, Error> {
    let snapshot = ctx
        .asset
        .map(|a| (a.document().id().0, a.document().revision()));
    if let (Some(expected), Some((_, revision))) = (call.expected_revision, snapshot)
        && expected != revision
    {
        return Err(Error::new(
            Code::StaleRevision,
            format!("the model is at revision {revision}, not {expected}"),
        )
        .with("revision", json!(revision)));
    }
    let mut uncertainty = Vec::new();
    let content = match call.tool.as_str() {
        "model_list" => model_list(ctx),
        "model_summary" => model_summary(ctx, &mut uncertainty)?,
        "findings_list" => findings_list(&call.arguments, ctx, &mut uncertainty)?,
        "finding_card" => finding_card(&call.arguments, ctx, &mut uncertainty)?,
        "scan_cards" => scan_cards(ctx, &mut uncertainty)?,
        "history_list" => history_list(&call.arguments, ctx, &mut uncertainty)?,
        "bone_map" => bone_map(ctx, &mut uncertainty)?,
        "motion_findings" => motion_findings(&call.arguments, ctx, &mut uncertainty)?,
        other => {
            return Err(Error::new(
                Code::UnknownTool,
                format!("{other:?} is not answered here"),
            ));
        }
    };
    Ok(envelope(content, snapshot, &call.warnings, &uncertainty))
}

fn model_list(ctx: &Context) -> Value {
    json!({
        "models": ctx.models.iter().map(|m| json!({
            "document": m.document,
            "revision": m.revision,
            "name": m.name,
            "path": m.path.as_ref().map(|p| p.display().to_string()),
            "place": m.place,
            "slot": m.slot,
            "shown": m.shown,
        })).collect::<Vec<_>>()
    })
}

/// The scene parts (node names) that draw a primitive.
fn parts(document: &ad_document::AssetDocument, mesh: ad_document::MeshId) -> Vec<String> {
    let mut names: Vec<String> = document
        .nodes()
        .iter()
        .filter(|n| n.meshes.contains(&mesh))
        .map(|n| n.name.clone())
        .collect();
    names.dedup();
    names
}

fn report<'a>(
    asset: &'a PreparedAsset,
    uncertainty: &mut Vec<String>,
) -> Result<&'a ad_analysis::Report, Error> {
    match asset.diagnostics() {
        Ok(report) if report.matches(asset.document()) => Ok(report),
        Ok(_) => Err(Error::new(
            Code::NotScanned,
            "the analysis of this revision is still running; ask again shortly",
        )),
        Err(error) => {
            uncertainty.push(format!("analysis failed: {error}"));
            Err(Error::new(
                Code::NotScanned,
                format!("the analysis failed: {error}"),
            ))
        }
    }
}

fn model_summary(ctx: &Context, uncertainty: &mut Vec<String>) -> Result<Value, Error> {
    let asset = ctx.asset.ok_or_else(no_model)?;
    let document = asset.document();
    let snapshot = asset.snapshot();
    let triangles: usize = document
        .primitives()
        .iter()
        .map(|p| p.indices.len() / 3)
        .sum();
    let vertices: usize = document
        .primitives()
        .iter()
        .map(|p| p.positions.len())
        .sum();
    let (findings, conclusion) = match asset.diagnostics() {
        Ok(report) if report.matches(document) => {
            let mut by_rule: std::collections::BTreeMap<String, (usize, usize)> =
                Default::default();
            for f in &report.findings {
                let entry = by_rule
                    .entry(crate::diagnostic_ui::card_code(f.code))
                    .or_default();
                entry.0 += 1;
                entry.1 += f.count;
            }
            let level = ctx
                .scan
                .filter(|s| s.document == document.id() && s.revision == document.revision())
                .map(|s| s.level);
            let c = crate::model_info::conclusion(document, report, level);
            (
                json!(
                    by_rule
                        .into_iter()
                        .map(|(rule, (findings, elements))| json!({
                            "rule": rule, "findings": findings, "elements": elements,
                        }))
                        .collect::<Vec<_>>()
                ),
                json!({"verdict": c.verdict, "warning": c.warning, "recommendations": c.recommendations}),
            )
        }
        _ => {
            uncertainty.push("the analysis of this revision is not ready".into());
            (Value::Null, Value::Null)
        }
    };
    let scan = ctx
        .scan
        .filter(|s| s.document == document.id() && s.revision == document.revision());
    if scan.is_none() {
        uncertainty.push(
            "only the Fast analysis is known for this revision (no Balanced/Deep/Full scan yet)"
                .into(),
        );
    }
    let b = snapshot.bounds;
    Ok(json!({
        "name": document.name(),
        "path": ctx.path.map(|p| p.display().to_string()),
        "document": document.id().0,
        "revision": document.revision(),
        "unsaved": ctx.dirty,
        "read_only": ctx.read_only,
        "source_bytes": document.source().len(),
        "nodes": document.nodes().len(),
        "primitives": document.primitives().len(),
        "triangles": triangles,
        "vertices": vertices,
        "bounds": {"min": b.min, "max": b.max},
        "findings_by_rule": findings,
        "conclusion": conclusion,
        "notes": document.notes(),
        "scan": scan.map(|s| json!({"level": level_key(s.level), "cards": s.cards.len(), "millis": s.millis as u64})),
        "scan_running": ctx.scan_running.map(level_key),
    }))
}

pub fn level_key(level: scan::Level) -> &'static str {
    match level {
        scan::Level::System => "system",
        scan::Level::Fast => "fast",
        scan::Level::Balanced => "balanced",
        scan::Level::Deep => "deep",
        scan::Level::Full => "full",
    }
}
pub fn level_of(key: &str) -> Option<scan::Level> {
    scan::Level::SCANS
        .into_iter()
        .find(|l| level_key(*l) == key)
}

fn finding_json(
    index: usize,
    f: &ad_analysis::Finding,
    document: &ad_document::AssetDocument,
) -> Value {
    let card = crate::diagnostic_ui::card(f);
    json!({
        "index": index,
        "rule": card.code,
        "title": card.title,
        "note": card.note,
        "severity": card.severity,
        "amount": card.amount,
        "count": f.count,
        "primitive": f.mesh.0,
        "parts": parts(document, f.mesh),
        "repair": card.repair.map(|(kind, _)| json!({
            "kind": format!("{kind:?}"),
            "allowed": kind.allowed_on(document),
        })),
        "set": {"count": f.set.count, "sum": f.set.sum, "xor": f.set.xor},
    })
}

fn findings_list(
    args: &Map<String, Value>,
    ctx: &Context,
    uncertainty: &mut Vec<String>,
) -> Result<Value, Error> {
    let asset = ctx.asset.ok_or_else(no_model)?;
    let document = asset.document();
    let report = report(asset, uncertainty)?;
    let code = args
        .get("code")
        .and_then(Value::as_str)
        .map(str::to_uppercase);
    let primitive = args.get("primitive").and_then(Value::as_u64);
    let repairable = args.get("repairable").and_then(Value::as_bool);
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(PAGE) as usize;
    let start = match args.get("cursor").and_then(Value::as_str) {
        None => 0,
        Some(text) => {
            let cursor = Cursor::parse(text).ok_or_else(|| {
                Error::new(Code::InvalidParams, "cursor is not one AD gave")
                    .with("argument", json!("cursor"))
            })?;
            if cursor.revision != document.revision() {
                return Err(Error::new(
                    Code::StaleRevision,
                    "the model changed since that page; start again without a cursor",
                )
                .with("revision", json!(document.revision())));
            }
            cursor.offset
        }
    };
    let matching: Vec<(usize, &ad_analysis::Finding)> = report
        .findings
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            code.as_ref()
                .is_none_or(|c| crate::diagnostic_ui::card_code(f.code) == *c)
                && primitive.is_none_or(|p| f.mesh.0 as u64 == p)
                && repairable.is_none_or(|r| crate::diagnostic_ui::card(f).repair.is_some() == r)
        })
        .collect();
    let page: Vec<Value> = matching
        .iter()
        .skip(start)
        .take(limit)
        .map(|(i, f)| finding_json(*i, f, document))
        .collect();
    let next = start + page.len();
    if code.is_some() && matching.is_empty() && !report.findings.is_empty() {
        uncertainty.push(format!(
            "no finding has rule {:?} (rules look like G001…G012)",
            code.unwrap_or_default()
        ));
    }
    uncertainty.push(
        "Fast analysis: element counts are exact, the examples are a sample; seams versus real edges need a Deep scan"
            .into(),
    );
    Ok(json!({
        "total": matching.len(),
        "all_findings": report.findings.len(),
        "items": page,
        "next_cursor": (next < matching.len()).then(|| Cursor { revision: document.revision(), offset: next }.text()),
    }))
}

fn finding_card(
    args: &Map<String, Value>,
    ctx: &Context,
    uncertainty: &mut Vec<String>,
) -> Result<Value, Error> {
    let asset = ctx.asset.ok_or_else(no_model)?;
    let document = asset.document();
    let report = report(asset, uncertainty)?;
    let index = args.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
    let finding = report.findings.get(index).ok_or_else(|| {
        not_found(&format!(
            "no finding {index}; this revision has {}",
            report.findings.len()
        ))
    })?;
    let cancel = ad_document::Cancellation::default();
    let cards = ad_card::Cards::new(document, report, ctx.run, &cancel)
        .map_err(|e| Error::new(Code::NotScanned, e.to_string()))?;
    let card = cards
        .card(finding, &cancel)
        .map_err(|e| Error::new(Code::NotFound, e.to_string()))?;
    if card["finding"]["list"] == "sample" {
        uncertainty.push("the card lists a sample of the elements, not all of them".into());
    }
    if card["analysis"]["complete"] == false {
        uncertainty.push(format!(
            "the analysis stopped early ({}): counts may be incomplete",
            card["analysis"]["limit"]
        ));
    }
    Ok(json!({
        "index": index,
        "card": card,
        "text": ad_card::text(&card),
        "key": key_text(&FindingKey::of(finding)),
    }))
}

fn key_text(key: &FindingKey) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}",
        crate::diagnostic_ui::card_code(key.code),
        key.mesh.0,
        key.uv.map_or(-1, i64::from),
        key.set.count,
        key.set.sum,
        key.set.xor
    )
}

fn scan_cards(ctx: &Context, uncertainty: &mut Vec<String>) -> Result<Value, Error> {
    let asset = ctx.asset.ok_or_else(no_model)?;
    let document = asset.document();
    let scan = ctx
        .scan
        .filter(|s| s.document == document.id() && s.revision == document.revision())
        .ok_or_else(|| {
            let mut e = Error::new(
                Code::NotScanned,
                "no Balanced/Deep/Full scan of this revision; run scan_run (owner's «Сканирование» switch) or ask the owner",
            );
            if let Some(level) = ctx.scan_running {
                e = e.with("running", json!(level_key(level)));
            }
            e
        })?;
    let report = asset.diagnostics().as_ref().ok();
    let not_run = scan
        .cards
        .iter()
        .filter(|c| c.code == "НЕ ВЫПОЛНЕНО")
        .count();
    if not_run > 0 {
        uncertainty.push(format!(
            "{not_run} test(s) of this level are not in AD yet («НЕ ВЫПОЛНЕНО» cards)"
        ));
    }
    Ok(json!({
        "level": level_key(scan.level),
        "millis": scan.millis as u64,
        "cards": scan.cards.iter().map(|c| json!({
            "level": level_key(c.level),
            "code": c.code,
            "title": c.title,
            "note": c.note,
            "severity": c.severity,
            "headline": c.headline,
            "front": c.front,
            "back": c.back,
            "finding": c.finding.as_ref().and_then(|k| report.and_then(|r| k.find(r)).map(|(i, _)| i)),
        })).collect::<Vec<_>>(),
    }))
}

fn bone_map(ctx: &Context, uncertainty: &mut Vec<String>) -> Result<Value, Error> {
    let document = ctx.asset.ok_or_else(no_model)?.document();
    let view = ctx
        .bone_map
        .ok_or_else(|| not_found("the shown model has no skinned skeleton"))?;
    if view.document != document.id() || view.revision != document.revision() {
        uncertainty.push(format!(
            "the table is of revision {}, the model is at {}: it is rebuilt next frame",
            view.revision,
            document.revision()
        ));
    }
    for m in view.map.mapped.iter().filter(|m| {
        matches!(
            m.confidence,
            ad_analysis::bones::Confidence::Topology | ad_analysis::bones::Confidence::Helper
        )
    }) {
        uncertainty.push(format!(
            "{} ({}) = {} was found by {}, not by name",
            m.bone,
            m.side.key(),
            m.name,
            m.confidence.key()
        ));
    }
    Ok(crate::bone_map_ui::to_json(view))
}

fn motion_findings(
    args: &Map<String, Value>,
    ctx: &Context,
    uncertainty: &mut Vec<String>,
) -> Result<Value, Error> {
    let document = ctx.asset.ok_or_else(no_model)?.document();
    let report = ctx
        .motion
        .filter(|r| r.document == document.id() && r.revision == document.revision())
        .ok_or_else(|| {
            Error::new(
                Code::NotScanned,
                "no motion check of this revision; run motion_check (owner's «Сканирование» switch)",
            )
        })?;
    uncertainty.extend(report.uncertainty.iter().cloned());
    Ok(crate::motion_ui::to_json(
        report,
        args.get("clip").and_then(Value::as_str),
        args.get("rule").and_then(Value::as_str),
    ))
}

fn history_list(
    args: &Map<String, Value>,
    ctx: &Context,
    uncertainty: &mut Vec<String>,
) -> Result<Value, Error> {
    let history = ctx
        .history
        .ok_or_else(|| not_found("AD keeps no repair history in this run"))?;
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
    let all = args
        .get("all_models")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let model = ctx.asset.map(|a| a.document().name().to_owned());
    let (records, skipped) = history
        .load()
        .map_err(|e| Error::new(Code::NotFound, format!("history not read: {e}")))?;
    if skipped > 0 {
        uncertainty.push(format!("{skipped} damaged history line(s) were skipped"));
    }
    if !all && model.is_none() {
        uncertainty.push("no model is shown: every model's history is listed".into());
    }
    let items: Vec<Value> = records
        .iter()
        .rev()
        .filter(|r| all || model.as_ref().is_none_or(|m| &r.model == m))
        .take(limit)
        .map(crate::history::Record::to_json)
        .collect();
    Ok(json!({"records": items}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PreparedAsset {
        crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures")
                .join(name),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap()
    }
    fn call(registry: &Registry, name: &str, arguments: Value) -> Call {
        let params = json!({"name": name, "arguments": arguments});
        ad_agent::tools::call(registry, params.as_object().unwrap()).unwrap()
    }
    fn context(asset: Option<&PreparedAsset>) -> Context<'_> {
        Context {
            motion: None,
            bone_map: None,
            asset,
            path: None,
            dirty: false,
            read_only: false,
            scan: None,
            scan_running: None,
            models: Vec::new(),
            history: None,
            run: 1,
        }
    }

    #[test]
    fn every_tool_is_registered_with_its_kind() {
        let registry = registry();
        assert_eq!(registry.len(), 17);
        assert_eq!(registry.get("scan_run").unwrap().kind, Kind::Analyse);
        let off = Switches {
            channel: true,
            ..Default::default()
        };
        let list = registry.list(|k| off.allows(k));
        let enabled = |name: &str| {
            list["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == name)
                .unwrap()["enabled"]
                .as_bool()
                .unwrap()
        };
        assert!(enabled("findings_list"));
        assert!(!enabled("scan_run"), "«Сканирование» is off by default");
        assert_eq!(level_of("deep"), Some(scan::Level::Deep));
        assert_eq!(level_of("system"), None, "System is not a scan to run");
    }

    #[test]
    fn read_tools_answer_from_one_snapshot_with_warnings_and_uncertainty() {
        let registry = registry();
        let asset = fixture("Pbr_Factors.glb");
        let ctx = context(Some(&asset));
        let summary = answer(&call(&registry, "model_summary", json!({"x": 1})), &ctx).unwrap();
        assert_eq!(summary["document"], json!(asset.document().id().0));
        assert_eq!(summary["revision"], json!(asset.document().revision()));
        assert_eq!(summary["warnings"].as_array().unwrap().len(), 1);
        assert!(!summary["uncertainty"].as_array().unwrap().is_empty());
        assert!(summary["content"]["triangles"].as_u64().unwrap() > 0);
        // A stale revision is refused with the current one.
        let mut stale = call(&registry, "model_summary", json!({}));
        stale.expected_revision = Some(asset.document().revision() + 7);
        let error = answer(&stale, &ctx).unwrap_err();
        assert_eq!(error.code, Code::StaleRevision);
        // Without a model: a reason, not a crash.
        let none = context(None);
        assert_eq!(
            answer(&call(&registry, "model_summary", json!({})), &none)
                .unwrap_err()
                .code,
            Code::UnknownDocument
        );
        assert_eq!(
            answer(&call(&registry, "model_list", json!({})), &none).unwrap()["content"]["models"],
            json!([])
        );
    }

    #[test]
    fn findings_page_with_a_cursor_and_the_card_of_one() {
        let registry = registry();
        let asset = fixture("Geometry_Findings.glb");
        let ctx = context(Some(&asset));
        let first = answer(&call(&registry, "findings_list", json!({"limit": 1})), &ctx).unwrap();
        let content = &first["content"];
        let total = content["total"].as_u64().unwrap();
        assert!(total >= 2, "{content}");
        assert_eq!(content["items"].as_array().unwrap().len(), 1);
        let cursor = content["next_cursor"].as_str().unwrap().to_owned();
        let second = answer(
            &call(
                &registry,
                "findings_list",
                json!({"limit": 1, "cursor": cursor}),
            ),
            &ctx,
        )
        .unwrap();
        assert_eq!(second["content"]["items"][0]["index"], json!(1));
        // A foreign cursor is refused; an out-of-range limit is clamped.
        assert!(
            answer(
                &call(&registry, "findings_list", json!({"cursor": "nonsense"})),
                &ctx
            )
            .is_err()
        );
        let big = answer(
            &call(&registry, "findings_list", json!({"limit": 1_000_000})),
            &ctx,
        )
        .unwrap();
        assert_eq!(big["warnings"].as_array().unwrap().len(), 1, "{big}");
        // Filter by rule.
        let rule = content["items"][0]["rule"].as_str().unwrap().to_owned();
        let only = answer(
            &call(
                &registry,
                "findings_list",
                json!({"code": rule.to_lowercase()}),
            ),
            &ctx,
        )
        .unwrap();
        assert!(
            only["content"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["rule"] == rule.as_str())
        );
        // The card is ad.card/1 with its text.
        let card = answer(&call(&registry, "finding_card", json!({"index": 0})), &ctx).unwrap();
        assert_eq!(card["content"]["card"]["schema"], "ad.card/1");
        assert!(!card["content"]["text"].as_str().unwrap().is_empty());
        let missing = answer(
            &call(&registry, "finding_card", json!({"index": 99999})),
            &ctx,
        );
        assert_eq!(missing.unwrap_err().code, Code::NotFound);
        // No deeper scan yet: a reason the agent can act on.
        assert_eq!(
            answer(&call(&registry, "scan_cards", json!({})), &ctx)
                .unwrap_err()
                .code,
            Code::NotScanned
        );
    }

    #[test]
    fn the_endpoint_is_removed_only_when_it_is_ours() {
        let dir = std::env::temp_dir().join(format!("ad-agent-endpoint-{}", std::process::id()));
        let path = endpoint_path(&dir);
        write_endpoint(&path, &endpoint(r"\\.\pipe\x", "2.21.0", 1)).unwrap();
        let read: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(read["protocol"], "ad.agent/1");
        assert_eq!(read["pid"], json!(std::process::id()));
        std::fs::write(&path, br#"{"pid": 1}"#).unwrap();
        remove_endpoint(&path);
        assert!(path.exists(), "another AD's endpoint stays");
        write_endpoint(&path, &endpoint(r"\\.\pipe\x", "2.21.0", 1)).unwrap();
        remove_endpoint(&path);
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
