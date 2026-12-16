//! ADR-0087 §4 (step 7.3): a simple body for the motion check — one capsule
//! per torso bone (hips … head) fitted to the vertices that follow it, the
//! hands as their vertices, the shins as capsules. A capsule never needs a
//! closed mesh: depth = radius − distance to its axis. A body is wider than
//! it is deep, so a capsule keeps a radius per direction (26, in its bone's
//! frame): the median distance of its vertices that way.
use crate::bones::{BoneMap, Side, Skeleton};
use ad_document::{NodeId, SkinLayout};
use glam::{Mat4, Vec3};

/// A capsule in its bone's local frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Capsule {
    /// The bone's joint name (shown in findings).
    pub name: String,
    node: NodeId,
    a: Vec3,
    b: Vec3,
    pub radius: f32,
    /// The radius toward each of `directions()` in each of `BANDS` along
    /// the axis (a body tapers: the belly is wider than the upper chest).
    radii: [[f32; 26]; BANDS],
}

/// Bands along a capsule's axis.
const BANDS: usize = 3;
/// The share of a bin's vertices that lie outside its radius: a little
/// under the median keeps the radius inside the surface.
const PERCENTILE: f32 = 0.4;

/// The 26 directions of a cube's faces, edges and corners.
fn directions() -> [Vec3; 26] {
    let mut out = [Vec3::ZERO; 26];
    let mut k = 0;
    for x in -1..=1 {
        for y in -1..=1 {
            for z in -1..=1 {
                if (x, y, z) != (0, 0, 0) {
                    out[k] = Vec3::new(x as f32, y as f32, z as f32).normalize();
                    k += 1;
                }
            }
        }
    }
    out
}
fn bin(offset: Vec3, dirs: &[Vec3; 26]) -> usize {
    let mut best = (f32::NEG_INFINITY, 0);
    for (k, d) in dirs.iter().enumerate() {
        let dot = offset.dot(*d);
        if dot > best.0 {
            best = (dot, k);
        }
    }
    best.1
}
/// The closest point of a segment and its parameter along it.
fn closest(q: Vec3, a: Vec3, b: Vec3) -> (Vec3, f32) {
    let ab = b - a;
    let t = if ab.length_squared() > 0. {
        ((q - a).dot(ab) / ab.length_squared()).clamp(0., 1.)
    } else {
        0.5
    };
    (a + ab * t, t)
}
fn band(t: f32) -> usize {
    ((t * BANDS as f32) as usize).min(BANDS - 1)
}
fn percentile(mut v: Vec<f32>, p: f32) -> f32 {
    if v.is_empty() {
        return 0.;
    }
    v.sort_by(f32::total_cmp);
    v[((v.len() - 1) as f32 * p).round() as usize]
}
impl Capsule {
    /// How deep a world point is inside, given the bone's world matrix now.
    fn depth(&self, inverse: &Mat4, p: Vec3, dirs: &[Vec3; 26]) -> f32 {
        let q = inverse.transform_point3(p);
        let (c, t) = closest(q, self.a, self.b);
        let offset = q - c;
        let distance = offset.length();
        let r = if distance > 0. {
            self.radii[band(t)][bin(offset / distance, dirs)]
        } else {
            self.radius
        };
        r - distance
    }
    fn world(&self, m: &[[[f32; 4]; 4]]) -> Option<(Vec3, Vec3)> {
        let w = Mat4::from_cols_array_2d(m.get(self.node.0)?);
        Some((w.transform_point3(self.a), w.transform_point3(self.b)))
    }
}

/// The body built once per model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Body {
    pub capsules: Vec<Capsule>,
    /// Hand vertices (layout indices, at most 128 each): left, right.
    hands: [Vec<usize>; 2],
    shins: [Option<Capsule>; 2],
    /// Upper legs (left, right) and feet (left, right).
    legs: Option<([NodeId; 2], [NodeId; 2])>,
}

/// One pose of the body.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BodySample {
    /// Per hand: how deep its deepest vertex is inside a torso capsule, and
    /// which capsule (index in `Body::capsules`).
    pub hands: [Option<(f32, usize)>; 2],
    /// The legs: how far the feet swapped sides (positive = crossed) and
    /// the shins' distance against the sum of their radii.
    pub legs: Option<(f32, f32, f32)>,
}

fn segment_distance(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let t = if ab.length_squared() > 0. {
        ((p - a).dot(ab) / ab.length_squared()).clamp(0., 1.)
    } else {
        0.
    };
    p.distance(a + ab * t)
}
/// Closest distance between two segments.
fn segments_distance(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> f32 {
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.length_squared(), d2.length_squared(), d2.dot(r));
    let (s, t) = if a <= 1e-12 && e <= 1e-12 {
        (0., 0.)
    } else if a <= 1e-12 {
        (0., (f / e).clamp(0., 1.))
    } else {
        let c = d1.dot(r);
        if e <= 1e-12 {
            ((-c / a).clamp(0., 1.), 0.)
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s = if denom > 1e-12 {
                ((b * f - c * e) / denom).clamp(0., 1.)
            } else {
                0.
            };
            let mut t = (b * s + f) / e;
            if t < 0. {
                t = 0.;
                s = (-c / a).clamp(0., 1.);
            } else if t > 1. {
                t = 1.;
                s = ((b - c) / a).clamp(0., 1.);
            }
            (s, t)
        }
    };
    (p1 + d1 * s).distance(p2 + d2 * t)
}
fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 0.;
    }
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

impl Body {
    /// Fits the body in the rest pose (`rest`: matrices of the layout).
    pub fn build(
        skeleton: &Skeleton,
        map: &BoneMap,
        layout: &SkinLayout,
        owner: &[Option<NodeId>],
        rest: &[[[f32; 4]; 4]],
    ) -> Self {
        let world = |node: NodeId| rest.get(node.0).map(Mat4::from_cols_array_2d);
        let pos = |v: usize| Vec3::from(ad_document::skin_reference(&layout.vertices[v], rest).0);
        let owned = |nodes: &[NodeId]| -> Vec<usize> {
            owner
                .iter()
                .enumerate()
                .filter(|(_, o)| o.is_some_and(|n| nodes.contains(&n)))
                .map(|(v, _)| v)
                .collect()
        };
        let joint = |bone: &str, side: Side| map.get(bone, side).map(|m| m.joint);
        let fit = |j: usize, end: Option<usize>| -> Option<Capsule> {
            let node = skeleton.joints[j].node;
            let w = world(node)?;
            let verts = owned(&[node]);
            if verts.len() < 8 {
                return None;
            }
            let (a, b) = match end {
                Some(e) => (
                    w.transform_point3(Vec3::ZERO),
                    world(skeleton.joints[e].node)?.transform_point3(Vec3::ZERO),
                ),
                // The last one (the head): a sphere around the middle of its
                // vertices — a capsule from the neck joint would stick out
                // in front of the chin.
                None => {
                    let centre = verts.iter().map(|&v| pos(v)).sum::<Vec3>() / verts.len() as f32;
                    (centre, centre)
                }
            };
            let radius = median(
                verts
                    .iter()
                    .map(|&v| segment_distance(pos(v), a, b))
                    .collect(),
            );
            let inverse = w.inverse();
            if !(radius > 0. && inverse.is_finite()) {
                return None;
            }
            let (la, lb) = (inverse.transform_point3(a), inverse.transform_point3(b));
            let dirs = directions();
            let mut bins: Vec<Vec<Vec<f32>>> = vec![vec![Vec::new(); 26]; BANDS];
            let mut by_direction: Vec<Vec<f32>> = vec![Vec::new(); 26];
            for &v in &verts {
                let q = inverse.transform_point3(pos(v));
                let (c, t) = closest(q, la, lb);
                let offset = q - c;
                let d = offset.length();
                if d > 0. {
                    let k = bin(offset / d, &dirs);
                    bins[band(t)][k].push(d);
                    by_direction[k].push(d);
                }
            }
            // A thin bin borrows from its direction, then from the whole.
            let fallback: Vec<f32> = by_direction
                .into_iter()
                .map(|d| {
                    if d.len() >= 3 {
                        percentile(d, PERCENTILE)
                    } else {
                        radius
                    }
                })
                .collect();
            let radii = std::array::from_fn(|b| {
                std::array::from_fn(|k| {
                    if bins[b][k].len() >= 3 {
                        percentile(std::mem::take(&mut bins[b][k]), PERCENTILE)
                    } else {
                        fallback[k]
                    }
                })
            });
            Some(Capsule {
                name: skeleton.joints[j].name.clone(),
                node,
                a: la,
                b: lb,
                radius,
                radii,
            })
        };
        // The torso from the hips up: each bone to the next one.
        let mut torso: Vec<usize> = Vec::new();
        torso.extend(joint("hips", Side::Center));
        torso.extend(joint("spine", Side::Center));
        torso.extend(map.spine_extra.iter().copied());
        torso.extend(joint("chest", Side::Center));
        torso.extend(joint("upper_chest", Side::Center));
        torso.extend(joint("neck", Side::Center));
        torso.extend(joint("head", Side::Center));
        let capsules: Vec<Capsule> = torso
            .iter()
            .enumerate()
            .filter_map(|(i, &j)| fit(j, torso.get(i + 1).copied()))
            .collect();
        // The hands with every joint under them (the fingers).
        let under = |root: usize| -> Vec<NodeId> {
            (0..skeleton.joints.len())
                .filter(|&j| {
                    let mut at = Some(j);
                    let mut steps = 0;
                    while let Some(i) = at {
                        if i == root {
                            return true;
                        }
                        at = skeleton.joints[i].parent;
                        steps += 1;
                        if steps > skeleton.joints.len() {
                            break;
                        }
                    }
                    false
                })
                .map(|j| skeleton.joints[j].node)
                .collect()
        };
        let hands = [Side::Left, Side::Right].map(|side| {
            joint("hand", side).map_or_else(Vec::new, |h| {
                let all = owned(&under(h));
                let stride = all.len().div_ceil(128).max(1);
                all.into_iter().step_by(stride).collect()
            })
        });
        let shins = [Side::Left, Side::Right]
            .map(|side| fit(joint("lower_leg", side)?, joint("foot", side)));
        let node = |bone: &str, side| map.get(bone, side).map(|m| m.node);
        let legs = match (
            node("upper_leg", Side::Left),
            node("upper_leg", Side::Right),
            node("foot", Side::Left),
            node("foot", Side::Right),
        ) {
            (Some(ul), Some(ur), Some(fl), Some(fr)) => Some(([ul, ur], [fl, fr])),
            _ => None,
        };
        Self {
            capsules,
            hands,
            shins,
            legs,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.capsules.is_empty() && self.legs.is_none()
    }

    /// The body in one pose (`m`: the layout's matrices of that pose).
    pub fn sample(&self, layout: &SkinLayout, m: &[[[f32; 4]; 4]]) -> BodySample {
        let dirs = directions();
        let inverses: Vec<Option<Mat4>> = self
            .capsules
            .iter()
            .map(|c| {
                let inverse = Mat4::from_cols_array_2d(m.get(c.node.0)?).inverse();
                inverse.is_finite().then_some(inverse)
            })
            .collect();
        let hands = [0, 1].map(|k| {
            let mut best: Option<(f32, usize)> = None;
            for &v in &self.hands[k] {
                let p = Vec3::from(ad_document::skin_reference(&layout.vertices[v], m).0);
                for (i, inverse) in inverses.iter().enumerate() {
                    let Some(inverse) = inverse else { continue };
                    let depth = self.capsules[i].depth(inverse, p, &dirs);
                    if best.is_none_or(|(d, _)| depth > d) {
                        best = Some((depth, i));
                    }
                }
            }
            best
        });
        let legs = self.legs.and_then(|(upper, feet)| {
            let at = |n: NodeId| m.get(n.0).map(|w| Vec3::new(w[3][0], w[3][1], w[3][2]));
            let (ul, ur, fl, fr) = (at(upper[0])?, at(upper[1])?, at(feet[0])?, at(feet[1])?);
            let side = (ul - ur).with_y(0.).normalize_or_zero();
            if side == Vec3::ZERO {
                return None;
            }
            let centre = (ul + ur) * 0.5;
            let swap = (fr - centre).dot(side) - (fl - centre).dot(side);
            let (gap, radii) = match (&self.shins[0], &self.shins[1]) {
                (Some(l), Some(r)) => {
                    let (Some((a1, b1)), Some((a2, b2))) = (l.world(m), r.world(m)) else {
                        return Some((swap, f32::INFINITY, 0.));
                    };
                    (segments_distance(a1, b1, a2, b2), l.radius + r.radius)
                }
                _ => (f32::INFINITY, 0.),
            };
            Some((swap, gap, radii))
        });
        BodySample { hands, legs }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_to_segments() {
        let (a, b) = (Vec3::ZERO, Vec3::Y);
        assert!((segment_distance(Vec3::new(1., 0.5, 0.), a, b) - 1.).abs() < 1e-6);
        assert!((segment_distance(Vec3::new(0., 3., 0.), a, b) - 2.).abs() < 1e-6);
        // Parallel and crossing segments.
        let d = segments_distance(a, b, Vec3::X, Vec3::new(1., 1., 0.));
        assert!((d - 1.).abs() < 1e-6);
        let d = segments_distance(
            Vec3::new(-1., 0., 0.),
            Vec3::new(1., 0., 0.),
            Vec3::new(0., -1., 0.5),
            Vec3::new(0., 1., 0.5),
        );
        assert!((d - 0.5).abs() < 1e-6);
    }
}
