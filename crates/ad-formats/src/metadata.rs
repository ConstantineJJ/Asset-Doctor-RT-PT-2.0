//! Bounded strict metadata for changed exports; viewing policy remains separate.
use ad_document::{AssetError, AssetResult, Cancellation, ErrorCode};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::fmt;

pub(crate) fn unsupported() -> AssetError {
    AssetError::new(
        ErrorCode::Unsupported,
        "Файл устроен так, что AD не может переписать его без потерь (нестандартные блоки GLB, разреженные или внешние данные геометрии). Изменения не записываются, исходный файл не тронут.",
    )
}

/// ADR-0073: a primitive extension kept on a changed primitive. The n-gon hint
/// of FB_ngon_encoding is removed from it (the triangles stay exactly the ones
/// shown); material variants map materials, not triangles.
pub(crate) const NGON: &str = "FB_ngon_encoding";
const PRIMITIVE_KEPT: [&str; 2] = [NGON, "KHR_materials_variants"];

pub(crate) fn present(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Object(map)) => !map.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(_) => true,
    }
}

/// ADR-0071 (R7) / ADR-0073: a primitive whose triangles change keeps the
/// rest of the file verbatim; refused only when its own metadata could point
/// at triangles by number — primitive extras, an extension of its mesh, an
/// unknown primitive extension or an extension of its index accessor.
/// Returns the index accessor's extras for the new index accessor.
pub(crate) fn changed_primitive(
    meta: &Value,
    mesh: usize,
    primitive: usize,
) -> AssetResult<Option<Value>> {
    let refused = |what: String| {
        AssetError::new(
            ErrorCode::Unsupported,
            format!(
                "У этой детали в файле есть свои метаданные ({what}). Они могут ссылаться на треугольники по номеру, и правка их испортит, поэтому эта правка детали не выполняется. Исходный файл не тронут."
            ),
        )
    };
    let invalid = || AssetError::new(ErrorCode::InvalidFormat, "GLB metadata is inconsistent");
    let mesh_entry = meta
        .get("meshes")
        .and_then(|m| m.get(mesh))
        .ok_or_else(invalid)?;
    if let Some(Value::Object(extensions)) = mesh_entry.get("extensions")
        && let Some(name) = extensions.keys().next()
    {
        return Err(refused(format!("расширение меша {name}")));
    }
    let entry = mesh_entry
        .get("primitives")
        .and_then(|p| p.get(primitive))
        .ok_or_else(invalid)?;
    if present(entry.get("extras")) {
        return Err(refused("extras примитива".into()));
    }
    match entry.get("extensions") {
        None | Some(Value::Null) => {}
        Some(Value::Object(extensions)) => {
            if let Some(name) = extensions
                .keys()
                .find(|k| !PRIMITIVE_KEPT.contains(&k.as_str()))
            {
                return Err(refused(format!("расширение примитива {name}")));
            }
        }
        Some(_) => return Err(refused("extensions примитива".into())),
    }
    let Some(old) = entry.get("indices") else {
        return Ok(None);
    };
    let accessor = old
        .as_u64()
        .and_then(|i| meta.get("accessors")?.get(usize::try_from(i).ok()?))
        .ok_or_else(invalid)?;
    if let Some(Value::Object(extensions)) = accessor.get("extensions")
        && let Some(name) = extensions.keys().next()
    {
        return Err(refused(format!("расширение индексов {name}")));
    }
    Ok(accessor.get("extras").filter(|v| !v.is_null()).cloned())
}

/// ADR-0073: the n-gon hint leaves a primitive whose triangles changed; the
/// extension leaves extensionsUsed / extensionsRequired when no primitive
/// uses it any more.
pub(crate) fn drop_ngon(meta: &mut Value, mesh: usize, primitive: usize) {
    let Some(entry) = meta
        .get_mut("meshes")
        .and_then(|m| m.get_mut(mesh))
        .and_then(|m| m.get_mut("primitives"))
        .and_then(|p| p.get_mut(primitive))
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    let empty = match entry.get_mut("extensions").and_then(Value::as_object_mut) {
        Some(extensions) => {
            if extensions.remove(NGON).is_none() {
                return;
            }
            extensions.is_empty()
        }
        None => return,
    };
    if empty {
        entry.remove("extensions");
    }
    let used = meta
        .get("meshes")
        .and_then(Value::as_array)
        .is_some_and(|meshes| {
            meshes.iter().any(|m| {
                m.get("primitives")
                    .and_then(Value::as_array)
                    .is_some_and(|p| {
                        p.iter()
                            .any(|p| p.get("extensions").and_then(|e| e.get(NGON)).is_some())
                    })
            })
        });
    if used {
        return;
    }
    let Some(root) = meta.as_object_mut() else {
        return;
    };
    for key in ["extensionsUsed", "extensionsRequired"] {
        let now_empty = match root.get_mut(key).and_then(Value::as_array_mut) {
            Some(names) => {
                names.retain(|n| n.as_str() != Some(NGON));
                names.is_empty()
            }
            None => false,
        };
        if now_empty {
            root.remove(key);
        }
    }
}
struct Context<'a> {
    nodes: usize,
    max: usize,
    code: Option<ErrorCode>,
    cancel: &'a Cancellation,
}
struct Seed<'a, 'b> {
    ctx: &'a mut Context<'b>,
    depth: usize,
}
impl<'de> DeserializeSeed<'de> for Seed<'_, '_> {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        if self.ctx.cancel.check().is_err() {
            self.ctx.code = Some(ErrorCode::Cancelled);
            return Err(de::Error::custom("cancelled"));
        }
        if self.depth > 64 || self.ctx.nodes >= self.ctx.max {
            self.ctx.code = Some(ErrorCode::ResourceLimit);
            return Err(de::Error::custom("metadata complexity limit"));
        }
        self.ctx.nodes += 1;
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Seed<'_, '_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("bounded JSON value")
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("nonfinite JSON"))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.into()))
    }
    fn visit_string<E: de::Error>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(v) = seq.next_element_seed(Seed {
            ctx: self.ctx,
            depth: self.depth + 1,
        })? {
            values.try_reserve(1).map_err(|_| {
                self.ctx.code = Some(ErrorCode::ResourceLimit);
                de::Error::custom("metadata allocation")
            })?;
            values.push(v);
        }
        Ok(Value::Array(values))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if values.contains_key(&key) {
                self.ctx.code = Some(ErrorCode::Unsupported);
                return Err(de::Error::custom("duplicate metadata member"));
            }
            let value = map.next_value_seed(Seed {
                ctx: self.ctx,
                depth: self.depth + 1,
            })?;
            values.insert(key, value);
        }
        Ok(Value::Object(values))
    }
}
pub(crate) fn parse(
    bytes: &[u8],
    max: usize,
    cancel: &Cancellation,
) -> AssetResult<(Value, usize)> {
    let mut ctx = Context {
        nodes: 0,
        max,
        code: None,
        cancel,
    };
    let mut parser = serde_json::Deserializer::from_slice(bytes);
    let result = Seed {
        ctx: &mut ctx,
        depth: 0,
    }
    .deserialize(&mut parser)
    .and_then(|v| {
        parser.end()?;
        Ok(v)
    });
    result.map(|v| (v, ctx.nodes)).map_err(|e| {
        AssetError::new(
            ctx.code.unwrap_or(ErrorCode::InvalidFormat),
            format!("Export metadata refused: {e}"),
        )
    })
}

/// ADR-0073: accessor min / max must be typed numbers of the accessor's
/// shape (gltf-json leaves them untyped); the rest of the file is kept as
/// it is, so this is the one whole-file check a changed export adds.
pub(crate) fn accessor_bounds(meta: &Value, cancel: &Cancellation) -> AssetResult<()> {
    let Some(accessors) = meta.get("accessors") else {
        return Ok(());
    };
    for (i, accessor) in accessors
        .as_array()
        .ok_or_else(unsupported)?
        .iter()
        .enumerate()
    {
        if i % 4096 == 0 {
            cancel.check()?;
        }
        let object = accessor.as_object().ok_or_else(unsupported)?;
        let components = match object.get("type").and_then(Value::as_str) {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4" | "MAT2") => 4,
            Some("MAT3") => 9,
            Some("MAT4") => 16,
            _ => return Err(unsupported()),
        };
        let component_type = object
            .get("componentType")
            .and_then(Value::as_u64)
            .ok_or_else(unsupported)?;
        for key in ["min", "max"] {
            if let Some(bound) = object.get(key) {
                let values = bound.as_array().ok_or_else(unsupported)?;
                if values.len() != components {
                    return Err(unsupported());
                }
                for v in values {
                    let n = v.as_f64().ok_or_else(unsupported)?;
                    let valid = match component_type {
                        5120 => n.fract() == 0. && (-128. ..=127.).contains(&n),
                        5121 => n.fract() == 0. && (0. ..=255.).contains(&n),
                        5122 => n.fract() == 0. && (-32768. ..=32767.).contains(&n),
                        5123 => n.fract() == 0. && (0. ..=65535.).contains(&n),
                        5125 => n.fract() == 0. && (0. ..=u32::MAX as f64).contains(&n),
                        5126 => n.is_finite() && n.abs() <= f32::MAX as f64,
                        _ => false,
                    };
                    if !valid {
                        return Err(unsupported());
                    }
                }
            }
        }
    }
    Ok(())
}
/// ADR-0041 amendment: a placement-only export rewrites the root node
/// transforms and keeps every other member verbatim, so extras, extensions
/// and unknown fields are allowed. Animations and skins are refused: they can
/// drive or depend on the root transforms.
pub(crate) fn placement_only(value: &Value, cancel: &Cancellation) -> AssetResult<()> {
    cancel.check()?;
    let object = value.as_object().ok_or_else(unsupported)?;
    for key in ["animations", "skins"] {
        if object
            .get(key)
            .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        {
            return Err(AssetError::new(
                ErrorCode::Unsupported,
                "Moving a model with animations or skins is not supported yet",
            ));
        }
    }
    if !object.get("nodes").is_some_and(Value::is_array) {
        return Err(unsupported());
    }
    Ok(())
}

/// ADR-0071 (R8): every number of the source JSON keeps its exact value when
/// the metadata is parsed and written again — an integer within i64 / u64,
/// any other number equal, as a decimal, to the shortest form of its f64.
/// Otherwise a rewriting export is refused (before «Применить» for a repair)
/// instead of rounding the file's own data, such as a large ID in extras.
pub(crate) fn exact_numbers(json: &[u8], cancel: &Cancellation) -> AssetResult<()> {
    let (mut i, mut steps) = (0usize, 0usize);
    let (mut in_string, mut escaped) = (false, false);
    while i < json.len() {
        steps += 1;
        if steps % 65536 == 0 {
            cancel.check()?;
        }
        let b = json[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            i += 1;
            continue;
        }
        if b == b'-' || b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < json.len()
                && matches!(json[i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
            {
                i += 1;
            }
            let token = std::str::from_utf8(&json[start..i]).unwrap_or("?");
            if !exact_number(token) {
                let shown: String = token.chars().take(40).collect();
                return Err(AssetError::new(
                    ErrorCode::Unsupported,
                    format!(
                        "В метаданных файла есть число {shown}, которое при перезаписи изменилось бы (оно не помещается в точный формат чисел). Изменения не записываются, исходный файл не тронут."
                    ),
                ));
            }
            continue;
        }
        i += 1;
    }
    Ok(())
}
pub(crate) fn exact_number(token: &str) -> bool {
    if !token.contains(['.', 'e', 'E']) {
        return token.parse::<i64>().is_ok() || token.parse::<u64>().is_ok();
    }
    let Ok(value) = token.parse::<f64>() else {
        return false;
    };
    let Some(source) = decimal(token).filter(|_| value.is_finite()) else {
        return false;
    };
    if decimal(&format!("{value:e}")).as_ref() == Some(&source) {
        return true;
    }
    // ADR-0073: a token of at most 17 significant digits that is its own
    // f64 correctly rounded to that many digits carries nothing beyond the
    // f64 — e.g. 2.9802322387695312e-08 (Python), which the writer spells
    // 2.9802322387695313e-8 (the exact value ends in …3125, a tie).
    let digits = source.1.len();
    (1..=17).contains(&digits)
        && decimal(&format!("{value:.*e}", digits - 1)).as_ref() == Some(&source)
}
/// Canonical decimal: sign, significant digits without leading or trailing
/// zeros, and the power of ten of the last digit; zero has no digits.
fn decimal(text: &str) -> Option<(bool, String, i64)> {
    let (negative, rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(at) => (&rest[..at], rest[at + 1..].parse::<i64>().ok()?),
        None => (rest, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let mut power = exponent.checked_sub(i64::try_from(fraction.len()).ok()?)?;
    let mut digits: String = whole.chars().chain(fraction.chars()).collect();
    if !digits.bytes().all(|d| d.is_ascii_digit()) {
        return None;
    }
    digits = digits.trim_start_matches('0').to_string();
    while digits.ends_with('0') {
        digits.pop();
        power = power.checked_add(1)?;
    }
    if digits.is_empty() {
        return Some((false, String::new(), 0));
    }
    Some((negative, digits, power))
}
