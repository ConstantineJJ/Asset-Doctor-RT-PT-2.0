//! AD's functions as tools (ADR-0085): a registry the desktop fills, the
//! `tools/list` description, and a lenient check of call arguments.
//!
//! Leniency (owner 2026-12-16): only what AD cannot interpret is refused — a
//! missing required argument, a wrong type, a value outside an `enum`.
//! Unknown arguments are kept, values outside `minimum`/`maximum` are
//! clamped, whole floats are taken as integers; each of these is reported
//! in `warnings` so the agent knows what AD did with its input.
use crate::rpc::{Code, Error};
use serde_json::{Map, Value, json};

/// What a tool may do; each kind has its own owner switch (ADR-0085).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Read,
    Analyse,
    Edit,
    Handoff,
}
impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Read => "read",
            Kind::Analyse => "analyse",
            Kind::Edit => "edit",
            Kind::Handoff => "handoff",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    /// MCP-safe: `[a-z0-9_]`, 1–64 bytes, starts with a letter.
    pub name: String,
    pub title: String,
    pub description: String,
    pub kind: Kind,
    /// JSON Schema of the arguments (an object schema).
    pub input_schema: Value,
}

#[derive(Default)]
pub struct Registry {
    tools: Vec<Tool>,
}
impl Registry {
    pub fn new() -> Self {
        Self::default()
    }
    /// Adds a tool; a bad name, a duplicate or a non-object schema is a
    /// programming error reported to the caller.
    pub fn add(&mut self, tool: Tool) -> Result<(), String> {
        let name_ok = !tool.name.is_empty()
            && tool.name.len() <= 64
            && tool.name.as_bytes()[0].is_ascii_lowercase()
            && tool
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !name_ok {
            return Err(format!("tool name {:?} is not [a-z][a-z0-9_]*", tool.name));
        }
        if self.get(&tool.name).is_some() {
            return Err(format!("tool {:?} is registered twice", tool.name));
        }
        if tool.input_schema.get("type") != Some(&json!("object")) {
            return Err(format!(
                "tool {:?}: input_schema must be an object schema",
                tool.name
            ));
        }
        self.tools.push(tool);
        Ok(())
    }
    pub fn get(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|t| t.name == name)
    }
    pub fn len(&self) -> usize {
        self.tools.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }
    /// The `tools/list` answer; `allowed` says which kinds are switched on.
    pub fn list(&self, allowed: impl Fn(Kind) -> bool) -> Value {
        json!({
            "tools": self.tools.iter().map(|t| json!({
                "name": t.name,
                "title": t.title,
                "description": t.description,
                "kind": t.kind.name(),
                "input_schema": t.input_schema,
                "enabled": allowed(t.kind),
            })).collect::<Vec<_>>()
        })
    }
}

/// A checked `tools/call`.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub tool: String,
    pub kind: Kind,
    pub arguments: Map<String, Value>,
    /// Edits: the revision the agent saw; a different current one is stale.
    pub expected_revision: Option<u64>,
    /// Edits: the same key twice applies once.
    pub key: Option<String>,
    /// What AD changed or ignored in the input; goes back in the answer.
    pub warnings: Vec<String>,
}

/// Reads `tools/call` parameters against the registry.
pub fn call(registry: &Registry, params: &Map<String, Value>) -> Result<Call, Error> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(Code::InvalidParams, "name must be a tool name"))?;
    let tool = registry.get(name).ok_or_else(|| {
        Error::new(Code::UnknownTool, format!("AD has no tool {name:?}")).with("tool", json!(name))
    })?;
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(arguments)) => arguments.clone(),
        Some(_) => {
            return Err(Error::new(
                Code::InvalidParams,
                "arguments must be an object",
            ));
        }
    };
    let mut warnings = Vec::new();
    let expected_revision = match params.get("expected_revision") {
        None | Some(Value::Null) => None,
        Some(v) => Some(whole(v).ok_or_else(|| {
            Error::new(
                Code::InvalidParams,
                "expected_revision must be a non-negative integer",
            )
        })?),
    };
    let key = match params.get("key") {
        None | Some(Value::Null) => None,
        Some(Value::String(key)) => Some(key.clone()),
        Some(_) => return Err(Error::new(Code::InvalidParams, "key must be a string")),
    };
    for extra in params
        .keys()
        .filter(|k| !["name", "arguments", "expected_revision", "key"].contains(&k.as_str()))
    {
        warnings.push(format!("unknown call field {extra:?} ignored"));
    }
    let arguments = check(&tool.input_schema, arguments, &mut warnings)?;
    Ok(Call {
        tool: tool.name.clone(),
        kind: tool.kind,
        arguments,
        expected_revision,
        key,
        warnings,
    })
}

/// A non-negative whole number, also when written as `3.0`.
fn whole(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| {
        v.as_f64()
            .filter(|f| f.fract() == 0. && *f >= 0. && *f <= u64::MAX as f64)
            .map(|f| f as u64)
    })
}

/// Checks `arguments` against an object schema (the subset AD's tools use:
/// `properties`, `required`, `type`, `enum`, `minimum`, `maximum`,
/// `default`, `items.type`).
pub fn check(
    schema: &Value,
    mut arguments: Map<String, Value>,
    warnings: &mut Vec<String>,
) -> Result<Map<String, Value>, Error> {
    let empty = Map::new();
    let properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    for required in schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let present = arguments.get(required).is_some_and(|v| !v.is_null());
        if !present
            && properties
                .get(required)
                .and_then(|p| p.get("default"))
                .is_none()
        {
            return Err(
                Error::new(Code::InvalidParams, format!("{required} is required"))
                    .with("argument", json!(required)),
            );
        }
    }
    for (name, property) in properties {
        match arguments.get_mut(name) {
            None | Some(Value::Null) => {
                if let Some(default) = property.get("default") {
                    arguments.insert(name.clone(), default.clone());
                }
            }
            Some(value) => check_value(name, property, value, warnings)?,
        }
    }
    for name in arguments.keys().filter(|k| !properties.contains_key(*k)) {
        warnings.push(format!(
            "unknown argument {name:?} kept but not used by this tool"
        ));
    }
    Ok(arguments)
}

fn check_value(
    name: &str,
    property: &Value,
    value: &mut Value,
    warnings: &mut Vec<String>,
) -> Result<(), Error> {
    let wrong = |expected: &str| {
        Error::new(Code::InvalidParams, format!("{name} must be {expected}"))
            .with("argument", json!(name))
    };
    match property.get("type").and_then(Value::as_str) {
        Some("integer") => {
            let n = value
                .as_i64()
                .or_else(|| {
                    value
                        .as_f64()
                        .filter(|f| f.fract() == 0. && f.abs() < 9.0e15)
                        .map(|f| f as i64)
                })
                .ok_or_else(|| wrong("an integer"))?;
            if !value.is_i64() && !value.is_u64() {
                warnings.push(format!("{name}: {value} taken as {n}"));
            }
            let clamped = clamp(name, n as f64, property, warnings) as i64;
            *value = json!(clamped);
        }
        Some("number") => {
            let n = value.as_f64().ok_or_else(|| wrong("a number"))?;
            *value = json!(clamp(name, n, property, warnings));
        }
        Some("string") if !value.is_string() => return Err(wrong("a string")),
        Some("boolean") if !value.is_boolean() => return Err(wrong("true or false")),
        Some("object") if !value.is_object() => return Err(wrong("an object")),
        Some("array") => {
            let items = value.as_array().ok_or_else(|| wrong("a list"))?;
            if let Some(item_type) = property.pointer("/items/type").and_then(Value::as_str) {
                let fits = |v: &Value| match item_type {
                    "string" => v.is_string(),
                    "integer" => v.is_i64() || v.is_u64(),
                    "number" => v.is_number(),
                    "boolean" => v.is_boolean(),
                    "object" => v.is_object(),
                    _ => true,
                };
                if !items.iter().all(fits) {
                    return Err(wrong(&format!("a list of {item_type}")));
                }
            }
        }
        _ => {}
    }
    if let Some(choices) = property.get("enum").and_then(Value::as_array)
        && !choices.contains(value)
    {
        return Err(wrong(&format!("one of {}", Value::Array(choices.clone())))
            .with("choices", Value::Array(choices.clone())));
    }
    Ok(())
}

fn clamp(name: &str, n: f64, property: &Value, warnings: &mut Vec<String>) -> f64 {
    let min = property.get("minimum").and_then(Value::as_f64);
    let max = property.get("maximum").and_then(Value::as_f64);
    let clamped = n.max(min.unwrap_or(f64::MIN)).min(max.unwrap_or(f64::MAX));
    if clamped != n {
        warnings.push(format!("{name}: {n} is out of range, {clamped} used"));
    }
    clamped
}

/// The answer of a tool: its content, the snapshot it was taken from, and
/// what the agent should know about the input and the certainty of it.
pub fn envelope(
    content: Value,
    snapshot: Option<(u64, u64)>,
    warnings: &[String],
    uncertainty: &[String],
) -> Value {
    json!({
        "content": content,
        "document": snapshot.map(|s| s.0),
        "revision": snapshot.map(|s| s.1),
        "warnings": warnings,
        "uncertainty": uncertainty,
    })
}

/// Where the next page of a list starts: the revision it belongs to and the
/// offset (a tool helper; opaque to the agent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub revision: u64,
    pub offset: usize,
}
impl Cursor {
    pub fn text(&self) -> String {
        format!("{}:{}", self.revision, self.offset)
    }
    pub fn parse(text: &str) -> Option<Self> {
        let (revision, offset) = text.split_once(':')?;
        Some(Self {
            revision: revision.parse().ok()?,
            offset: offset.parse().ok()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn findings_tool() -> Tool {
        Tool {
            name: "findings_list".into(),
            title: "Находки".into(),
            description: "Findings of one revision, page by page.".into(),
            kind: Kind::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "document": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 100},
                    "severity": {"type": "string", "enum": ["warning", "information"]},
                    "rules": {"type": "array", "items": {"type": "string"}},
                    "zoom": {"type": "number", "minimum": 0.5, "maximum": 4},
                },
                "required": ["document"],
            }),
        }
    }
    fn registry() -> Registry {
        let mut registry = Registry::new();
        registry.add(findings_tool()).expect("registered");
        registry
    }
    fn call_with(params: Value) -> Result<Call, Error> {
        call(&registry(), params.as_object().expect("object"))
    }

    #[test]
    fn the_registry_refuses_bad_names_duplicates_and_schemas() {
        let mut registry = registry();
        assert!(registry.add(findings_tool()).is_err());
        for name in ["", "Findings", "find-list", "9a", "a.b"] {
            let tool = Tool {
                name: name.into(),
                ..findings_tool()
            };
            assert!(registry.add(tool).is_err(), "{name:?}");
        }
        let tool = Tool {
            name: "other".into(),
            input_schema: json!({"type": "array"}),
            ..findings_tool()
        };
        assert!(registry.add(tool).is_err());
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn the_list_describes_tools_and_their_switches() {
        let list = registry().list(|kind| kind != Kind::Read);
        let tool = &list["tools"][0];
        assert_eq!(tool["name"], json!("findings_list"));
        assert_eq!(tool["kind"], json!("read"));
        assert_eq!(tool["enabled"], json!(false));
        assert_eq!(tool["input_schema"]["required"], json!(["document"]));
    }

    #[test]
    fn lenient_arguments_are_taken_and_reported() {
        let call = call_with(json!({
            "name": "findings_list",
            "arguments": {"document": 2.0, "limit": 99999, "zoom": 0.1, "mood": "curious"},
            "expected_revision": 7,
            "key": "k1",
            "trace": true,
        }))
        .expect("accepted");
        assert_eq!(call.arguments["document"], json!(2));
        assert_eq!(call.arguments["limit"], json!(5000));
        assert_eq!(call.arguments["zoom"], json!(0.5));
        assert_eq!(call.arguments["mood"], json!("curious"));
        assert_eq!(call.expected_revision, Some(7));
        assert_eq!(call.key.as_deref(), Some("k1"));
        assert_eq!(call.kind, Kind::Read);
        let all = call.warnings.join("\n");
        for expected in [
            "document: 2.0 taken as 2",
            "limit",
            "zoom",
            "\"mood\"",
            "\"trace\"",
        ] {
            assert!(all.contains(expected), "{expected} in {all}");
        }
    }

    #[test]
    fn defaults_fill_missing_arguments_without_warnings() {
        let call = call_with(json!({"name": "findings_list", "arguments": {"document": 1}}))
            .expect("accepted");
        assert_eq!(call.arguments["limit"], json!(100));
        assert!(call.warnings.is_empty(), "{:?}", call.warnings);
    }

    #[test]
    fn only_what_ad_cannot_interpret_is_refused() {
        let refused = |params: Value| call_with(params).expect_err("refused");
        let unknown = refused(json!({"name": "repair_everything"}));
        assert_eq!(unknown.code, Code::UnknownTool);
        for arguments in [
            json!({}),
            json!({"document": "two"}),
            json!({"document": 1.5}),
            json!({"document": 1, "severity": "fatal"}),
            json!({"document": 1, "rules": [12]}),
            json!({"document": 1, "zoom": "big"}),
        ] {
            let error = refused(json!({"name": "findings_list", "arguments": arguments}));
            assert_eq!(error.code, Code::InvalidParams, "{arguments}");
        }
        assert_eq!(
            refused(json!({"name": "findings_list", "arguments": [1]})).code,
            Code::InvalidParams
        );
        assert_eq!(
            refused(json!({"name": "findings_list", "arguments": {"document": 1}, "expected_revision": -3}))
                .code,
            Code::InvalidParams
        );
    }

    #[test]
    fn the_envelope_carries_snapshot_warnings_and_uncertainty() {
        let answer = envelope(
            json!({"findings": []}),
            Some((2, 9)),
            &["limit clamped".into()],
            &["scan level fast: deep rules not run".into()],
        );
        assert_eq!(answer["document"], json!(2));
        assert_eq!(answer["revision"], json!(9));
        assert_eq!(answer["warnings"][0], json!("limit clamped"));
        assert_eq!(
            answer["uncertainty"][0],
            json!("scan level fast: deep rules not run")
        );
        assert_eq!(envelope(json!(1), None, &[], &[])["document"], Value::Null);
    }

    #[test]
    fn a_cursor_round_trips() {
        let cursor = Cursor {
            revision: 9,
            offset: 300,
        };
        assert_eq!(Cursor::parse(&cursor.text()), Some(cursor));
        assert_eq!(Cursor::parse("9"), None);
        assert_eq!(Cursor::parse("-1:3"), None);
    }
}
