//! ADR-0087 M007 (step 7.3): part inside part for mechanisms. A part is a
//! scene node with meshes that are not skinned; it moves rigidly with its
//! node. Some of one part's vertices are taken into the other's frame and
//! tested inside its mesh (a ray along +X crossing its triangles an odd
//! number of times). Only more than at rest counts, and allowed pairs
//! (piston and cylinder…) are skipped.
use ad_document::{AssetDocument, NodeId};
use glam::{Mat4, Vec3};
use serde_json::Value;
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub allowed: Vec<(String, String)>,
    /// A part named with one of these may go into anything.
    pub allowed_words: Vec<String>,
    /// M007 findings shown per clip (the worst); the rest are counted.
    pub shown_per_clip: usize,
    pub points: usize,
    /// The share of a part's points that may newly go inside another.
    pub part_inside: f32,
    pub max_triangles: usize,
}
impl Settings {
    pub fn parse(text: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if v["schema"] != "ad.mechanism/1" {
            return Err("not an ad.mechanism/1 file".into());
        }
        Ok(Self {
            allowed: v["allowed"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|p| {
                            Some((
                                p.get(0)?.as_str()?.to_lowercase(),
                                p.get(1)?.as_str()?.to_lowercase(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            allowed_words: v["allowed_words"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_lowercase)
                        .collect()
                })
                .unwrap_or_default(),
            shown_per_clip: v["shown_per_clip"].as_u64().unwrap_or(8).clamp(1, 1000) as usize,
            points: v["points"].as_u64().unwrap_or(96).clamp(8, 1024) as usize,
            part_inside: v["part_inside"].as_f64().unwrap_or(0.1).clamp(0.01, 1.) as f32,
            max_triangles: v["max_triangles"].as_u64().unwrap_or(40_000) as usize,
        })
    }
    pub fn bundled() -> Result<&'static Settings, String> {
        static SETTINGS: OnceLock<Result<Settings, String>> = OnceLock::new();
        SETTINGS
            .get_or_init(|| {
                Settings::parse(include_str!("../../../assets/skeletons/mechanism.json"))
            })
            .as_ref()
            .map_err(Clone::clone)
    }
    pub fn allows(&self, a: &str, b: &str) -> bool {
        let (a, b) = (a.to_lowercase(), b.to_lowercase());
        if self
            .allowed_words
            .iter()
            .any(|w| a.contains(w.as_str()) || b.contains(w.as_str()))
        {
            return true;
        }
        self.allowed.iter().any(|(x, y)| {
            (a.contains(x.as_str()) && b.contains(y.as_str()))
                || (a.contains(y.as_str()) && b.contains(x.as_str()))
        })
    }
}

const GRID: usize = 16;

/// One rigid part in its node's frame.
#[derive(Clone, Debug)]
pub struct Part {
    pub node: NodeId,
    pub name: String,
    points: Vec<Vec3>,
    tris: Vec<[Vec3; 3]>,
    lo: Vec3,
    hi: Vec3,
    /// Triangles per (y, z) cell, for rays along +X.
    cells: Vec<Vec<u32>>,
}

impl Part {
    fn cell(&self, y: f32, z: f32) -> Option<usize> {
        let size = self.hi - self.lo;
        if size.y <= 0. || size.z <= 0. {
            return None;
        }
        let cy = ((y - self.lo.y) / size.y * GRID as f32).floor();
        let cz = ((z - self.lo.z) / size.z * GRID as f32).floor();
        (0. ..GRID as f32).contains(&cy).then_some(())?;
        (0. ..GRID as f32).contains(&cz).then_some(())?;
        Some(cy as usize * GRID + cz as usize)
    }
    /// Whether a point (this part's frame) is inside its mesh.
    pub fn contains(&self, p: Vec3) -> bool {
        if p.cmplt(self.lo).any() || p.cmpgt(self.hi).any() {
            return false;
        }
        let Some(cell) = self.cell(p.y, p.z) else {
            return false;
        };
        let mut crossings = 0;
        for &t in &self.cells[cell] {
            let [a, b, c] = self.tris[t as usize];
            let d = |u: Vec3, w: Vec3| (u.y - p.y) * (w.z - p.z) - (u.z - p.z) * (w.y - p.y);
            let (s1, s2, s3) = (d(a, b), d(b, c), d(c, a));
            if !((s1 > 0. && s2 > 0. && s3 > 0.) || (s1 < 0. && s2 < 0. && s3 < 0.)) {
                continue;
            }
            let n = (b - a).cross(c - a);
            if n.x.abs() < 1e-12 {
                continue;
            }
            let x = a.x + (n.y * (a.y - p.y) + n.z * (a.z - p.z)) / n.x;
            if x > p.x {
                crossings += 1;
            }
        }
        crossings % 2 == 1
    }
}

/// The rigid parts of a document (nodes with unskinned meshes); parts over
/// the triangle budget are left out and named.
pub fn parts(document: &AssetDocument, settings: &Settings) -> (Vec<Part>, Vec<String>) {
    let rig = document.rig();
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for (i, node) in document.nodes().iter().enumerate() {
        if node.meshes.is_empty() {
            continue;
        }
        let mut tris = Vec::new();
        let mut verts = Vec::new();
        let mut skinned = false;
        for mesh in node.meshes.iter() {
            if rig.and_then(|r| r.influences(*mesh)).is_some() {
                skinned = true;
                break;
            }
            let Some(p) = document.primitives().get(mesh.0) else {
                continue;
            };
            let pos = |k: u32| Vec3::from(p.positions[k as usize]);
            for t in p.indices.as_chunks::<3>().0 {
                tris.push([pos(t[0]), pos(t[1]), pos(t[2])]);
            }
            verts.extend(p.positions.iter().map(|&q| Vec3::from(q)));
        }
        if skinned || tris.is_empty() {
            continue;
        }
        if tris.len() > settings.max_triangles {
            skipped.push(node.name.clone());
            continue;
        }
        let (lo, hi) = verts.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), v| (lo.min(*v), hi.max(*v)),
        );
        let stride = verts.len().div_ceil(settings.points).max(1);
        let points = verts.into_iter().step_by(stride).collect();
        let mut part = Part {
            node: NodeId(i),
            name: if node.name.is_empty() {
                format!("узел {i}")
            } else {
                node.name.clone()
            },
            points,
            tris,
            lo,
            hi,
            cells: vec![Vec::new(); GRID * GRID],
        };
        let size = hi - lo;
        for (t, tri) in part.tris.iter().enumerate() {
            let (ylo, yhi) = (
                tri.iter().map(|v| v.y).fold(f32::INFINITY, f32::min),
                tri.iter().map(|v| v.y).fold(f32::NEG_INFINITY, f32::max),
            );
            let (zlo, zhi) = (
                tri.iter().map(|v| v.z).fold(f32::INFINITY, f32::min),
                tri.iter().map(|v| v.z).fold(f32::NEG_INFINITY, f32::max),
            );
            let span = |l: f32, h: f32, o: f32, s: f32| {
                if s <= 0. {
                    return (0, 0);
                }
                let a = (((l - o) / s * GRID as f32).floor() as isize).clamp(0, GRID as isize - 1)
                    as usize;
                let b = (((h - o) / s * GRID as f32).floor() as isize).clamp(0, GRID as isize - 1)
                    as usize;
                (a, b)
            };
            let (ya, yb) = span(ylo, yhi, lo.y, size.y);
            let (za, zb) = span(zlo, zhi, lo.z, size.z);
            for y in ya..=yb {
                for z in za..=zb {
                    part.cells[y * GRID + z].push(t as u32);
                }
            }
        }
        out.push(part);
    }
    (out, skipped)
}

/// Two parts named alike but for a Blender copy suffix (`.001`): a twin.
pub fn twin(a: &str, b: &str) -> bool {
    let base = |n: &str| {
        let n = n.trim();
        match n.rsplit_once('.') {
            Some((head, tail)) if tail.len() == 3 && tail.bytes().all(|c| c.is_ascii_digit()) => {
                head.to_owned()
            }
            _ => n.to_owned(),
        }
    };
    a != b && base(a) == base(b)
}

/// How many of `a`'s points are inside `b` with both parts at their worlds.
pub fn inside(a: &Part, wa: &Mat4, b: &Part, wb_inverse: &Mat4) -> usize {
    let to_b = *wb_inverse * *wa;
    a.points
        .iter()
        .filter(|p| b.contains(to_b.transform_point3(**p)))
        .count()
}
/// World bounds of a part.
pub fn world_bounds(part: &Part, w: &Mat4) -> (Vec3, Vec3) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for i in 0..8 {
        let c = Vec3::new(
            if i & 1 == 0 { part.lo.x } else { part.hi.x },
            if i & 2 == 0 { part.lo.y } else { part.hi.y },
            if i & 4 == 0 { part.lo.z } else { part.hi.z },
        );
        let p = w.transform_point3(c);
        lo = lo.min(p);
        hi = hi.max(p);
    }
    (lo, hi)
}
pub fn points(part: &Part) -> usize {
    part.points.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A closed unit cube [0,1]³ as a part.
    fn cube(name: &str) -> Part {
        let v = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
        let corners = [
            v(0., 0., 0.),
            v(1., 0., 0.),
            v(1., 1., 0.),
            v(0., 1., 0.),
            v(0., 0., 1.),
            v(1., 0., 1.),
            v(1., 1., 1.),
            v(0., 1., 1.),
        ];
        let faces = [
            [0, 1, 2, 3],
            [4, 7, 6, 5],
            [0, 4, 5, 1],
            [3, 2, 6, 7],
            [0, 3, 7, 4],
            [1, 5, 6, 2],
        ];
        let mut tris = Vec::new();
        for f in faces {
            tris.push([corners[f[0]], corners[f[1]], corners[f[2]]]);
            tris.push([corners[f[0]], corners[f[2]], corners[f[3]]]);
        }
        let mut part = Part {
            node: NodeId(0),
            name: name.into(),
            points: (0..27)
                .map(|i| {
                    v(
                        (i % 3) as f32 * 0.5,
                        ((i / 3) % 3) as f32 * 0.5,
                        (i / 9) as f32 * 0.5,
                    )
                })
                .collect(),
            tris,
            lo: Vec3::ZERO,
            hi: Vec3::ONE,
            cells: vec![Vec::new(); GRID * GRID],
        };
        for t in 0..part.tris.len() {
            for cell in part.cells.iter_mut() {
                cell.push(t as u32);
            }
        }
        part
    }

    #[test]
    fn points_inside_a_closed_part_are_found() {
        let c = cube("block");
        assert!(c.contains(Vec3::new(0.3, 0.4, 0.6)));
        assert!(!c.contains(Vec3::new(1.3, 0.4, 0.6)));
        assert!(!c.contains(Vec3::new(0.3, -0.1, 0.6)));
        // A second cube moved half into the first: its inner points count.
        let other = cube("arm");
        let wa = Mat4::from_translation(Vec3::new(0.25, 0.25, 0.25));
        let count = inside(&other, &wa, &c, &Mat4::IDENTITY);
        assert!(count > 0 && count < 27, "{count}");
        assert_eq!(
            inside(
                &other,
                &Mat4::from_translation(Vec3::splat(5.)),
                &c,
                &Mat4::IDENTITY
            ),
            0
        );
    }

    #[test]
    fn allowed_pairs_match_either_way() {
        let s = Settings::bundled().unwrap();
        assert!(s.allows("Boom_Cylinder_L", "Hydraulic_Piston_L"));
        assert!(s.allows("Piston", "cylinder"));
        assert!(!s.allows("Turret", "Hull"));
        assert!(s.allows("H01_Boom_BarrelPivot_Geometry", "J02_Boom_Geometry"));
        assert!(s.allows("Left tread 00", "Left wheel 0"));
        assert!(twin("Bolt_Main", "Bolt_Main.001"));
        assert!(!twin("Bolt_Main", "Bolt_Side"));
    }
}
