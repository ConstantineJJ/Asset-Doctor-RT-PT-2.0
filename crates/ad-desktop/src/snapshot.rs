//! Plan step 4 (owner 14.12): a picture of a finding without a window. The
//! shown scene is rasterised on the CPU — the same world-space geometry the
//! viewport draws, base colours with a soft headlight — and the finding's
//! elements are painted over it in the highlight colour, always visible.
//! The camera looks at the finding from outside the model; geometry between
//! the camera and the finding is cut away so nothing hides it.
//!
//! No textures, no PBR: the picture shows where the finding is, not how the
//! material looks.
use crate::finding_focus::{CheckEvery, Focus};
use ad_document::{AssetResult, Bounds, Cancellation, GeometrySnapshot};

/// A rendered picture, sRGB RGBA rows from the top.
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Pixels covered by the finding's elements (in output pixels).
    pub highlighted: usize,
    /// Pixels covered by the model.
    pub model: usize,
}

/// Each output pixel is the mean of SUPER × SUPER samples.
const SUPER: usize = 2;
/// Vertical field of view, radians (40°).
const FOV: f32 = 0.698_131_7;
const TOP: [f32; 3] = [38., 44., 56.];
const BOTTOM: [f32; 3] = [20., 23., 30.];

type V3 = [f32; 3];
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, k: f32) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn normalize(a: V3) -> Option<V3> {
    let len = dot(a, a).sqrt();
    (len > 1e-12 && len.is_finite()).then(|| scale(a, 1. / len))
}
fn centre(b: &Bounds) -> V3 {
    std::array::from_fn(|i| (b.min[i] + b.max[i]) * 0.5)
}
fn radius(b: &Bounds) -> f32 {
    dot(sub(b.max, b.min), sub(b.max, b.min)).sqrt() * 0.5
}

/// Where the picture is taken from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub eye: V3,
    pub target: V3,
    /// Geometry nearer to the eye than this is cut away.
    pub near: f32,
    right: V3,
    up: V3,
    forward: V3,
}

impl View {
    /// Looks at the finding from the direction where its part and its
    /// elements show largest (owner 14.12: flat parts were seen edge-on),
    /// preferring the outside of the model and a view from a little above;
    /// close enough to see the finding and some of its part around.
    pub fn of(scene: &GeometrySnapshot, focus: &Focus, aspect: f32) -> Self {
        let model = scene.bounds;
        let model_radius = radius(&model).max(1e-6);
        let spot = focus.bounds.unwrap_or(model);
        let target = centre(&spot);
        let extent = (radius(&spot) * 1.6).clamp(model_radius * 0.12, model_radius * 1.1);
        let back = best_side(scene, focus, sub(target, centre(&model)));
        Self::toward(target, extent, back, aspect)
    }
    /// ADR-0087: the camera on `target` from the direction `back` (from the
    /// target toward the eye), framing `extent` around it.
    pub fn toward(target: V3, extent: f32, back: V3, aspect: f32) -> Self {
        let back = normalize(back).unwrap_or([0., 0., 1.]);
        let tan = (FOV * 0.5).tan();
        let distance = extent / tan / aspect.min(1.);
        let eye = add(target, scale(back, distance));
        let forward = scale(back, -1.);
        let up_hint = if forward[1].abs() > 0.98 {
            [0., 0., 1.]
        } else {
            [0., 1., 0.]
        };
        let right = normalize(cross(forward, up_hint)).unwrap_or([1., 0., 0.]);
        let up = cross(right, forward);
        Self {
            eye,
            target,
            near: (distance - extent * 1.5).max(distance * 0.02),
            right,
            up,
            forward,
        }
    }
    /// Camera space: x right, y up, z forward (depth).
    fn camera(&self, p: V3) -> V3 {
        let d = sub(p, self.eye);
        [dot(d, self.right), dot(d, self.up), dot(d, self.forward)]
    }
}

/// The 26 directions of a cube's faces, edges and corners.
fn directions() -> Vec<V3> {
    let mut all = Vec::with_capacity(26);
    for x in -1..=1 {
        for y in -1..=1 {
            for z in -1..=1 {
                if let Some(d) = normalize([x as f32, y as f32, z as f32]) {
                    all.push(d);
                }
            }
        }
    }
    all
}

/// The direction (from the finding towards the camera) that shows the most
/// of the finding's part and elements.
fn best_side(scene: &GeometrySnapshot, focus: &Focus, outward: V3) -> V3 {
    // The part's surface, as area-weighted normals (at most 200 000 faces).
    let mut faces: Vec<V3> = Vec::new();
    for draw in scene.draws.iter().filter(|d| d.mesh == focus.mesh) {
        let start = draw.index_start as usize;
        let end = (start + draw.index_count as usize).min(scene.indices.len());
        for face in scene.indices[start..end].as_chunks::<3>().0 {
            if faces.len() >= 200_000 {
                break;
            }
            // Snapshot indices are already scene-wide.
            let p = [face[0], face[1], face[2]].map(|i| scene.positions.get(i as usize));
            if let [Some(a), Some(b), Some(c)] = p {
                faces.push(scale(cross(sub(*b, *a), sub(*c, *a)), 0.5));
            }
        }
    }
    // The finding's segments as vectors: seen longest across the view.
    let segments: Vec<V3> = focus
        .segments
        .iter()
        .take(20_000)
        .map(|[a, b]| sub(*b, *a))
        .collect();
    let area: f32 = faces.iter().map(|f| dot(*f, *f).sqrt()).sum();
    let length: f32 = segments.iter().map(|v| dot(*v, *v).sqrt()).sum();
    let outward = normalize(outward);
    let mut best = ([0.55, 0.35, 0.75], f32::MIN);
    for d in directions() {
        let surface = faces.iter().map(|f| dot(*f, d).abs()).sum::<f32>() / area.max(1e-20);
        let lines = segments
            .iter()
            .map(|v| (dot(*v, *v) - dot(*v, d).powi(2)).max(0.).sqrt())
            .sum::<f32>()
            / length.max(1e-20);
        let outside = outward.map_or(0., |o| dot(o, d));
        let score = surface + lines + 0.35 * outside + 0.15 * d[1];
        if score > best.1 + 1e-6 {
            best = (d, score);
        }
    }
    best.0
}

struct Raster {
    width: usize,
    height: usize,
    tan: f32,
    aspect: f32,
    color: Vec<[f32; 3]>,
    /// 1 / depth of the nearest surface (0: background).
    depth: Vec<f32>,
    mask: Vec<bool>,
}

impl Raster {
    fn screen(&self, c: V3) -> [f32; 2] {
        let (w, h) = (self.width as f32, self.height as f32);
        [
            w * 0.5 + c[0] / (c[2] * self.tan * self.aspect) * w * 0.5,
            h * 0.5 - c[1] / (c[2] * self.tan) * h * 0.5,
        ]
    }
    fn triangle(&mut self, c: [V3; 3], shade: [f32; 3]) {
        // Wholly outside one side of the view: nothing to draw.
        let (tx, ty) = (self.tan * self.aspect, self.tan);
        if c.iter().all(|p| p[0] > p[2] * tx)
            || c.iter().all(|p| p[0] < -p[2] * tx)
            || c.iter().all(|p| p[1] > p[2] * ty)
            || c.iter().all(|p| p[1] < -p[2] * ty)
        {
            return;
        }
        let s = c.map(|p| self.screen(p));
        let area =
            (s[1][0] - s[0][0]) * (s[2][1] - s[0][1]) - (s[2][0] - s[0][0]) * (s[1][1] - s[0][1]);
        if area.abs() < 1e-9 || !area.is_finite() {
            return;
        }
        let sign = area.signum();
        let min_y = s
            .iter()
            .map(|p| p[1])
            .fold(f32::MAX, f32::min)
            .floor()
            .max(0.);
        let max_y = s
            .iter()
            .map(|p| p[1])
            .fold(f32::MIN, f32::max)
            .ceil()
            .min(self.height as f32 - 1.);
        if max_y < min_y {
            return;
        }
        let inv = c.map(|p| 1. / p[2]);
        // Edge i runs from corner k to corner l; its function is
        // w_i(x) = cx_i - dx_i · x on a row, inside where sign · w_i ≥ 0.
        let edges = [(1, 2), (2, 0), (0, 1)];
        for y in min_y as usize..=max_y as usize {
            let py = y as f32 + 0.5;
            let (mut lo, mut hi) = (0f32, self.width as f32);
            let mut row = [(0f32, 0f32); 3];
            for (e, &(k, l)) in edges.iter().enumerate() {
                let slope = s[l][1] - s[k][1];
                let constant = (s[l][0] - s[k][0]) * (py - s[k][1]) + slope * s[k][0];
                row[e] = (constant, slope);
                // sign · (constant − slope · x) ≥ 0
                let (cs, ds) = (sign * constant, sign * slope);
                if ds.abs() < 1e-12 {
                    if cs < 0. {
                        lo = f32::MAX;
                    }
                } else if ds > 0. {
                    hi = hi.min(cs / ds);
                } else {
                    lo = lo.max(cs / ds);
                }
            }
            if lo > hi || lo.is_nan() || hi.is_nan() {
                continue;
            }
            let first = (lo - 0.5).ceil().max(0.) as usize;
            let last = ((hi - 0.5).floor()).min(self.width as f32 - 1.);
            if last < 0. {
                continue;
            }
            for x in first..=last as usize {
                let px = x as f32 + 0.5;
                let w = row.map(|(constant, slope)| constant - slope * px);
                let z = (w[0] * inv[0] + w[1] * inv[1] + w[2] * inv[2]) / area;
                let i = y * self.width + x;
                if z > self.depth[i] {
                    self.depth[i] = z;
                    self.color[i] = shade;
                }
            }
        }
    }
    fn dot(&mut self, at: [f32; 2], r: f32, color: [f32; 3]) {
        let reach = r.ceil() as isize;
        let (cx, cy) = (at[0].floor() as isize, at[1].floor() as isize);
        for y in cy - reach..=cy + reach {
            for x in cx - reach..=cx + reach {
                if x < 0 || y < 0 || x >= self.width as isize || y >= self.height as isize {
                    continue;
                }
                let (dx, dy) = (x as f32 + 0.5 - at[0], y as f32 + 0.5 - at[1]);
                if dx * dx + dy * dy <= r * r {
                    let i = y as usize * self.width + x as usize;
                    self.color[i] = color;
                    self.mask[i] = true;
                }
            }
        }
    }
    fn segment(&mut self, a: [f32; 2], b: [f32; 2], r: f32, color: [f32; 3]) {
        // Only the part inside the picture (Liang–Barsky): a close-up cuts
        // long edges that run far outside it.
        let (lo, hi) = ([-r, -r], [self.width as f32 + r, self.height as f32 + r]);
        let d = [b[0] - a[0], b[1] - a[1]];
        let (mut t0, mut t1) = (0f32, 1f32);
        for axis in 0..2 {
            for (p, q) in [
                (-d[axis], a[axis] - lo[axis]),
                (d[axis], hi[axis] - a[axis]),
            ] {
                if p.abs() < 1e-12 {
                    if q < 0. {
                        return;
                    }
                } else {
                    let t = q / p;
                    if p < 0. {
                        t0 = t0.max(t);
                    } else {
                        t1 = t1.min(t);
                    }
                }
            }
        }
        if t0 > t1 || !t0.is_finite() || !t1.is_finite() {
            return;
        }
        let (a, b) = (
            [a[0] + d[0] * t0, a[1] + d[1] * t0],
            [a[0] + d[0] * t1, a[1] + d[1] * t1],
        );
        let span = (b[0] - a[0]).abs().max((b[1] - a[1]).abs());
        let steps = (span / (r * 0.75)).ceil().clamp(1., 4096.) as usize;
        for k in 0..=steps {
            let t = k as f32 / steps as f32;
            self.dot(
                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
                r,
                color,
            );
        }
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0., 1.);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1. / 2.4) - 0.055
    }
}

/// Renders `focus` on `scene` at `width` × `height`, the finding's elements
/// in `color` (sRGB).
pub fn render(
    scene: &GeometrySnapshot,
    focus: &Focus,
    color: [u8; 3],
    width: u32,
    height: u32,
    cancel: &Cancellation,
) -> AssetResult<Shot> {
    let aspect = width.max(1) as f32 / height.max(1) as f32;
    render_with(
        scene,
        focus,
        View::of(scene, focus, aspect),
        color,
        width,
        height,
        cancel,
    )
}

/// ADR-0087: the whole model from a given side (`back`: toward the eye),
/// e.g. the front and the side of a motion contact sheet (step 7.4; until
/// then only the calibration pictures use it).
#[cfg_attr(not(test), allow(dead_code))]
pub fn render_from(
    scene: &GeometrySnapshot,
    focus: &Focus,
    back: [f32; 3],
    color: [u8; 3],
    width: u32,
    height: u32,
    cancel: &Cancellation,
) -> AssetResult<Shot> {
    let aspect = width.max(1) as f32 / height.max(1) as f32;
    let spot = focus.bounds.unwrap_or(scene.bounds);
    let extent = radius(&spot).max(1e-6) * 1.05;
    let view = View::toward(centre(&spot), extent, back, aspect);
    render_with(scene, focus, view, color, width, height, cancel)
}

fn render_with(
    scene: &GeometrySnapshot,
    focus: &Focus,
    view: View,
    color: [u8; 3],
    width: u32,
    height: u32,
    cancel: &Cancellation,
) -> AssetResult<Shot> {
    let (out_w, out_h) = (width.max(1) as usize, height.max(1) as usize);
    let aspect = out_w as f32 / out_h as f32;
    let (w, h) = (out_w * SUPER, out_h * SUPER);
    let mut raster = Raster {
        width: w,
        height: h,
        tan: (FOV * 0.5).tan(),
        aspect,
        color: (0..h)
            .flat_map(|y| {
                let t = y as f32 / h as f32;
                let c: [f32; 3] = std::array::from_fn(|i| TOP[i] + (BOTTOM[i] - TOP[i]) * t);
                std::iter::repeat_n(c.map(|v| srgb_to_linear(v / 255.)), w)
            })
            .collect(),
        depth: vec![0.; w * h],
        mask: vec![false; w * h],
    };
    // A soft headlight from over the camera's shoulder.
    let light = normalize(add(
        add(scale(view.forward, -1.), scale(view.up, 0.45)),
        scale(view.right, 0.3),
    ))
    .unwrap_or([0., 1., 0.]);
    let camera: Vec<V3> = scene.positions.iter().map(|&p| view.camera(p)).collect();
    let mut counter = 0u32;
    for draw in &scene.draws {
        let start = draw.index_start as usize;
        let end = (start + draw.index_count as usize).min(scene.indices.len());
        let base = draw.base_color;
        let tone: [f32; 3] = std::array::from_fn(|i| base[i] * 0.6 + 0.12);
        for face in scene.indices[start..end].as_chunks::<3>().0 {
            counter = counter.wrapping_add(1);
            cancel.check_every(counter)?;
            // Snapshot indices are already scene-wide.
            let v = [face[0], face[1], face[2]].map(|i| i as usize);
            if v.iter().any(|&i| i >= camera.len()) {
                debug_assert!(false, "snapshot index out of range");
                continue;
            }
            let c = v.map(|i| camera[i]);
            if c.iter().any(|p| p[2] < view.near) {
                continue;
            }
            let p = v.map(|i| scene.positions[i]);
            let Some(n) = normalize(cross(sub(p[1], p[0]), sub(p[2], p[0]))) else {
                continue;
            };
            let lit = 0.3 + 0.7 * dot(n, light).abs();
            raster.triangle(c, tone.map(|t| t * lit));
        }
    }
    let model = raster.depth.iter().filter(|z| **z > 0.).count() / (SUPER * SUPER);
    // The finding over everything.
    // In linear light, so the output shows the chosen colour.
    let mark = color.map(|c| srgb_to_linear(f32::from(c) / 255.));
    let line = 1.1 * SUPER as f32;
    let clip = |a: V3, b: V3| -> Option<(V3, V3)> {
        match (a[2] >= view.near, b[2] >= view.near) {
            (true, true) => Some((a, b)),
            (false, false) => None,
            (true, false) | (false, true) => {
                let t = (view.near - a[2]) / (b[2] - a[2]);
                let m = add(a, scale(sub(b, a), t));
                Some(if a[2] >= view.near { (a, m) } else { (m, b) })
            }
        }
    };
    for (k, [a, b]) in focus.segments.iter().enumerate() {
        cancel.check_every(k as u32)?;
        if let Some((a, b)) = clip(view.camera(*a), view.camera(*b)) {
            let (a, b) = (raster.screen(a), raster.screen(b));
            raster.segment(a, b, line, mark);
        }
    }
    let ring = [0.02, 0.02, 0.025];
    for (k, p) in focus.points.iter().enumerate() {
        cancel.check_every(k as u32)?;
        let c = view.camera(*p);
        if c[2] >= view.near {
            let at = raster.screen(c);
            raster.dot(at, 3.2 * SUPER as f32, ring);
            raster.dot(at, 2.2 * SUPER as f32, mark);
        }
    }
    let mut rgba = Vec::with_capacity(out_w * out_h * 4);
    let mut highlighted = 0;
    for y in 0..out_h {
        for x in 0..out_w {
            let mut sum = [0f32; 3];
            let mut marked = 0;
            for sy in 0..SUPER {
                for sx in 0..SUPER {
                    let i = (y * SUPER + sy) * w + x * SUPER + sx;
                    for (s, c) in sum.iter_mut().zip(raster.color[i]) {
                        *s += c;
                    }
                    marked += usize::from(raster.mask[i]);
                }
            }
            if marked * 2 >= SUPER * SUPER {
                highlighted += 1;
            }
            let n = (SUPER * SUPER) as f32;
            for s in sum {
                rgba.push((linear_to_srgb(s / n) * 255.).round() as u8);
            }
            rgba.push(255);
        }
    }
    Ok(Shot {
        width: out_w as u32,
        height: out_h as u32,
        rgba,
        highlighted,
        model,
    })
}

/// What a background picture needs: the document, its shown scene and the
/// finding (from the report of the same revision).
pub struct PictureInput {
    pub session: std::sync::Arc<ad_commands::Session>,
    pub scene: std::sync::Arc<GeometrySnapshot>,
    pub finding: ad_analysis::Finding,
    pub key: crate::scan::FindingKey,
    pub color: [u8; 3],
}
/// A finished picture and what it shows.
pub struct Picture {
    pub key: crate::scan::FindingKey,
    pub revision: u64,
    pub shot: Shot,
    pub millis: u128,
}
/// Card pictures, the size shown on a card's back.
pub const WIDTH: u32 = 480;
pub const HEIGHT: u32 = 360;
pub type Pictures = crate::worker::Worker<PictureInput, Picture>;
pub fn new_pictures() -> Pictures {
    crate::worker::Worker::new(
        |request: &crate::worker::Request<PictureInput>| {
            let started = std::time::Instant::now();
            let input = &request.input;
            let document = input.session.document();
            let focus = crate::finding_focus::build_on(
                document,
                &input.scene,
                &input.finding,
                &request.cancel,
            )?;
            let shot = render(
                &input.scene,
                &focus,
                input.color,
                WIDTH,
                HEIGHT,
                &request.cancel,
            )?;
            Ok(Picture {
                key: input.key,
                revision: document.revision(),
                shot,
                millis: started.elapsed().as_millis(),
            })
        },
        "Снимок прерван внутренней ошибкой",
    )
}

/// The picture on a card's back (owner 14.12): which finding the open back
/// shows this frame, and the picture ready for it.
#[derive(Default)]
pub struct CardPicture {
    pub want: Option<crate::scan::FindingKey>,
    /// «Сохранить снимок…» was pressed.
    pub save: bool,
    /// «Сохранить снимок…» last frame (UI tests).
    #[cfg(test)]
    pub save_rect: Option<egui::Rect>,
    pub shown: Option<(crate::scan::FindingKey, u64, egui::TextureHandle)>,
}

/// The picture as a PNG file's bytes.
pub fn png(shot: &Shot) -> Result<Vec<u8>, png::EncodingError> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, shot.width, shot.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&shot.rgba)?;
    }
    Ok(bytes)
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
            cancel: Cancellation::default(),
        })
        .unwrap()
    }

    /// Every finding of a model gets a picture: the model fills part of it,
    /// the finding's elements show in the chosen colour, and the camera
    /// stands outside the cut-away (the finding is beyond `near`).
    #[test]
    fn every_finding_gets_a_picture_with_its_elements_marked() {
        let c = Cancellation::default();
        for name in [
            "Geometry_Findings.glb",
            "Edge_Topology.glb",
            "Components_Checker.glb",
        ] {
            let asset = asset(name);
            let report = asset.diagnostics().as_ref().unwrap();
            assert!(!report.findings.is_empty(), "{name}");
            for finding in &report.findings {
                let focus = crate::finding_focus::build(&asset, finding, &c).unwrap();
                let shot = render(asset.snapshot(), &focus, [255, 0, 255], 160, 120, &c).unwrap();
                // AD_SNAPSHOT_DIR: keep the pictures to look at them.
                if let Ok(dir) = std::env::var("AD_SNAPSHOT_DIR") {
                    let file = format!("{dir}/{name}-{:?}.png", finding.code);
                    std::fs::write(file, png(&shot).unwrap()).unwrap();
                }
                assert_eq!(shot.rgba.len(), 160 * 120 * 4);
                // A part with surface shows; one made only of degenerate
                // triangles (on purpose in the fixtures) may not.
                let scene = asset.snapshot();
                let surface = scene
                    .draws
                    .iter()
                    .filter(|d| d.mesh == finding.mesh)
                    .any(|d| {
                        let start = d.index_start as usize;
                        scene.indices[start..start + d.index_count as usize]
                            .as_chunks::<3>()
                            .0
                            .iter()
                            .any(|f| {
                                let p = [f[0], f[1], f[2]].map(|i| scene.positions[i as usize]);
                                normalize(cross(sub(p[1], p[0]), sub(p[2], p[0]))).is_some()
                            })
                    });
                assert!(
                    shot.model > 0 || !surface,
                    "{name} {:?}: the part's surface is in the picture",
                    finding.code
                );
                assert!(
                    shot.highlighted > 0,
                    "{name} {:?}: the finding is marked",
                    finding.code
                );
                let magenta = shot
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[0] > 200 && p[1] < 60 && p[2] > 200)
                    .count();
                assert!(
                    magenta > 0,
                    "{name} {:?}: in the chosen colour",
                    finding.code
                );
                let view = View::of(asset.snapshot(), &focus, 160. / 120.);
                let spot = focus.bounds.unwrap();
                assert!(view.camera(centre(&spot))[2] > view.near);
            }
        }
    }

    /// Times the pictures of the findings of the file in `AD_SNAPSHOT_GLB`
    /// (release runs only); with `AD_SNAPSHOT_DIR` keeps the first twelve.
    #[test]
    fn pictures_of_a_given_file() {
        let Ok(path) = std::env::var("AD_SNAPSHOT_GLB") else {
            return;
        };
        let c = Cancellation::default();
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: path.into(),
            cancel: Cancellation::default(),
        })
        .unwrap();
        let report = asset.diagnostics().as_ref().unwrap();
        for (k, finding) in report.findings.iter().take(12).enumerate() {
            let started = std::time::Instant::now();
            let focus = crate::finding_focus::build(&asset, finding, &c).unwrap();
            let built = started.elapsed().as_millis();
            let shot = render(asset.snapshot(), &focus, [255, 60, 220], 480, 360, &c).unwrap();
            eprintln!(
                "picture {k} {:?} mesh={} focus_ms={built} ms={} model={} highlighted={}",
                finding.code,
                finding.mesh.0,
                started.elapsed().as_millis(),
                shot.model,
                shot.highlighted
            );
            if let Ok(dir) = std::env::var("AD_SNAPSHOT_DIR") {
                std::fs::write(format!("{dir}/real-{k:02}.png"), png(&shot).unwrap()).unwrap();
            }
        }
    }

    /// The picture is the same every time and encodes as a PNG of its size.
    #[test]
    fn the_picture_is_repeatable_and_encodes_as_png() {
        let c = Cancellation::default();
        let asset = asset("Geometry_Findings.glb");
        let finding = &asset.diagnostics().as_ref().unwrap().findings[0];
        let focus = crate::finding_focus::build(&asset, finding, &c).unwrap();
        let a = render(asset.snapshot(), &focus, [255, 200, 0], 96, 64, &c).unwrap();
        let b = render(asset.snapshot(), &focus, [255, 200, 0], 96, 64, &c).unwrap();
        assert_eq!(a.rgba, b.rgba);
        let bytes = png(&a).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let reader = decoder.read_info().unwrap();
        assert_eq!((reader.info().width, reader.info().height), (96, 64));
    }
}
