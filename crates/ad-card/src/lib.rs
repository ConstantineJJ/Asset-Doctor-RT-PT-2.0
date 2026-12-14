//! ADR-0078: the diagnostic card v1 (`ad.card/1`).
//!
//! One card is one JSON object about one finding: the file it was found in
//! (SHA-256), the AD snapshot (session, document, revision), the declared
//! spaces, the authoritative address (glTF mesh/primitive, domain, ordinals,
//! corners), the element samples with their positions and file origins, the
//! instances that draw the primitive, the completeness of the list and the
//! finding's fingerprint. `hints` are for navigation only.
//!
//! The short Russian text is generated from the JSON by [`text`] and never
//! written by hand, so the two cannot disagree.
use ad_analysis::{Code, ComponentSample, Element, Finding, Report, Samples, Severity};
use ad_document::{
    AssetDocument, AssetError, AssetResult, Cancellation, DocumentView, ErrorCode, MeshId,
    TriangleOrigin, VertexOrigin,
};
use serde_json::{Map, Value, json};

pub const SCHEMA: &str = "ad.card/1";
/// ADR-0078 §6: tolerance for finding an element by position.
pub const ABS_TOL: f64 = 1e-6;
pub const REL_TOL: f64 = 1e-5;

/// The GLB bytes as opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}
impl Source {
    pub fn of(document: &AssetDocument) -> Self {
        let mut h = ad_document::sha256::Sha256::new();
        h.update(document.source());
        Self {
            name: document.name().to_owned(),
            bytes: document.source().len() as u64,
            sha256: ad_document::sha256::hex(&h.finish()),
        }
    }
}

/// Everything shared by the cards of one report: the source digest, the
/// instances' world matrices and the parent of every node.
pub struct Cards<'a> {
    document: &'a AssetDocument,
    report: &'a Report,
    source: Source,
    session: u64,
    worlds: Vec<Option<[[f32; 4]; 4]>>,
    parents: Vec<Option<usize>>,
}

fn refused(message: &str) -> AssetError {
    AssetError::new(ErrorCode::InvalidFormat, message)
}

fn rule(code: Code) -> String {
    format!("G{:03}", code as usize + 1)
}

fn point(p: [f32; 3]) -> Value {
    json!([f64::from(p[0]), f64::from(p[1]), f64::from(p[2])])
}

fn vertex_origin(origin: VertexOrigin) -> Value {
    match origin {
        VertexOrigin::File(i) => json!({ "file": i }),
        VertexOrigin::FileMany(all) => json!({ "file_many": all }),
        VertexOrigin::Unknown => json!("unknown"),
    }
}

fn triangle_origin(origin: TriangleOrigin) -> Value {
    match origin {
        TriangleOrigin::File(i) => json!({ "file": i }),
        TriangleOrigin::Unknown => json!("unknown"),
    }
}

/// The rotation key G002 compares triangles by (the same face, same winding).
fn rotation_key(face: [u32; 3]) -> [u32; 3] {
    let [a, b, c] = face;
    [a, b, c].min([b, c, a]).min([c, a, b])
}

fn space() -> Value {
    json!({
        "units": "metre",
        "axes": "gltf",
        "primary": "primitive_local_rest",
        "matrix_layout": "column_major_16",
        "point_rule": "p_world = world_from_mesh · [p_local, 1]",
        "world": "the scene as AD shows it at this snapshot (model placement and object edits included)",
        "to_blender": {
            "point": "(x, y, z)_gltf → (x, −z, y)_blender",
            "vector": "linear part only (no translation)",
            "normal": "inverse-transpose of the linear part, then normalise",
            "unit_scale": "divide by scene.unit_settings.scale_length",
            "apply_once": "never to data already imported by Blender's glTF importer",
            "mirrored": "if det(world_from_mesh) < 0, triangle winding flips"
        }
    })
}

fn determinant(m: &[[f32; 4]; 4]) -> f64 {
    let c = |i: usize, j: usize| f64::from(m[i][j]);
    // Columns m[0..3], rows 0..3 of the linear part.
    c(0, 0) * (c(1, 1) * c(2, 2) - c(2, 1) * c(1, 2))
        - c(1, 0) * (c(0, 1) * c(2, 2) - c(2, 1) * c(0, 2))
        + c(2, 0) * (c(0, 1) * c(1, 2) - c(1, 1) * c(0, 2))
}

impl<'a> Cards<'a> {
    /// Refused when the report is not of the document's current revision.
    pub fn new(
        document: &'a AssetDocument,
        report: &'a Report,
        session: u64,
        cancel: &Cancellation,
    ) -> AssetResult<Self> {
        if !report.matches(document) {
            return Err(refused(
                "The analysis is not of the current revision; cards are not issued",
            ));
        }
        let view = document.view();
        let worlds = view.node_worlds(None, cancel)?;
        let mut parents = vec![None; document.nodes().len()];
        for (i, node) in document.nodes().iter().enumerate() {
            for child in &node.children {
                if let Some(slot) = parents.get_mut(child.0) {
                    *slot = Some(i);
                }
            }
        }
        Ok(Self {
            document,
            report,
            source: Source::of(document),
            session,
            worlds,
            parents,
        })
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    /// Every card of the report, in its finding order.
    pub fn all(&self, cancel: &Cancellation) -> AssetResult<Vec<Value>> {
        self.report
            .findings
            .iter()
            .map(|f| self.card(f, cancel))
            .collect()
    }

    /// The nodes that draw `mesh`: scene 0, the chain from a root, the world
    /// matrix and whether it mirrors.
    fn instances(
        &self,
        mesh: MeshId,
        cancel: &Cancellation,
    ) -> AssetResult<Vec<(Value, Vec<String>)>> {
        let nodes = self.document.nodes();
        let mut out = Vec::new();
        for (i, node) in nodes.iter().enumerate() {
            cancel.check()?;
            if !node.meshes.contains(&mesh) {
                continue;
            }
            let Some(world) = self.worlds.get(i).copied().flatten() else {
                continue; // detached or not in the scene: not drawn
            };
            let mut chain = vec![i];
            let mut at = i;
            while let Some(parent) = self.parents[at] {
                if chain.contains(&parent) || chain.len() > nodes.len() {
                    break;
                }
                chain.push(parent);
                at = parent;
            }
            chain.reverse();
            let names = chain.iter().map(|&n| nodes[n].name.clone()).collect();
            let matrix: Vec<f64> = world.iter().flatten().map(|&v| f64::from(v)).collect();
            out.push((
                json!({
                    "scene": 0,
                    "node": i,
                    "chain": chain,
                    "world_from_mesh": matrix,
                    "mirrored": determinant(&world) < 0.,
                }),
                names,
            ));
        }
        Ok(out)
    }

    /// One finding's card. Refused when the finding's primitive is missing.
    pub fn card(&self, finding: &Finding, cancel: &Cancellation) -> AssetResult<Value> {
        cancel.check()?;
        let document = self.document;
        let view = document.view();
        let mesh = view
            .primitives()
            .get(finding.mesh.0)
            .ok_or_else(|| refused("The finding's primitive is not in this document"))?;
        let indices = view.indices(finding.mesh);
        let positions = &mesh.positions;
        let corners = |t: u32| -> [u32; 3] {
            let i = t as usize * 3;
            [indices[i], indices[i + 1], indices[i + 2]]
        };
        let at = |v: u32| positions[v as usize];

        // The primitive's own rest bounds: the tolerance's diagonal.
        let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for p in positions {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        let diagonal = if positions.is_empty() {
            0.
        } else {
            (0..3)
                .map(|k| (f64::from(max[k]) - f64::from(min[k])).powi(2))
                .sum::<f64>()
                .sqrt()
        };

        let file = document.file_primitive(finding.mesh);
        let file_address = match file {
            Some(f) => json!({ "mesh": f.mesh, "primitive": f.primitive }),
            None => Value::Null,
        };
        let (domain, mut address, samples, points, keys) =
            self.samples(&view, finding, &corners, &at, cancel)?;
        address.insert("mesh".into(), file.map_or(Value::Null, |f| json!(f.mesh)));
        address.insert(
            "primitive".into(),
            file.map_or(Value::Null, |f| json!(f.primitive)),
        );
        address.insert("domain".into(), json!(domain));

        let listed = samples.len();
        let complete =
            finding.count <= listed || matches!(finding.samples, Samples::MissingUv { .. });
        let coverage = &self.report.coverage[finding.code as usize];
        let snapshot = json!({
            "session": self.session,
            "document": document.id().0,
            "revision": document.revision(),
        });
        let cursor = if complete {
            Value::Null
        } else {
            json!({
                "snapshot": snapshot,
                "rule": rule(finding.code),
                "algorithm": self.report.algorithm,
                "mesh": file.map(|f| f.mesh),
                "primitive": file.map(|f| f.primitive),
                "after": keys.last(),
            })
        };
        let instances = self.instances(finding.mesh, cancel)?;
        let node_path = instances
            .first()
            .map(|(_, names)| names.clone())
            .unwrap_or_default();
        let instances: Vec<Value> = instances.into_iter().map(|(v, _)| v).collect();
        let shared = instances.len();

        let mut hints = Map::new();
        hints.insert("ad_mesh_id".into(), json!(finding.mesh.0));
        hints.insert("file".into(), json!(document.name()));
        hints.insert("node_path".into(), json!(node_path));
        hints.insert("space".into(), json!("primitive_local_rest"));
        if !points.is_empty() {
            let n = points.len() as f64;
            let centre: Vec<f64> = (0..3)
                .map(|k| points.iter().map(|p| f64::from(p[k])).sum::<f64>() / n)
                .collect();
            hints.insert("centre".into(), json!(centre));
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for p in &points {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            hints.insert("bbox".into(), json!({ "min": point(lo), "max": point(hi) }));
        }
        // One triangle: its face normal, unless it is degenerate.
        if domain == "triangle" && listed == 1 && points.len() == 3 {
            let d = |a: [f32; 3], b: [f32; 3]| [0, 1, 2].map(|k| f64::from(b[k]) - f64::from(a[k]));
            let (u, v) = (d(points[0], points[1]), d(points[0], points[2]));
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if length > 0. && length.is_finite() {
                hints.insert("normal".into(), json!(n.map(|c| c / length)));
            }
        }

        let fingerprint = ad_analysis::fingerprint(&view, finding)?;
        Ok(json!({
            "schema": SCHEMA,
            "ad": env!("CARGO_PKG_VERSION"),
            "source": {
                "name": self.source.name,
                "bytes": self.source.bytes,
                "sha256": self.source.sha256,
            },
            "snapshot": snapshot,
            "analysis": {
                "algorithm": self.report.algorithm,
                "complete": coverage.is_complete(),
                "limit": coverage.reason.map(|r| format!("{r:?}")),
            },
            "space": space(),
            "tolerance": {
                "abs": ABS_TOL,
                "rel": REL_TOL,
                "diagonal": diagonal,
                "space": "primitive_local_rest",
            },
            "primitive": {
                "address": file_address,
                "vertices": positions.len(),
                "triangles": indices.len() / 3,
                "instances": instances,
                "shared": shared,
            },
            "address": Value::Object(address),
            "action": action(finding.code),
            "finding": {
                "rule": rule(finding.code),
                "severity": match finding.severity {
                    Severity::Warning => "warning",
                    Severity::Information => "information",
                },
                "algorithm": self.report.algorithm,
                "count": finding.count,
                "samples": samples,
                "list": if complete { "complete" } else { "sample" },
                "set_hash": finding.set.text(),
                "cursor": cursor,
                "fingerprint": fingerprint,
            },
            "hints": Value::Object(hints),
        }))
    }

    /// The domain, the address fields, the sample elements, their points and
    /// their element keys (ADR-0079), per rule.
    #[allow(clippy::type_complexity)]
    fn samples(
        &self,
        view: &DocumentView,
        finding: &Finding,
        corners: &dyn Fn(u32) -> [u32; 3],
        at: &dyn Fn(u32) -> [f32; 3],
        cancel: &Cancellation,
    ) -> AssetResult<(
        &'static str,
        Map<String, Value>,
        Vec<Value>,
        Vec<[f32; 3]>,
        Vec<u64>,
    )> {
        let mesh_id = finding.mesh;
        let mesh = view.primitive(mesh_id);
        let indices = view.indices(mesh_id);
        let mut address = Map::new();
        let mut samples = Vec::new();
        let mut points = Vec::new();
        let mut keys = Vec::new();
        let triangle = |t: u32, extra: &mut Map<String, Value>, points: &mut Vec<[f32; 3]>| {
            let c = corners(t);
            let ps = c.map(at);
            points.extend(ps);
            extra.insert("triangle".into(), json!(t));
            extra.insert("corners".into(), json!(c));
            extra.insert("points".into(), json!(ps.map(point)));
            extra.insert(
                "origin".into(),
                triangle_origin(view.triangle_origin(mesh_id, t)),
            );
        };
        let vertex = |v: u32, extra: &mut Map<String, Value>, points: &mut Vec<[f32; 3]>| {
            points.push(at(v));
            extra.insert("vertex".into(), json!(v));
            extra.insert("point".into(), point(at(v)));
            extra.insert(
                "origin".into(),
                vertex_origin(view.vertex_origin(mesh_id, v)),
            );
        };
        let domain = match &finding.samples {
            Samples::Indices {
                element,
                indices: ordinals,
            }
            | Samples::Uv {
                element,
                indices: ordinals,
                ..
            } => {
                if let Samples::Uv { set, .. } = &finding.samples {
                    address.insert("uv_set".into(), json!(set));
                }
                let uv = match &finding.samples {
                    Samples::Uv { set, .. } => mesh.source_uv(*set),
                    _ => None,
                };
                // G002: the kept triangle of each reported one is the
                // earliest with the same rotation key.
                let keeps: Vec<Option<u32>> = if finding.code == Code::DuplicateTriangle {
                    let wanted: Vec<[u32; 3]> =
                        ordinals.iter().map(|&t| rotation_key(corners(t))).collect();
                    let mut first = vec![None; wanted.len()];
                    for (t, face) in indices.as_chunks::<3>().0.iter().enumerate() {
                        if t % 4096 == 0 {
                            cancel.check()?;
                        }
                        let key = rotation_key(*face);
                        for (slot, w) in first.iter_mut().zip(&wanted) {
                            if slot.is_none() && *w == key {
                                *slot = Some(t as u32);
                            }
                        }
                    }
                    first
                } else {
                    vec![None; ordinals.len()]
                };
                // G012: the representative is the earliest vertex equal on
                // every stream.
                let streams = (finding.code == Code::DuplicateVertex)
                    .then(|| {
                        ad_analysis::VertexStreams::new(
                            mesh,
                            view.influences(mesh_id),
                            view.morph(mesh_id),
                        )
                        .ok()
                    })
                    .flatten();
                for (k, &ordinal) in ordinals.iter().enumerate() {
                    cancel.check()?;
                    let mut e = Map::new();
                    match element {
                        Element::Triangle => {
                            triangle(ordinal, &mut e, &mut points);
                            if let Some(keep) = keeps[k] {
                                e.insert("keeps".into(), json!(keep));
                            }
                            if let Some(uv) = uv {
                                let c = corners(ordinal);
                                e.insert(
                                    "uvs".into(),
                                    json!(c.map(|v| {
                                        uv.get(v as usize)
                                            .map(|t| [f64::from(t[0]), f64::from(t[1])])
                                    })),
                                );
                            }
                        }
                        Element::Vertex => {
                            vertex(ordinal, &mut e, &mut points);
                            if let Some(streams) = &streams
                                && let Some(r) = (0..ordinal).find(|&r| streams.same(r, ordinal))
                            {
                                e.insert("representative".into(), json!(r));
                            }
                            if let Some(t) = uv.and_then(|uv| uv.get(ordinal as usize)) {
                                e.insert("uv".into(), json!([f64::from(t[0]), f64::from(t[1])]));
                            }
                        }
                    }
                    keys.push(u64::from(ordinal));
                    samples.push(Value::Object(e));
                }
                address.insert("ordinals".into(), json!(ordinals));
                if *element == Element::Triangle {
                    address.insert(
                        "corners".into(),
                        json!(ordinals.iter().map(|&t| corners(t)).collect::<Vec<_>>()),
                    );
                    "triangle"
                } else {
                    "vertex"
                }
            }
            Samples::Edges(edges) => {
                let pairs: Vec<[u32; 2]> = edges
                    .iter()
                    .map(|e| [e[0].min(e[1]), e[0].max(e[1])])
                    .collect();
                let mut faces = vec![Vec::new(); pairs.len()];
                for (t, face) in indices.as_chunks::<3>().0.iter().enumerate() {
                    if t % 4096 == 0 {
                        cancel.check()?;
                    }
                    for (slot, pair) in faces.iter_mut().zip(&pairs) {
                        if face.contains(&pair[0]) && face.contains(&pair[1]) {
                            slot.push(t as u32);
                        }
                    }
                }
                for (pair, faces) in pairs.iter().zip(faces) {
                    let ps = pair.map(at);
                    points.extend(ps);
                    samples.push(json!({
                        "edge": pair,
                        "points": ps.map(point),
                        "faces": faces,
                        "origins": pair.map(|v| vertex_origin(view.vertex_origin(mesh_id, v))),
                    }));
                    keys.push((u64::from(pair[0]) << 32) | u64::from(pair[1]));
                }
                address.insert("edges".into(), json!(pairs));
                "edge"
            }
            Samples::Components(components) => {
                for &ComponentSample {
                    representative_vertex: r,
                    vertices,
                    triangles,
                } in components
                {
                    points.push(at(r));
                    samples.push(json!({
                        "representative_vertex": r,
                        "vertices": vertices,
                        "triangles": triangles,
                        "point": point(at(r)),
                        "origin": vertex_origin(view.vertex_origin(mesh_id, r)),
                    }));
                    keys.push(u64::from(r));
                }
                address.insert("connectivity".into(), json!("shared_vertex_index"));
                address.insert(
                    "representatives".into(),
                    json!(
                        components
                            .iter()
                            .map(|c| c.representative_vertex)
                            .collect::<Vec<_>>()
                    ),
                );
                "component"
            }
            Samples::MissingUv { set } => {
                address.insert("uv_set".into(), json!(set));
                "primitive"
            }
        };
        Ok((domain, address, samples, points, keys))
    }
}

/// ADR-0078 §4: what an action on the address means; v1 repairs only the
/// whole resource.
fn action(code: Code) -> Value {
    let kind = match code {
        Code::ZeroArea => "remove_triangles",
        Code::DuplicateTriangle => "remove_reported_keep_earlier",
        Code::UnusedVertex => "remove_vertices",
        Code::MissingNormals => "create_normals",
        Code::ZeroNormal => "fix_normals",
        Code::DuplicateVertex => "merge_into_representative",
        _ => "report_only",
    };
    json!({ "kind": kind, "scope": "resource" })
}

/// A readable Russian title of a rule.
pub fn title(rule: &str) -> &'static str {
    match rule {
        "G001" => "Нулевая площадь треугольника",
        "G002" => "Повторные треугольники",
        "G003" => "Неиспользуемые вершины",
        "G004" => "Нормали отсутствуют",
        "G005" => "Нулевые нормали",
        "G006" => "Граничные рёбра",
        "G007" => "Рёбра с более чем двумя гранями",
        "G008" => "Группы связности по индексам",
        "G009" => "Исходный UV0 отсутствует",
        "G010" => "Нулевая UV-площадь",
        "G011" => "UV вне 0…1",
        "G012" => "Точные дубли вершин",
        _ => "Неизвестное правило",
    }
}

fn action_text(kind: &str) -> &'static str {
    match kind {
        "remove_triangles" => "удалить треугольники",
        "remove_reported_keep_earlier" => {
            "удалить указанные повторы, оставить более ранние (keeps)"
        }
        "remove_vertices" => "удалить вершины (индексы сдвигаются)",
        "create_normals" => "рассчитать нормали",
        "fix_normals" => "исправить нормали",
        "merge_into_representative" => "слить с представителем (representative)",
        _ => "только сведения, без правки",
    }
}

/// Owner 14.12: a card's text, made from the card alone. The face first —
/// the rule, how many elements in which part, what can be done — then,
/// indented under «Подробно», everything technical: the file and snapshot,
/// the glTF address, the elements, the fingerprint.
pub fn text(card: &Value) -> String {
    let s = |v: &Value| v.as_str().unwrap_or("?").to_owned();
    let n = |v: &Value| v.as_u64().map_or("?".into(), |n| n.to_string());
    let f = &card["finding"];
    let a = &card["address"];
    let rule = s(&f["rule"]);
    let mut lines = vec![format!(
        "{rule} · {} · {}",
        title(&rule),
        if f["severity"] == "warning" {
            "замечание"
        } else {
            "сведения"
        }
    )];
    let count = f["count"].as_u64().unwrap_or(0);
    let amount = match a["domain"].as_str() {
        Some("triangle") => plural(count, ["треугольник", "треугольника", "треугольников"]),
        Some("vertex") => plural(count, ["вершина", "вершины", "вершин"]),
        Some("edge") => plural(count, ["ребро", "ребра", "рёбер"]),
        Some("component") => plural(count, ["группа", "группы", "групп"]),
        _ => "примитив целиком".into(),
    };
    let instances = card["primitive"]["instances"]
        .as_array()
        .map_or(0, Vec::len);
    let path = card["hints"]["node_path"]
        .as_array()
        .map(|p| {
            p.iter()
                .map(|x| x.as_str().unwrap_or("?"))
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();
    lines.push(if instances == 0 {
        format!("  {amount} · детали нет в сцене")
    } else {
        format!("  {amount} · деталь: {path} · экземпляров {instances}")
    });
    let kind = card["action"]["kind"].as_str().unwrap_or("");
    lines.push(if kind == "report_only" {
        format!("  Действие: {}", action_text(kind))
    } else {
        format!(
            "  Действие: {} (для всех экземпляров: правится сам примитив)",
            action_text(kind)
        )
    });
    if card["analysis"]["complete"] != true {
        lines.push(format!(
            "  Анализ правила неполный ({}): карточка для чтения, не для правки",
            card["analysis"]["limit"]
                .as_str()
                .unwrap_or("причина не указана")
        ));
    }
    lines.push("  Подробно:".into());
    let sha = s(&card["source"]["sha256"]);
    lines.push(format!(
        "    Файл: {} · {} байт · sha256 {sha}",
        s(&card["source"]["name"]),
        n(&card["source"]["bytes"]),
    ));
    lines.push(format!(
        "    Снимок AD: сессия {} · документ {} · правка {}",
        n(&card["snapshot"]["session"]),
        n(&card["snapshot"]["document"]),
        n(&card["snapshot"]["revision"])
    ));
    let place = match (a["mesh"].as_u64(), a["primitive"].as_u64()) {
        (Some(m), Some(p)) => format!("glTF meshes[{m}].primitives[{p}]"),
        _ => "адрес в файле неизвестен".into(),
    };
    let listed = f["samples"].as_array().map_or(0, Vec::len);
    let list = if f["list"] == "complete" {
        format!("элементов {count}, все в карточке")
    } else {
        format!("элементов {count}, в карточке {listed} (выборка)")
    };
    lines.push(format!(
        "    Где: {place} (AD #{}) · {} · {list}",
        n(&card["hints"]["ad_mesh_id"]),
        match a["domain"].as_str() {
            Some("triangle") => "треугольники",
            Some("vertex") => "вершины",
            Some("edge") => "рёбра",
            Some("component") => "группы связности",
            _ => "примитив целиком",
        }
    ));
    let join = |v: &Value| -> Option<String> {
        let items = v.as_array()?;
        Some(
            items
                .iter()
                .map(|i| match i.as_array() {
                    Some(pair) => pair
                        .iter()
                        .map(|x| x.to_string())
                        .collect::<Vec<_>>()
                        .join("–"),
                    None => i.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", "),
        )
    };
    if let Some(items) = join(&a["ordinals"])
        .or_else(|| join(&a["edges"]))
        .or_else(|| join(&a["representatives"]))
        .filter(|t| !t.is_empty())
    {
        lines.push(format!("    Элементы: {items}"));
    }
    if let Some(set) = a["uv_set"].as_u64() {
        lines.push(format!("    UV-набор: {set}"));
    }
    if instances > 1 {
        lines.push(format!("    Первый экземпляр: {path}"));
    }
    lines.push(format!(
        "    Отпечаток: {} · множество {}",
        s(&f["fingerprint"]),
        s(&f["set_hash"])
    ));
    lines.join("\n")
}

/// `n` with the Russian noun form for it: `[one, few, many]`.
fn plural(n: u64, forms: [&str; 3]) -> String {
    let (ones, tens) = (n % 10, n % 100);
    let form = if ones == 1 && tens != 11 {
        forms[0]
    } else if (2..=4).contains(&ones) && !(12..=14).contains(&tens) {
        forms[1]
    } else {
        forms[2]
    };
    format!("{n} {form}")
}

/// All cards as JSON Lines (one card per line) and as text (cards apart by
/// an empty line), with a header line of the export.
pub fn export(cards: &Cards, list: &[Value]) -> (String, String) {
    let mut jsonl = String::new();
    for card in list {
        jsonl.push_str(&card.to_string());
        jsonl.push('\n');
    }
    let source = cards.source();
    let mut text = format!(
        "Asset Doctor {} · карточки {SCHEMA} · {} · карточек {}\n",
        env!("CARGO_PKG_VERSION"),
        source.name,
        list.len()
    );
    for card in list {
        text.push('\n');
        text.push_str(&self::text(card));
        text.push('\n');
    }
    (jsonl, text)
}

#[cfg(test)]
mod tests;
