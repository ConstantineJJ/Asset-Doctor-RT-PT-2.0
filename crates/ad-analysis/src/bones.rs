//! ADR-0087 §3: the bone map — which joint of a model is the hips, the left
//! foot, the right hand. The canonical skeleton and its synonyms are data
//! (`assets/skeletons/humanoid.json`, `ad.skeleton/1`); this module only
//! normalises names, matches them, orders the spine and falls back to the
//! shape of the skeleton where names say nothing. Every mapped bone says how
//! it was found; joints that match nothing are listed, never guessed.
use ad_document::{AssetDocument, AssetResult, Cancellation, NodeId};
use serde_json::Value;
use std::sync::OnceLock;

/// One joint of the model's skeleton.
#[derive(Clone, Debug, PartialEq)]
pub struct Joint {
    pub node: NodeId,
    pub name: String,
    /// The nearest ancestor that is a joint too (index in `Skeleton::joints`).
    pub parent: Option<usize>,
    /// World position in the authored (rest) pose.
    pub rest: [f32; 3],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skeleton {
    pub joints: Vec<Joint>,
}

impl Skeleton {
    /// Every joint of every skin, linked to its nearest joint ancestor.
    pub fn of(document: &AssetDocument, cancel: &Cancellation) -> AssetResult<Self> {
        let Some(rig) = document.rig() else {
            return Ok(Self::default());
        };
        let mut nodes: Vec<NodeId> = rig
            .skins
            .iter()
            .flat_map(|s| s.joints.iter().copied())
            .collect();
        nodes.sort_by_key(|n| n.0);
        nodes.dedup();
        let all = document.nodes();
        let mut parents = vec![None; all.len()];
        for (i, node) in all.iter().enumerate() {
            for child in &node.children {
                if let Some(slot) = parents.get_mut(child.0) {
                    *slot = Some(i);
                }
            }
        }
        let worlds = document.view().node_worlds(None, cancel)?;
        let index = |node: usize| nodes.binary_search_by_key(&node, |n| n.0).ok();
        let joints = nodes
            .iter()
            .map(|node| {
                let mut up = parents.get(node.0).copied().flatten();
                let mut steps = 0;
                let parent = loop {
                    match up {
                        Some(p) if steps <= all.len() => {
                            if let Some(i) = index(p) {
                                break Some(i);
                            }
                            steps += 1;
                            up = parents.get(p).copied().flatten();
                        }
                        _ => break None,
                    }
                };
                let rest = worlds
                    .get(node.0)
                    .copied()
                    .flatten()
                    .map_or([0.; 3], |m| [m[3][0], m[3][1], m[3][2]]);
                Joint {
                    node: *node,
                    name: all.get(node.0).map_or_else(String::new, |n| n.name.clone()),
                    parent,
                    rest,
                }
            })
            .collect();
        Ok(Self { joints })
    }
    fn depth(&self, mut i: usize) -> usize {
        let mut depth = 0;
        while let Some(p) = self.joints.get(i).and_then(|j| j.parent) {
            depth += 1;
            i = p;
            if depth > self.joints.len() {
                break;
            }
        }
        depth
    }
    fn is_ancestor(&self, ancestor: usize, mut i: usize) -> bool {
        let mut steps = 0;
        while let Some(p) = self.joints.get(i).and_then(|j| j.parent) {
            if p == ancestor {
                return true;
            }
            i = p;
            steps += 1;
            if steps > self.joints.len() {
                break;
            }
        }
        false
    }
    fn children(&self, i: usize) -> Vec<usize> {
        (0..self.joints.len())
            .filter(|&c| self.joints[c].parent == Some(i))
            .collect()
    }
    /// Every joint at (nearly) one point: the file gives no joint positions.
    pub fn collapsed(&self) -> bool {
        let Some(first) = self.joints.first() else {
            return false;
        };
        self.joints.len() > 2
            && self
                .joints
                .iter()
                .all(|j| (0..3).all(|a| (j.rest[a] - first.rest[a]).abs() < 1e-4))
    }
    fn height(&self) -> f32 {
        let (lo, hi) = self
            .joints
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), j| {
                (lo.min(j.rest[1]), hi.max(j.rest[1]))
            });
        (hi - lo).max(0.)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    Center,
    Left,
    Right,
}
impl Side {
    pub fn label(self) -> &'static str {
        match self {
            Side::Center => "",
            Side::Left => "левая",
            Side::Right => "правая",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Side::Center => "center",
            Side::Left => "left",
            Side::Right => "right",
        }
    }
}

/// How a bone was found, from the surest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    /// A synonym from the table, with its side.
    Name,
    /// A spine bone placed by its order from the hips up.
    Chain,
    /// A synonym, the side taken from where the joint is (no side in the name).
    Position,
    /// A twist helper standing in for a bone the skeleton does not have.
    Helper,
    /// The shape of the skeleton (no usable name).
    Topology,
}
impl Confidence {
    pub fn key(self) -> &'static str {
        match self {
            Confidence::Name => "name",
            Confidence::Chain => "chain",
            Confidence::Position => "position",
            Confidence::Helper => "helper",
            Confidence::Topology => "topology",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Confidence::Name => "по имени",
            Confidence::Chain => "по порядку позвоночника",
            Confidence::Position => "по имени, сторона по положению",
            Confidence::Helper => "по вспомогательной кости (twist) — проверьте",
            Confidence::Topology => "по форме скелета — проверьте",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoneSpec {
    pub id: String,
    pub title: String,
    pub paired: bool,
    pub required: bool,
    pub names: Vec<String>,
    chain: Option<bool>,
}

/// A canonical skeleton with its synonyms (`ad.skeleton/1`).
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub title: String,
    prefixes: Vec<String>,
    auxiliary: Vec<String>,
    left: Vec<String>,
    right: Vec<String>,
    pub bones: Vec<BoneSpec>,
}

/// A joint name taken apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub side: Option<Side>,
    pub base: String,
    /// The words of the name (CamelCase split), lower case, side words out.
    pub words: Vec<String>,
}

impl Profile {
    pub fn parse(text: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if v["schema"] != "ad.skeleton/1" {
            return Err("not an ad.skeleton/1 profile".into());
        }
        let strings = |v: &Value| -> Vec<String> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let bones = v["bones"]
            .as_array()
            .ok_or("bones must be a list")?
            .iter()
            .map(|b| {
                let id = b["id"].as_str().ok_or("a bone has no id")?.to_owned();
                Ok(BoneSpec {
                    title: b["title"].as_str().unwrap_or(&id).to_owned(),
                    paired: b["side"] == "pair",
                    required: b["required"] == true,
                    names: strings(&b["names"]),
                    chain: match b["chain"].as_str() {
                        Some("first") => Some(true),
                        Some("last") => Some(false),
                        _ => None,
                    },
                    id,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self {
            id: v["profile"].as_str().unwrap_or("").to_owned(),
            title: v["title"].as_str().unwrap_or("").to_owned(),
            prefixes: strings(&v["prefixes"]),
            auxiliary: strings(&v["auxiliary"]),
            left: strings(&v["sides"]["left"]),
            right: strings(&v["sides"]["right"]),
            bones,
        })
    }
    /// The humanoid profile bundled with AD.
    pub fn humanoid() -> Result<&'static Profile, String> {
        static PROFILE: OnceLock<Result<Profile, String>> = OnceLock::new();
        PROFILE
            .get_or_init(|| Profile::parse(include_str!("../../../assets/skeletons/humanoid.json")))
            .as_ref()
            .map_err(Clone::clone)
    }
    pub fn bone(&self, id: &str) -> Option<&BoneSpec> {
        self.bones.iter().find(|b| b.id == id)
    }

    /// Lower case, one known prefix off, the side out, separators dropped,
    /// a trailing exporter index (`_017`, `.001`) off.
    pub fn normalise(&self, name: &str) -> Name {
        let mut original = name.trim();
        if let Some(dot) = original.rfind('.')
            && original.len() - dot == 4
            && original[dot + 1..].bytes().all(|b| b.is_ascii_digit())
        {
            original = &original[..dot];
        }
        let lower = original.to_lowercase();
        for prefix in &self.prefixes {
            if lower.starts_with(prefix.as_str())
                && original.len() > prefix.len()
                && original.is_char_boundary(prefix.len())
            {
                original = &original[prefix.len()..];
                break;
            }
        }
        let mut tokens: Vec<&str> = original
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .collect();
        if tokens.len() > 1
            && tokens
                .last()
                .is_some_and(|t| t.bytes().all(|b| b.is_ascii_digit()))
        {
            tokens.pop();
        }
        let side_of = |word: &str| {
            if self.left.iter().any(|w| w == word) {
                Some(Side::Left)
            } else if self.right.iter().any(|w| w == word) {
                Some(Side::Right)
            } else if matches!(word, "c" | "center" | "centre") {
                Some(Side::Center)
            } else {
                None
            }
        };
        let mut side = None;
        let mut kept = Vec::new();
        let mut words = Vec::new();
        for token in tokens {
            let lower = token.to_lowercase();
            if let Some(s) = side_of(&lower) {
                side = Some(s);
                continue;
            }
            let mut parts = camel_words(token);
            if parts.len() > 1
                && let Some(s) = side_of(&parts[0]).filter(|s| *s != Side::Center)
            {
                side = Some(s);
                parts.remove(0);
            }
            kept.push(parts.concat());
            words.extend(parts);
        }
        Name {
            side,
            base: kept.concat(),
            words,
        }
    }
    fn auxiliary(&self, name: &Name) -> bool {
        name.words
            .iter()
            .any(|w| self.auxiliary.iter().any(|a| w.starts_with(a.as_str())))
            // A fourth finger joint is the tip's end, not a phalanx.
            || (name.base.ends_with('4')
                && ["thumb", "index", "middle", "ring", "pinky", "little", "mid"]
                    .iter()
                    .any(|f| name.base.contains(f)))
    }
}

/// `LeftHandThumb4` → left, hand, thumb4; `YCBone` → yc, bone; lower case.
fn camel_words(token: &str) -> Vec<String> {
    let chars: Vec<char> = token.chars().collect();
    let mut words = Vec::new();
    let mut word = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let boundary = i > 0
            && c.is_uppercase()
            && (chars[i - 1].is_lowercase()
                || chars[i - 1].is_ascii_digit()
                || chars.get(i + 1).is_some_and(|n| n.is_lowercase())
                    && chars[i - 1].is_uppercase());
        if boundary && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        word.extend(c.to_lowercase());
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// One canonical bone found in the model.
#[derive(Clone, Debug, PartialEq)]
pub struct Mapped {
    pub bone: String,
    pub title: String,
    pub side: Side,
    pub joint: usize,
    pub node: NodeId,
    pub name: String,
    pub confidence: Confidence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Every required bone on both sides.
    Full,
    /// Some of them.
    Partial,
    /// Nothing of this profile.
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoneMap {
    pub profile: String,
    pub title: String,
    pub mapped: Vec<Mapped>,
    /// Extra spine bones between the spine and the chest.
    pub spine_extra: Vec<usize>,
    /// Twist, share, end, eye… joints: helpers, not body bones.
    pub auxiliary: Vec<usize>,
    /// Joints that match nothing, with the reason.
    pub unmapped: Vec<(usize, String)>,
    /// Required bones not found: (bone, side).
    pub missing: Vec<(String, Side)>,
    pub notes: Vec<String>,
    pub verdict: Verdict,
    pub joints: usize,
}
impl BoneMap {
    pub fn get(&self, bone: &str, side: Side) -> Option<&Mapped> {
        self.mapped
            .iter()
            .find(|m| m.bone == bone && m.side == side)
    }
}

struct Candidate {
    joint: usize,
    bone: usize,
    side: Side,
    rank: usize,
    confidence: Confidence,
}

/// The bone map of a skeleton by a profile.
pub fn map(skeleton: &Skeleton, profile: &Profile) -> BoneMap {
    let n = skeleton.joints.len();
    let names: Vec<Name> = skeleton
        .joints
        .iter()
        .map(|j| profile.normalise(&j.name))
        .collect();
    // Which way the model faces, from the names that carry a side: glTF
    // characters face +Z (their left is +X); some face −Z.
    let paired_name = |name: &Name| {
        profile
            .bones
            .iter()
            .any(|b| b.paired && b.names.contains(&name.base))
    };
    let sided: Vec<f32> = names
        .iter()
        .zip(&skeleton.joints)
        .filter(|(n, _)| n.side == Some(Side::Left) && paired_name(n))
        .map(|(_, j)| j.rest[0])
        .collect();
    let faces_minus_z = !skeleton.collapsed()
        && !sided.is_empty()
        && sided.iter().filter(|x| **x < 0.).count() * 2 > sided.len();
    let mut auxiliary = Vec::new();
    let mut candidates = Vec::new();
    let mut chain_members = Vec::new();
    let chain_bones: Vec<usize> = (0..profile.bones.len())
        .filter(|&b| profile.bones[b].chain.is_some())
        .collect();
    for (j, name) in names.iter().enumerate() {
        if name.base.is_empty() {
            continue;
        }
        if profile.auxiliary(name) {
            auxiliary.push(j);
            continue;
        }
        if chain_bones
            .iter()
            .any(|&b| profile.bones[b].names.contains(&name.base))
        {
            chain_members.push(j);
            continue;
        }
        for (b, spec) in profile.bones.iter().enumerate() {
            let Some(rank) = spec.names.iter().position(|s| *s == name.base) else {
                continue;
            };
            let (side, confidence) = match (spec.paired, name.side) {
                (true, Some(side @ (Side::Left | Side::Right))) => (side, Confidence::Name),
                (true, _) => (
                    if (skeleton.joints[j].rest[0] >= 0.) != faces_minus_z {
                        Side::Left
                    } else {
                        Side::Right
                    },
                    Confidence::Position,
                ),
                (false, None | Some(Side::Center)) => (Side::Center, Confidence::Name),
                (false, Some(_)) => continue,
            };
            candidates.push(Candidate {
                joint: j,
                bone: b,
                side,
                rank,
                confidence,
            });
            break;
        }
    }
    let mut taken = vec![false; n];
    let mut mapped: Vec<Mapped> = Vec::new();
    let mut unmapped: Vec<(usize, String)> = Vec::new();
    let push = |mapped: &mut Vec<Mapped>,
                taken: &mut Vec<bool>,
                bone: &BoneSpec,
                side: Side,
                joint: usize,
                confidence: Confidence| {
        taken[joint] = true;
        mapped.push(Mapped {
            bone: bone.id.clone(),
            title: bone.title.clone(),
            side,
            joint,
            node: skeleton.joints[joint].node,
            name: skeleton.joints[joint].name.clone(),
            confidence,
        });
    };
    // One joint per (bone, side): the best synonym; for the hips the
    // deepest one (Character Creator has Hip above Pelvis).
    let mut keys: Vec<(usize, Side)> = candidates.iter().map(|c| (c.bone, c.side)).collect();
    keys.sort();
    keys.dedup();
    for (bone, side) in keys {
        let mut group: Vec<&Candidate> = candidates
            .iter()
            .filter(|c| c.bone == bone && c.side == side)
            .collect();
        let hips = profile.bones[bone].id == "hips";
        group.sort_by_key(|c| {
            let depth = skeleton.depth(c.joint);
            (
                c.confidence,
                if hips { 0 } else { c.rank },
                if hips { usize::MAX - depth } else { depth },
            )
        });
        let best = group[0];
        push(
            &mut mapped,
            &mut taken,
            &profile.bones[bone],
            side,
            best.joint,
            best.confidence,
        );
        for other in &group[1..] {
            unmapped.push((
                other.joint,
                format!("второй кандидат для «{}»", profile.bones[bone].title),
            ));
            taken[other.joint] = true;
        }
    }
    // The spine: ordered from the hips up.
    let mut spine_extra = Vec::new();
    chain_members.sort_by_key(|&j| (skeleton.depth(j), (skeleton.joints[j].rest[1] * 1e4) as i64));
    let first = chain_bones
        .iter()
        .find(|&&b| profile.bones[b].chain == Some(true));
    let last = chain_bones
        .iter()
        .find(|&&b| profile.bones[b].chain == Some(false));
    if let (Some(&first), Some(&j)) = (first, chain_members.first()) {
        push(
            &mut mapped,
            &mut taken,
            &profile.bones[first],
            Side::Center,
            j,
            Confidence::Chain,
        );
    }
    if chain_members.len() > 1
        && let (Some(&last), Some(&j)) = (last, chain_members.last())
    {
        push(
            &mut mapped,
            &mut taken,
            &profile.bones[last],
            Side::Center,
            j,
            Confidence::Chain,
        );
        for &j in &chain_members[1..chain_members.len() - 1] {
            spine_extra.push(j);
            taken[j] = true;
        }
    }
    for &j in &auxiliary {
        taken[j] = true;
    }
    let mut notes = Vec::new();
    // Legs by shape when the hips are known by name but the legs are not.
    let hips = mapped.iter().find(|m| m.bone == "hips").map(|m| m.joint);
    let has = |mapped: &Vec<Mapped>, id: &str, side| {
        mapped.iter().any(|m| m.bone == id && m.side == side)
    };
    if let Some(h) = hips
        && !has(&mapped, "upper_leg", Side::Left)
        && !has(&mapped, "upper_leg", Side::Right)
        && let Some(legs) = leg_chains(skeleton, h, &taken)
    {
        for (side, chain) in [(Side::Left, legs.0), (Side::Right, legs.1)] {
            for (id, &joint) in ["upper_leg", "lower_leg", "foot", "toes"]
                .iter()
                .zip(&chain)
            {
                if let Some(spec) = profile.bone(id) {
                    push(
                        &mut mapped,
                        &mut taken,
                        spec,
                        side,
                        joint,
                        Confidence::Topology,
                    );
                }
            }
        }
        notes.push("ноги найдены по форме скелета: имена костей ног не из таблицы".into());
    }
    // Twist helpers stand in for limb bones the skeleton does not have.
    let mut helped = false;
    for spec in profile.bones.iter().filter(|b| b.required && b.paired) {
        for side in [Side::Left, Side::Right] {
            if has(&mapped, &spec.id, side) {
                continue;
            }
            let helper = auxiliary
                .iter()
                .copied()
                .filter(|&j| names[j].side == Some(side))
                .filter_map(|j| {
                    let words = &names[j].words;
                    let at = words.iter().position(|w| w.starts_with("twist"))?;
                    let base = words[..at].concat();
                    spec.names.contains(&base).then_some(j)
                })
                .min_by_key(|&j| (skeleton.depth(j), skeleton.joints[j].name.clone()));
            if let Some(j) = helper {
                push(&mut mapped, &mut taken, spec, side, j, Confidence::Helper);
                auxiliary.retain(|&a| a != j);
                helped = true;
            }
        }
    }
    if helped {
        notes.push("у части конечностей нет основной кости — взяты twist-кости".into());
    }
    for (j, _) in taken.iter().enumerate().filter(|(_, t)| !**t) {
        unmapped.push((j, "имя не из таблицы".into()));
    }
    unmapped.sort_by_key(|u| u.0);
    if faces_minus_z {
        notes.push(
            "левые кости лежат на −X: модель, похоже, смотрит в −Z (не ошибка, учитывается)".into(),
        );
    }
    let mut missing = Vec::new();
    for spec in profile.bones.iter().filter(|b| b.required) {
        let sides: &[Side] = if spec.paired {
            &[Side::Left, Side::Right]
        } else {
            &[Side::Center]
        };
        for &side in sides {
            if !has(&mapped, &spec.id, side) {
                missing.push((spec.id.clone(), side));
            }
        }
    }
    let required = profile
        .bones
        .iter()
        .filter(|b| b.required)
        .map(|b| if b.paired { 2 } else { 1 })
        .sum::<usize>();
    // A quadruped's front legs are not arms: hands at the floor.
    let floor = skeleton
        .joints
        .iter()
        .map(|j| j.rest[1])
        .fold(f32::INFINITY, f32::min);
    let height = skeleton.height().max(1e-6);
    let low = |side| {
        mapped
            .iter()
            .find(|m| m.bone == "hand" && m.side == side)
            .is_some_and(|m| skeleton.joints[m.joint].rest[1] - floor < height * 0.2)
    };
    let collapsed = skeleton.collapsed();
    if collapsed {
        notes.push("все суставы в одной точке: положения костей в файле не заданы — проверки по положению костей пропущены".into());
    }
    let four_legs = !collapsed && low(Side::Left) && low(Side::Right);
    if four_legs {
        notes.push(
            "кисти у пола: похоже на четвероногое — профиль «гуманоид» подходит не полностью"
                .into(),
        );
    }
    let verdict = if missing.is_empty() && required > 0 && !four_legs {
        Verdict::Full
    } else if missing.len() < required {
        Verdict::Partial
    } else {
        Verdict::None
    };
    mapped.sort_by_key(|m| {
        (
            profile
                .bones
                .iter()
                .position(|b| b.id == m.bone)
                .unwrap_or(usize::MAX),
            m.side,
        )
    });
    BoneMap {
        profile: profile.id.clone(),
        title: profile.title.clone(),
        mapped,
        spine_extra,
        auxiliary,
        unmapped,
        missing,
        notes,
        verdict,
        joints: n,
    }
}

/// Two mirror chains from the hips down to the lowest joints: (left, right),
/// each hips-child first. None unless both reach near the floor and mirror.
fn leg_chains(
    skeleton: &Skeleton,
    hips: usize,
    taken: &[bool],
) -> Option<(Vec<usize>, Vec<usize>)> {
    let height = skeleton.height().max(1e-6);
    let floor = skeleton
        .joints
        .iter()
        .map(|j| j.rest[1])
        .fold(f32::INFINITY, f32::min);
    let hip = skeleton.joints[hips].rest;
    let mut chains: Vec<Vec<usize>> = Vec::new();
    for child in skeleton.children(hips) {
        if taken[child] {
            continue;
        }
        // Follow the lowest child down.
        let mut chain = vec![child];
        let mut at = child;
        loop {
            let next = skeleton
                .children(at)
                .into_iter()
                .filter(|&c| !taken[c])
                .min_by(|&a, &b| skeleton.joints[a].rest[1].total_cmp(&skeleton.joints[b].rest[1]));
            match next {
                Some(c) if chain.len() < 6 => {
                    chain.push(c);
                    at = c;
                }
                _ => break,
            }
        }
        let end = skeleton.joints[*chain.last()?].rest;
        let descends = chain.windows(2).all(|w| {
            skeleton.joints[w[1]].rest[1] <= skeleton.joints[w[0]].rest[1] + height * 0.05
        });
        if chain.len() >= 3 && descends && end[1] - floor < height * 0.15 && end[1] < hip[1] {
            chains.push(chain);
        }
    }
    let x = |c: &Vec<usize>| skeleton.joints[c[0]].rest[0] - hip[0];
    let left = chains
        .iter()
        .filter(|c| x(c) > 0.)
        .max_by(|a, b| x(a).total_cmp(&x(b)))?;
    let right = chains
        .iter()
        .filter(|c| x(c) < 0.)
        .min_by(|a, b| x(a).total_cmp(&x(b)))?;
    let (xl, xr) = (x(left), x(right));
    // Mirror: about as far to each side, about as long.
    if (xl + xr).abs() > (xl - xr).abs() * 0.5 || left.len().abs_diff(right.len()) > 1 {
        return None;
    }
    let _ = skeleton.is_ancestor(hips, left[0]);
    Some((left.clone(), right.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A skeleton from (name, parent name, position).
    fn skeleton(spec: &[(&str, Option<&str>, [f32; 3])]) -> Skeleton {
        let index = |name: &str| spec.iter().position(|s| s.0 == name);
        Skeleton {
            joints: spec
                .iter()
                .enumerate()
                .map(|(i, (name, parent, rest))| Joint {
                    node: NodeId(i),
                    name: (*name).into(),
                    parent: parent.and_then(index),
                    rest: *rest,
                })
                .collect(),
        }
    }
    /// A humanoid in a T-pose; `n` names the bones of one convention.
    fn humanoid(n: &dyn Fn(&str) -> String) -> Skeleton {
        let owned: Vec<(String, Option<String>, [f32; 3])> = vec![
            (n("hips"), None, [0., 1., 0.]),
            (n("spine"), Some(n("hips")), [0., 1.1, 0.]),
            (n("spine1"), Some(n("spine")), [0., 1.2, 0.]),
            (n("spine2"), Some(n("spine1")), [0., 1.3, 0.]),
            (n("neck"), Some(n("spine2")), [0., 1.5, 0.]),
            (n("head"), Some(n("neck")), [0., 1.6, 0.]),
            (n("l_shoulder"), Some(n("spine2")), [0.1, 1.45, 0.]),
            (n("l_arm"), Some(n("l_shoulder")), [0.2, 1.45, 0.]),
            (n("l_forearm"), Some(n("l_arm")), [0.45, 1.45, 0.]),
            (n("l_hand"), Some(n("l_forearm")), [0.7, 1.45, 0.]),
            (n("r_shoulder"), Some(n("spine2")), [-0.1, 1.45, 0.]),
            (n("r_arm"), Some(n("r_shoulder")), [-0.2, 1.45, 0.]),
            (n("r_forearm"), Some(n("r_arm")), [-0.45, 1.45, 0.]),
            (n("r_hand"), Some(n("r_forearm")), [-0.7, 1.45, 0.]),
            (n("l_upleg"), Some(n("hips")), [0.1, 0.95, 0.]),
            (n("l_leg"), Some(n("l_upleg")), [0.1, 0.5, 0.]),
            (n("l_foot"), Some(n("l_leg")), [0.1, 0.08, 0.]),
            (n("l_toe"), Some(n("l_foot")), [0.1, 0.02, 0.12]),
            (n("r_upleg"), Some(n("hips")), [-0.1, 0.95, 0.]),
            (n("r_leg"), Some(n("r_upleg")), [-0.1, 0.5, 0.]),
            (n("r_foot"), Some(n("r_leg")), [-0.1, 0.08, 0.]),
            (n("r_toe"), Some(n("r_foot")), [-0.1, 0.02, 0.12]),
        ];
        let spec: Vec<(&str, Option<&str>, [f32; 3])> = owned
            .iter()
            .map(|(a, b, c)| (a.as_str(), b.as_deref(), *c))
            .collect();
        skeleton(&spec)
    }
    fn mixamo(key: &str) -> String {
        let side = |s: &str| if s == "l" { "Left" } else { "Right" };
        let name = match key.split_once('_') {
            Some((s, "shoulder")) => format!("{}Shoulder", side(s)),
            Some((s, "arm")) => format!("{}Arm", side(s)),
            Some((s, "forearm")) => format!("{}ForeArm", side(s)),
            Some((s, "hand")) => format!("{}Hand", side(s)),
            Some((s, "upleg")) => format!("{}UpLeg", side(s)),
            Some((s, "leg")) => format!("{}Leg", side(s)),
            Some((s, "foot")) => format!("{}Foot", side(s)),
            Some((s, "toe")) => format!("{}ToeBase", side(s)),
            _ => {
                let mut c = key.chars();
                c.next()
                    .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
            }
        };
        format!("mixamorig:{name}")
    }
    fn profile() -> &'static Profile {
        Profile::humanoid().unwrap()
    }
    fn bone<'a>(map: &'a BoneMap, id: &str, side: Side) -> &'a str {
        map.get(id, side).map_or("-", |m| m.name.as_str())
    }

    #[test]
    fn the_bundled_profile_parses() {
        let p = profile();
        assert_eq!(p.id, "humanoid");
        assert!(p.bones.iter().filter(|b| b.required).count() >= 8);
        let n = p.normalise("mixamorig:LeftUpLeg");
        assert_eq!((n.side, n.base.as_str()), (Some(Side::Left), "upleg"));
        assert_eq!(n.words, ["up", "leg"]);
        assert_eq!(p.normalise("J_Bip_L_UpperLeg").base, "upperleg");
        assert_eq!(p.normalise("thigh.L").side, Some(Side::Left));
        assert_eq!(p.normalise("b_LeftFoot01_017").base, "foot01");
        assert_eq!(p.normalise("Spine.001").base, "spine");
        let n = p.normalise("upper_arm.R");
        assert_eq!((n.side, n.base.as_str()), (Some(Side::Right), "upperarm"));
        // The owner's Russian names (renamed in AD).
        let n = p.normalise("Левая нога");
        assert_eq!((n.side, n.base.as_str()), (Some(Side::Left), "нога"));
        // Helpers by whole words: «YellowCar» is not an «eye».
        assert!(!p.auxiliary(&p.normalise("YCBone__YellowCar_Susp_Steer_FL")));
        assert!(p.auxiliary(&p.normalise("mixamorig:HeadTop_End")));
        assert!(p.auxiliary(&p.normalise("L_ThighTwist01")));
        assert!(p.auxiliary(&p.normalise("J_Adj_L_FaceEye")));
        assert!(p.auxiliary(&p.normalise("mixamorig:LeftHandThumb4")));
    }

    #[test]
    fn twist_helpers_stand_in_for_missing_limb_bones() {
        let s = skeleton(&[
            ("Pelvis", None, [0., 1., 0.]),
            ("Head", Some("Pelvis"), [0., 1.6, 0.]),
            ("L_ThighTwist01", Some("Pelvis"), [0.1, 0.9, 0.]),
            ("L_ThighTwist02", Some("L_ThighTwist01"), [0.1, 0.7, 0.]),
            ("L_Foot", Some("L_ThighTwist02"), [0.1, 0.08, 0.]),
        ]);
        let map = map(&s, profile());
        let thigh = map.get("upper_leg", Side::Left).unwrap();
        assert_eq!(thigh.name, "L_ThighTwist01");
        assert_eq!(thigh.confidence, Confidence::Helper);
        assert!(map.notes.iter().any(|n| n.contains("twist")));
    }

    #[test]
    fn a_collapsed_skeleton_is_noted_not_called_a_quadruped() {
        let mut s = humanoid(&mixamo);
        for j in &mut s.joints {
            j.rest = [0.02, -0.4, 0.07];
        }
        let map = map(&s, profile());
        assert_eq!(map.verdict, Verdict::Full);
        assert!(
            map.notes.iter().any(|n| n.contains("одной точке")),
            "{:?}",
            map.notes
        );
        assert!(!map.notes.iter().any(|n| n.contains("четвероногое")));
    }

    #[test]
    fn a_quadruped_is_not_a_full_humanoid() {
        let mut s = humanoid(&mixamo);
        for j in &mut s.joints {
            if j.name.contains("Hand") {
                j.rest[1] = 0.05;
            }
        }
        let map = map(&s, profile());
        assert_eq!(map.verdict, Verdict::Partial);
        assert!(map.notes.iter().any(|n| n.contains("четвероногое")));
    }

    #[test]
    fn mixamo_maps_fully_by_name_and_orders_the_spine() {
        let map = map(&humanoid(&mixamo), profile());
        assert_eq!(map.verdict, Verdict::Full, "{:?}", map.missing);
        assert_eq!(bone(&map, "upper_leg", Side::Left), "mixamorig:LeftUpLeg");
        assert_eq!(bone(&map, "lower_leg", Side::Right), "mixamorig:RightLeg");
        assert_eq!(bone(&map, "upper_arm", Side::Left), "mixamorig:LeftArm");
        assert_eq!(bone(&map, "spine", Side::Center), "mixamorig:Spine");
        assert_eq!(bone(&map, "chest", Side::Center), "mixamorig:Spine2");
        assert_eq!(map.spine_extra.len(), 1, "Spine1 lies between");
        assert!(map.unmapped.is_empty(), "{:?}", map.unmapped);
        assert!(map.notes.is_empty(), "{:?}", map.notes);
    }

    #[test]
    fn character_creator_takes_the_pelvis_under_the_hip_and_skips_twists() {
        let s = skeleton(&[
            ("Hip", None, [0., 1., 0.]),
            ("Pelvis", Some("Hip"), [0., 1., 0.]),
            ("Waist", Some("Hip"), [0., 1.1, 0.]),
            ("Spine01", Some("Waist"), [0., 1.2, 0.]),
            ("Spine02", Some("Spine01"), [0., 1.3, 0.]),
            ("Head", Some("Spine02"), [0., 1.6, 0.]),
            ("L_Thigh", Some("Pelvis"), [0.1, 0.95, 0.]),
            ("L_ThighTwist01", Some("L_Thigh"), [0.1, 0.8, 0.]),
            ("L_Calf", Some("L_Thigh"), [0.1, 0.5, 0.]),
            ("L_Foot", Some("L_Calf"), [0.1, 0.08, 0.]),
            ("R_Thigh", Some("Pelvis"), [-0.1, 0.95, 0.]),
            ("R_Calf", Some("R_Thigh"), [-0.1, 0.5, 0.]),
            ("R_Foot", Some("R_Calf"), [-0.1, 0.08, 0.]),
            ("L_Upperarm", Some("Spine02"), [0.2, 1.45, 0.]),
            ("L_Forearm", Some("L_Upperarm"), [0.45, 1.45, 0.]),
            ("L_Hand", Some("L_Forearm"), [0.7, 1.45, 0.]),
            ("L_Mid1", Some("L_Hand"), [0.75, 1.45, 0.]),
            ("R_Upperarm", Some("Spine02"), [-0.2, 1.45, 0.]),
            ("R_Forearm", Some("R_Upperarm"), [-0.45, 1.45, 0.]),
            ("R_Hand", Some("R_Forearm"), [-0.7, 1.45, 0.]),
        ]);
        let map = map(&s, profile());
        assert_eq!(map.verdict, Verdict::Full, "{:?}", map.missing);
        assert_eq!(bone(&map, "hips", Side::Center), "Pelvis");
        assert_eq!(bone(&map, "spine", Side::Center), "Waist");
        assert_eq!(bone(&map, "chest", Side::Center), "Spine02");
        assert_eq!(bone(&map, "middle_1", Side::Left), "L_Mid1");
        assert_eq!(map.auxiliary.len(), 1, "the twist bone is a helper");
        assert!(
            map.unmapped
                .iter()
                .any(|(j, why)| s.joints[*j].name == "Hip" && why.contains("Таз"))
        );
    }

    #[test]
    fn vrm_and_rigify_names_map_too() {
        let vrm = |k: &str| {
            let (side, rest) = match k.split_once('_') {
                Some(("l", r)) => ("L", r),
                Some(("r", r)) => ("R", r),
                _ => ("C", k),
            };
            let body = match rest {
                "upleg" => "UpperLeg",
                "leg" => "LowerLeg",
                "arm" => "UpperArm",
                "forearm" => "LowerArm",
                "toe" => "ToeBase",
                "spine1" => "Chest",
                "spine2" => "UpperChest",
                other => other,
            };
            let mut c = body.chars();
            let body: String = c
                .next()
                .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect());
            format!("J_Bip_{side}_{body}")
        };
        let map = map(&humanoid(&vrm), profile());
        assert_eq!(map.verdict, Verdict::Full, "{:?}", map.missing);
        assert_eq!(
            bone(&map, "upper_chest", Side::Center),
            "J_Bip_C_UpperChest"
        );
        assert_eq!(bone(&map, "chest", Side::Center), "J_Bip_C_Chest");
        let rigify = |k: &str| match k.split_once('_') {
            Some((s, body)) => {
                let body = match body {
                    "upleg" => "thigh",
                    "leg" => "shin",
                    "arm" => "upper_arm",
                    "toe" => "toe",
                    other => other,
                };
                format!("{body}.{}", s.to_uppercase())
            }
            None => k.to_owned(),
        };
        let map = super::map(&humanoid(&rigify), profile());
        assert_eq!(map.verdict, Verdict::Full, "{:?}", map.missing);
        assert_eq!(bone(&map, "lower_leg", Side::Left), "shin.L");
    }

    #[test]
    fn unknown_leg_names_are_found_by_shape_and_marked() {
        let s = humanoid(&|k: &str| match k.split_once('_') {
            Some((side, "upleg")) => format!("{side}_A"),
            Some((side, "leg")) => format!("{side}_B"),
            Some((side, "foot")) => format!("{side}_C"),
            Some((side, "toe")) => format!("{side}_D"),
            _ => mixamo(k),
        });
        let map = map(&s, profile());
        assert_eq!(map.verdict, Verdict::Full, "{:?}", map.missing);
        let foot = map.get("foot", Side::Left).unwrap();
        assert_eq!(foot.name, "l_C");
        assert_eq!(foot.confidence, Confidence::Topology);
        assert!(!map.notes.is_empty());
    }

    #[test]
    fn a_character_without_legs_is_partial_and_lists_what_is_missing() {
        // The hovering Reaper: torso, chest, head, one arm, a cloak.
        let s = skeleton(&[
            ("root", None, [0., 0.5, 0.]),
            ("torso", Some("root"), [0., 1., 0.]),
            ("chest", Some("torso"), [0., 1.2, 0.]),
            ("head", Some("chest"), [0., 1.5, 0.]),
            ("arm_L", Some("chest"), [0.2, 1.3, 0.]),
            ("hand_L", Some("arm_L"), [0.5, 1.3, 0.]),
            ("cloak_00_1", Some("torso"), [0.1, 0.8, 0.]),
            ("cloak_00_2", Some("cloak_00_1"), [0.1, 0.4, 0.]),
        ]);
        let map = map(&s, profile());
        assert_eq!(map.verdict, Verdict::Partial);
        assert!(map.missing.contains(&("hips".into(), Side::Center)));
        assert!(map.missing.contains(&("foot".into(), Side::Right)));
        assert_eq!(bone(&map, "upper_arm", Side::Left), "arm_L");
        assert!(
            map.get("upper_leg", Side::Left).is_none(),
            "no legs guessed from the cloak"
        );
        assert_eq!(
            map.unmapped.len(),
            3,
            "root and the cloak: {:?}",
            map.unmapped
        );
    }

    #[test]
    fn a_model_facing_minus_z_is_noted() {
        let mut s = humanoid(&mixamo);
        for j in &mut s.joints {
            j.rest[0] = -j.rest[0];
        }
        let map = map(&s, profile());
        assert_eq!(map.verdict, Verdict::Full);
        assert!(
            map.notes.iter().any(|n| n.contains("−Z")),
            "{:?}",
            map.notes
        );
    }
}
