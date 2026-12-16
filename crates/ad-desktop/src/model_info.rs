//! Plan step 4 (owner 2026-11-30): what «Параметры» tells about the open
//! model — its PBR materials in detail, its short history (who changed
//! what) and a conclusion with recommendations from the analysis.
use ad_analysis::{Code, Report, Severity};
use ad_document::AssetDocument;
use std::collections::BTreeMap;

/// One glTF material and the primitives that use it.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    /// glTF `materials[i]`; None for primitives without a material.
    pub index: Option<usize>,
    pub name: String,
    /// AD primitives (`MeshId`) using it.
    pub primitives: Vec<usize>,
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    pub normal_scale: f32,
    pub occlusion: f32,
    /// «OPAQUE», «MASK 0.50», «BLEND».
    pub alpha: String,
    pub double_sided: bool,
    /// Texture slot and its size: («базовый цвет», 2048, 2048).
    pub textures: Vec<(&'static str, u32, u32)>,
    /// `KHR_materials_*` and other extensions of the material.
    pub extensions: Vec<String>,
}
impl Material {
    /// A material with textures or non-default factors is PBR; one with
    /// only a base colour is not.
    pub fn is_pbr(&self) -> bool {
        !self.textures.is_empty()
            || self.metallic != 1.
            || self.roughness != 1.
            || self.emissive != [0.; 3]
    }
}

/// The JSON chunk of a GLB, when the source is one.
fn gltf_json(source: &[u8]) -> Option<serde_json::Value> {
    if source.len() < 20 || &source[..4] != b"glTF" {
        return None;
    }
    let length = u32::from_le_bytes(source[12..16].try_into().ok()?) as usize;
    if &source[16..20] != b"JSON" || source.len() < 20 + length {
        return None;
    }
    serde_json::from_slice(&source[20..20 + length]).ok()
}

/// Every material of the model, in glTF order (primitives without one last).
pub fn materials(document: &AssetDocument) -> Vec<Material> {
    let json = gltf_json(document.source());
    let entry =
        |index: Option<usize>| index.and_then(|i| json.as_ref()?.get("materials")?.get(i).cloned());
    let mut groups: BTreeMap<(bool, usize), Material> = BTreeMap::new();
    for (id, primitive) in document.primitives().iter().enumerate() {
        let index = document
            .file_primitive(ad_document::MeshId(id))
            .and_then(|a| {
                json.as_ref()?
                    .get("meshes")?
                    .get(a.mesh as usize)?
                    .get("primitives")?
                    .get(a.primitive as usize)?
                    .get("material")?
                    .as_u64()
                    .map(|m| m as usize)
            });
        let key = (index.is_none(), index.unwrap_or(0));
        let group = groups.entry(key).or_insert_with(|| {
            let gltf = entry(index);
            let name = gltf
                .as_ref()
                .and_then(|m| m.get("name")?.as_str().map(str::to_owned))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| match index {
                    Some(i) => format!("материал #{i}"),
                    None => "без материала".into(),
                });
            let mut textures = Vec::new();
            for (label, texture) in [
                ("базовый цвет", &primitive.color_texture),
                (
                    "металл/шероховатость",
                    &primitive.metallic_roughness_texture,
                ),
                ("нормали", &primitive.normal_texture),
                ("затенение (AO)", &primitive.occlusion_texture),
                ("излучение", &primitive.emissive_texture),
            ] {
                if let Some(t) = texture {
                    textures.push((label, t.image.width, t.image.height));
                }
            }
            Material {
                index,
                name: name.chars().filter(|c| !c.is_control()).take(60).collect(),
                primitives: Vec::new(),
                base_color: primitive.base_color,
                metallic: primitive.metallic_roughness[0],
                roughness: primitive.metallic_roughness[1],
                emissive: primitive.emissive_factor,
                normal_scale: primitive.normal_scale,
                occlusion: primitive.occlusion_strength,
                alpha: match (primitive.blend, primitive.alpha_cutoff) {
                    (true, _) => "BLEND".into(),
                    (false, Some(cutoff)) => format!("MASK {cutoff:.2}"),
                    (false, None) => "OPAQUE".into(),
                },
                double_sided: gltf
                    .as_ref()
                    .and_then(|m| m.get("doubleSided")?.as_bool())
                    .unwrap_or(false),
                textures,
                extensions: gltf
                    .as_ref()
                    .and_then(|m| m.get("extensions")?.as_object().cloned())
                    .map(|e| e.keys().cloned().collect())
                    .unwrap_or_default(),
            }
        });
        group.primitives.push(id);
    }
    groups.into_values().collect()
}

/// One line of the model's history: when, what, where, who.
pub fn history_line(r: &crate::history::Record) -> String {
    let what = match r.action.as_str() {
        "save" => "сохранено".to_owned(),
        "save-copy" => "сохранена копия".to_owned(),
        "undo" => "правка отменена".to_owned(),
        "redo" => "правка возвращена".to_owned(),
        "queue" => format!("очередь · {}", r.rule),
        _ => format!("ремонт {}", r.rule),
    };
    let mut line = format!("{} · {what}", crate::history::format_utc(r.time));
    if let Some(mesh) = r.mesh {
        line.push_str(&format!(" · примитив #{mesh}"));
        if r.triangles.0 != r.triangles.1 {
            line.push_str(&format!(
                " · треугольников {} -> {}",
                r.triangles.0, r.triangles.1
            ));
        }
        if r.vertices.0 != r.vertices.1 {
            line.push_str(&format!(" · вершин {} -> {}", r.vertices.0, r.vertices.1));
        }
        if r.normals > 0 {
            line.push_str(&format!(" · нормалей {}", r.normals));
        }
    }
    line.push_str(
        match &r.actor {
            crate::history::Actor::Owner => " · владелец".to_owned(),
            crate::history::Actor::Agent(name) => format!(" · агент {name}"),
        }
        .as_str(),
    );
    line
}

/// The conclusion: one verdict and what to do, rule by rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conclusion {
    pub verdict: String,
    /// Whether the verdict is a warning (orange) or plain.
    pub warning: bool,
    pub recommendations: Vec<String>,
}

/// Owner 2026-11-30: the conclusion and recommendations from the analysis
/// (and, when one ran, the deepest scan's level).
pub fn conclusion(
    document: &AssetDocument,
    report: &Report,
    scan: Option<crate::scan::Level>,
) -> Conclusion {
    let mut parts: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for f in &report.findings {
        parts.entry(f.code as usize).or_default().push(f.mesh.0);
    }
    let warnings: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .collect();
    let mut damaged: Vec<usize> = warnings.iter().map(|f| f.mesh.0).collect();
    damaged.sort_unstable();
    damaged.dedup();
    let complete = report.is_complete();
    let verdict = match (warnings.len(), complete) {
        (0, true) => format!(
            "Замечаний нет. Сведений: {} — это особенности модели, не ошибки.",
            report.findings.len()
        ),
        (0, false) => {
            "Сохранённых замечаний нет, но анализ неполный: о непроверенном ничего не утверждается."
                .into()
        }
        (n, _) => format!(
            "Замечаний {n} в {} из {} деталей{}.",
            damaged.len(),
            report.primitives,
            if complete {
                ""
            } else {
                " (анализ неполный)"
            }
        ),
    };
    let count = |code: Code| parts.get(&(code as usize)).map_or(0, Vec::len);
    let mut recommendations = Vec::new();
    let repairable: Vec<&str> = [
        (Code::ZeroArea, "G001"),
        (Code::DuplicateTriangle, "G002"),
        (Code::UnusedVertex, "G003"),
        (Code::DuplicateVertex, "G012"),
    ]
    .into_iter()
    .filter(|(code, _)| count(*code) > 0)
    .map(|(_, label)| label)
    .collect();
    if !repairable.is_empty() {
        recommendations.push(format!(
            "Исправимо в AD: {} — «Ремонт» → «Очередь ремонтов» (каждый шаг с проверкой; модель меняется только после «Применить» или запуска очереди).",
            repairable.join(", ")
        ));
    }
    if count(Code::MissingNormals) > 0 {
        recommendations.push(format!(
            "Нет нормалей в деталях: {}. Ремонт G004 рассчитает их по граням; или экспортируйте из Blender с нормалями.",
            count(Code::MissingNormals)
        ));
    }
    if count(Code::ZeroNormal) > 0 {
        recommendations
            .push("Нулевые нормали (G005): ремонт заменит только их, авторские останутся.".into());
    }
    if count(Code::BoundaryEdge) > 0 {
        recommendations.push(if scan.is_some_and(|l| l >= crate::scan::Level::Deep) {
            "Граничные рёбра (G006): «Глубокий» уже отделил швы UV/нормалей от настоящих краёв — см. строку «Швов · настоящих краёв» на карточках; дыры закрывайте в Blender.".into()
        } else {
            "Граничные рёбра (G006): запустите «Глубокий» — он отделит швы UV/нормалей (не ошибка) от настоящих краёв и дыр.".into()
        });
    }
    if count(Code::HighIncidenceEdge) > 0 {
        recommendations.push(
            "Рёбра с тремя и более гранями (G007): неманифолд; для печати, симуляции и запекания исправьте в Blender.".into(),
        );
    }
    if count(Code::MissingUv0) > 0 {
        // Only a textured part needs UV0 now.
        let textured = parts[&(Code::MissingUv0 as usize)]
            .iter()
            .filter(|&&m| {
                document.primitives().get(m).is_some_and(|p| {
                    p.color_texture.is_some()
                        || p.metallic_roughness_texture.is_some()
                        || p.normal_texture.is_some()
                        || p.occlusion_texture.is_some()
                        || p.emissive_texture.is_some()
                })
            })
            .count();
        recommendations.push(if textured > 0 {
            format!(
                "Нет UV0 в деталях: {} (с текстурами — {textured}): текстуры на них не лягут — разверните UV в Blender.",
                count(Code::MissingUv0)
            )
        } else {
            format!(
                "Нет UV0 в деталях: {}; их материалы без текстур, сейчас это не мешает. UV понадобятся, если детали будут текстурироваться или запекаться.",
                count(Code::MissingUv0)
            )
        });
    }
    if count(Code::ZeroUvArea) > 0 {
        recommendations.push(
            "Нулевая UV-площадь (G010): текстура на этих треугольниках растянется — поправьте развёртку.".into(),
        );
    }
    if count(Code::OutsideUnitUv) > 0 {
        recommendations.push(
            "UV вне 0…1 (G011): нормально для повторяющейся текстуры; проверьте, если ожидалась одна плитка.".into(),
        );
    }
    if count(Code::DisconnectedComponents) > 0 {
        recommendations.push(
            "Детали из нескольких групп (G008): обычно намеренно (пуговицы, слои одежды); отделите в Blender, если нужны отдельные объекты.".into(),
        );
    }
    if !complete {
        recommendations.push(
            "Анализ неполный: см. «Объём проверок» во вкладке «Здоровье» — какие правила и детали пропущены.".into(),
        );
    }
    recommendations.push(
        "AD пока не проверяет: самопересечения, перекрытия UV, вид с нескольких ракурсов.".into(),
    );
    Conclusion {
        verdict,
        warning: !warnings.is_empty() || !complete,
        recommendations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> crate::imports::PreparedAsset {
        crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures")
                .join(name),
            cancel: Default::default(),
        })
        .unwrap()
    }

    /// Every primitive is under exactly one material; names come from the
    /// file.
    #[test]
    fn materials_cover_every_primitive_once() {
        for name in ["Geometry_Findings.glb", "UV_Checker.glb", "Twin_Cubes.glb"] {
            let asset = asset(name);
            let document = asset.document();
            let all = materials(document);
            assert!(!all.is_empty(), "{name}");
            let mut seen: Vec<usize> = all.iter().flat_map(|m| m.primitives.clone()).collect();
            seen.sort_unstable();
            assert_eq!(
                seen,
                (0..document.primitives().len()).collect::<Vec<_>>(),
                "{name}"
            );
            for m in &all {
                assert!(!m.name.is_empty());
                assert!(
                    ["OPAQUE", "BLEND"].contains(&m.alpha.as_str()) || m.alpha.starts_with("MASK")
                );
            }
        }
    }

    /// The conclusion names repairable rules and what AD does not check;
    /// a model without warnings says so.
    #[test]
    fn the_conclusion_follows_the_findings() {
        let asset = asset("Geometry_Findings.glb");
        let report = asset.diagnostics().as_ref().unwrap();
        let c = conclusion(asset.document(), report, None);
        assert!(c.warning);
        assert!(c.verdict.starts_with("Замечаний "), "{}", c.verdict);
        assert!(
            c.recommendations
                .iter()
                .any(|r| r.contains("G001") && r.contains("G002"))
        );
        assert!(c.recommendations.last().unwrap().contains("не проверяет"));
        let boundary = c
            .recommendations
            .iter()
            .find(|r| r.contains("G006"))
            .unwrap();
        assert!(boundary.contains("запустите «Глубокий»"));
        let deep = conclusion(asset.document(), report, Some(crate::scan::Level::Deep));
        assert!(
            deep.recommendations
                .iter()
                .any(|r| r.contains("уже отделил"))
        );
    }

    /// Prints the materials and the conclusion of the file in
    /// `AD_INFO_GLB` (to look at them).
    #[test]
    fn about_a_given_file() {
        let Ok(path) = std::env::var("AD_INFO_GLB") else {
            return;
        };
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: path.into(),
            cancel: Default::default(),
        })
        .unwrap();
        for m in materials(asset.document()) {
            eprintln!(
                "material {:?} {:?} parts={} base={:?} mr=({}, {}) textures={:?} alpha={} double={} ext={:?}",
                m.index,
                m.name,
                m.primitives.len(),
                m.base_color,
                m.metallic,
                m.roughness,
                m.textures,
                m.alpha,
                m.double_sided,
                m.extensions
            );
        }
        let c = conclusion(
            asset.document(),
            asset.diagnostics().as_ref().unwrap(),
            None,
        );
        eprintln!("verdict {}", c.verdict);
        for r in c.recommendations {
            eprintln!("  - {r}");
        }
    }

    #[test]
    fn a_history_line_names_who_made_the_step() {
        let mut record = crate::history::Record {
            time: 0,
            session: 1,
            model: "m.glb".into(),
            source_bytes: 1,
            action: "apply".into(),
            rule: "G002".into(),
            mesh: Some(8),
            triangles: (718, 717),
            vertices: (5, 5),
            normals: 0,
            left: Some(0),
            complete: true,
            revision: 1,
            actor: crate::history::Actor::Owner,
        };
        let line = history_line(&record);
        assert!(
            line.contains("ремонт G002 · примитив #8 · треугольников 718 -> 717"),
            "{line}"
        );
        assert!(line.ends_with("владелец"));
        assert!(!line.contains("вершин"));
        record.actor = crate::history::Actor::agent("surgeon").unwrap();
        assert!(history_line(&record).ends_with("агент surgeon"));
    }
}
