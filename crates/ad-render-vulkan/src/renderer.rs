use crate::frame::{FrameBinding, FrameData};
use crate::lighting::{ShadingMode, ViewLighting};
use crate::ui::{Overlay, UiFrame, ViewportRect};
use crate::{
    SurfaceSize,
    context::{Context, GpuResult},
    gpu::{Gpu, SurfaceTarget},
    swapchain::Swapchain,
};
use crate::{pipeline::Push, scene::GpuScene};
use ad_document::{DocumentId, GeometrySnapshot};
use ash::vk;
use std::sync::Arc;

#[path = "skinning.rs"]
pub(crate) mod skinning;

#[derive(Debug, PartialEq, Eq)]
pub enum FrameResult {
    Presented,
    Recreate,
    Suspended,
}

/// Injected failure point of `Renderer::stage_scene` for native smoke tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneFault {
    Upload,
    Wait,
}
impl std::str::FromStr for SceneFault {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "upload" => Ok(Self::Upload),
            "wait" => Ok(Self::Wait),
            _ => Err(format!("Unknown GPU fault stage: {value}")),
        }
    }
}

/// A fully uploaded scene after the idle wait. `activate` cannot fail: it
/// replaces the current scene and drops the old one, whose GPU use ended.
pub struct StagedScene<'a> {
    renderer: &'a mut Renderer,
    scene: GpuScene,
    vertices: usize,
    triangles: usize,
    stage_ms: u128,
}
impl StagedScene<'_> {
    pub fn tag(&self) -> (DocumentId, u64) {
        (self.scene.document_id, self.scene.revision)
    }
    pub fn activate(self) {
        let (document, revision) = self.tag();
        let bytes = self.scene.geometry_bytes();
        self.renderer.scene = Some(self.scene);
        eprintln!(
            "gpu_scene_published document={} revision={} vertices={} triangles={} stage_ms={} geometry_bytes={}",
            document.0, revision, self.vertices, self.triangles, self.stage_ms, bytes
        );
    }
}

/// Work-Tree view override of one draw: hidden, or tinted with an sRGB
/// colour at `TINT_ALPHA`. View only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawOverride {
    pub hidden: bool,
    pub tint: Option<[u8; 3]>,
}
/// Opacity of a Work-Tree colour mark.
pub const TINT_ALPHA: f32 = 0.45;
/// ADR-0041 drag preview: view-projection including the preview transform,
/// the eye and the lamp direction in the previewed model's frame.
pub type ModelPreview = ([[f32; 4]; 4], [f32; 3], [f32; 3]);
/// ADR-0068 Viewports: one Compare model in its own part of the window,
/// seen by its own camera, with its own floor.
#[derive(Clone, Copy, Debug)]
pub struct CompareViewport {
    pub rect: ViewportRect,
    pub document: DocumentId,
    pub view_projection: [[f32; 4]; 4],
    pub inverse_view_projection: [[f32; 4]; 4],
    pub eye: [f32; 3],
    pub grid: Option<crate::grid::GridSettings>,
    /// ADR-0084: the lamp's shadow of this model alone (None: no shadow).
    pub shadow: Option<crate::shadow::ViewportShadow>,
}
/// Shadow pass push constants: light matrix, then the scene's place.
#[repr(C)]
struct ShadowPush {
    light_view_projection: [[f32; 4]; 4],
    place: [f32; 4],
    turn: [f32; 4],
}
/// ADR-0068: where a scene is drawn (view only): turned by `yaw` about +Y,
/// scaled uniformly, then moved by `offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScenePlace {
    pub offset: [f32; 3],
    pub scale: f32,
    pub yaw: f32,
}
impl Default for ScenePlace {
    fn default() -> Self {
        Self {
            offset: [0.; 3],
            scale: 1.,
            yaw: 0.,
        }
    }
}
impl ScenePlace {
    fn is_valid(&self) -> bool {
        self.offset.iter().all(|v| v.is_finite())
            && self.scale.is_finite()
            && self.scale > 0.
            && self.yaw.is_finite()
    }
    /// Push values: (offset, scale) and (cos, sin) of the turn.
    fn push(&self) -> ([f32; 4], [f32; 4]) {
        let [x, y, z] = self.offset;
        (
            [x, y, z, self.scale],
            [self.yaw.cos(), self.yaw.sin(), 0., 0.],
        )
    }
    /// A point of the scene where it is drawn.
    pub fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        let (c, s) = (self.yaw.cos(), self.yaw.sin());
        let turned = [c * p[0] + s * p[2], p[1], -s * p[0] + c * p[2]];
        [0, 1, 2].map(|k| turned[k] * self.scale + self.offset[k])
    }
}
/// One in-flight frame for the lifecycle experiment. No asset/document ownership.
pub struct Renderer {
    /// ADR-0076 P9.1: vertical sync (FIFO) or MAILBOX when off.
    vsync: bool,
    swapchain: Option<Swapchain>,
    gpu: Arc<Gpu>,
    pool: vk::CommandPool,
    command: vk::CommandBuffer,
    acquired: vk::Semaphore,
    /// Render-finished semaphores, one per swapchain image index. They live
    /// as long as the renderer: a recreated swapchain reuses them instead of
    /// destroying and creating new ones, so a semaphore handle never changes
    /// meaning between swapchains (sync validation keys signals by handle).
    /// Each is unsignaled again when its present's fence has signaled.
    finished: Vec<vk::Semaphore>,
    submitted: vk::Fence,
    presented: vk::Fence,
    presentation_pending: bool,
    scene: Option<GpuScene>,
    /// ADR-0068 Multi Compare: the main scene may be hidden or placed, and
    /// more scenes are drawn with their own places.
    primary_hidden: bool,
    primary_place: ScenePlace,
    extras: Vec<(DocumentId, GpuScene, ScenePlace)>,
    /// Compare scenes not drawn now (hidden or solo of another model).
    hidden_extras: Vec<DocumentId>,
    /// ADR-0068: floor highlights under Compare models.
    glows: Vec<crate::grid::FloorGlow>,
    /// ADR-0068 Viewports (empty: one view of every scene).
    viewports: Vec<CompareViewport>,
    /// ADR-0066: frames whose vertices the skinning pass wrote.
    pub skin_frames: u64,
    scene_fault: Option<SceneFault>,
    overlay: Option<Overlay>,
    frame: Option<FrameBinding>,
    /// ADR-0044 lamp shadow map (created before the frame set that samples it).
    shadow_map: Option<crate::shadow::ShadowMap>,
    shadow: Option<crate::shadow::ShadowSettings>,
    shadow_frames: u64,
    /// ADR-0084: viewport tiles drawn in the last shadow pass.
    shadow_tiles: usize,
    view_projection: [[f32; 4]; 4],
    /// ADR-0040 floor grid; None hides it.
    grid: Option<crate::grid::GridSettings>,
    grid_frames: u64,
    /// ADR-0040 environment sky; None or a preset without colours draws none.
    sky: Option<crate::sky::SkySettings>,
    sky_frames: u64,
    /// ADR-0040 environment light (PBR only); None = off.
    environment_light: Option<crate::sky::EnvironmentLight>,
    environment_light_frames: u64,
    /// ADR-0041 drag preview: view-projection and eye used for the model only
    /// (floor and sky keep the camera's).
    model_preview: Option<ModelPreview>,
    /// ADR-0042 render channel and wireframe overlay.
    channel: crate::lighting::Channel,
    wireframe: bool,
    wire_frames: u64,
    /// ADR-0067 surface shading.
    surface: crate::lighting::SurfaceShading,
    /// Frames that drew glTF BLEND geometry.
    blend_frames: u64,
    /// ADR-0040 owner panorama; replaced only after waiting for idle.
    skybox: Option<crate::sky::Skybox>,
    panorama_frames: u64,
    /// ADR-0047: black environment the frame set points at without a
    /// panorama, and frames lit by the panorama (smoke evidence).
    environment_fallback: Option<crate::sky::Skybox>,
    ibl_frames: u64,
    /// Per-draw Work-Tree overrides (used when the length matches the scene).
    overrides: Vec<DrawOverride>,
    /// Point lamp: world position and reference distance.
    lamp_position: Option<[f32; 4]>,
    /// ADR-0048 object drag preview: matrix and the draws it moves.
    node_preview: Option<([[f32; 4]; 4], Vec<usize>)>,
    /// Object outline of this frame and frames that drew one.
    outline: crate::outline::OutlineSettings,
    outline_frames: u64,
    sample_textures: bool,
    sample_mr_maps: bool,
    sample_normal_maps: bool,
    sample_occlusion_maps: bool,
    sample_emission: bool,
    eye: [f32; 3],
    lighting: ViewLighting,
    pub frames: u64,
    pub mesh_frames: u64,
    pub pbr_frames: u64,
    pub mr_frames: u64,
    pub normal_frames: u64,
    pub occlusion_frames: u64,
    pub emission_frames: u64,
    pub recreations: u64,
}

impl Renderer {
    pub fn new(
        target: Arc<dyn SurfaceTarget>,
        size: SurfaceSize,
        validation: bool,
        card: &crate::presentation::CardChoice,
        vsync: bool,
    ) -> GpuResult<Self> {
        let gpu = Gpu::new(target, validation, card)?;
        let mut result = Self {
            vsync,
            swapchain: None,
            gpu,
            pool: vk::CommandPool::null(),
            command: vk::CommandBuffer::null(),
            acquired: vk::Semaphore::null(),
            finished: Vec::new(),
            submitted: vk::Fence::null(),
            presented: vk::Fence::null(),
            presentation_pending: false,
            scene: None,
            primary_hidden: false,
            primary_place: ScenePlace::default(),
            extras: Vec::new(),
            hidden_extras: Vec::new(),
            glows: Vec::new(),
            viewports: Vec::new(),
            skin_frames: 0,
            scene_fault: None,
            sample_textures: true,
            sample_mr_maps: true,
            sample_normal_maps: true,
            sample_occlusion_maps: true,
            sample_emission: true,
            eye: [0., 0., 4.],
            lighting: ViewLighting::default(),
            overlay: None,
            frame: None,
            shadow_map: None,
            shadow: None,
            shadow_frames: 0,
            shadow_tiles: 0,
            view_projection: [
                [1., 0., 0., 0.],
                [0., 1., 0., 0.],
                [0., 0., 1., 0.],
                [0., 0., 0., 1.],
            ],
            grid: None,
            grid_frames: 0,
            sky: None,
            sky_frames: 0,
            environment_light: None,
            environment_light_frames: 0,
            skybox: None,
            panorama_frames: 0,
            environment_fallback: None,
            ibl_frames: 0,
            overrides: Vec::new(),
            outline: Default::default(),
            outline_frames: 0,
            node_preview: None,
            lamp_position: None,
            model_preview: None,
            channel: crate::lighting::Channel::Lit,
            wireframe: false,
            wire_frames: 0,
            surface: crate::lighting::SurfaceShading::Smooth,
            blend_frames: 0,
            frames: 0,
            mesh_frames: 0,
            pbr_frames: 0,
            mr_frames: 0,
            normal_frames: 0,
            occlusion_frames: 0,
            emission_frames: 0,
            recreations: 0,
        };
        // SAFETY: Live device, valid queue family. Self owns every successful
        // allocation immediately, including cleanup on partial initialization.
        unsafe {
            let device = &result.gpu.device;
            result.pool = device.create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(result.gpu.family)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )?;
            result.command = device.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(result.pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )?[0];
            result.acquired = device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?;
            result.submitted = device.create_fence(
                &vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED),
                None,
            )?;
            result.presented = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
        }
        let shadow_map = crate::shadow::ShadowMap::new(result.gpu.clone())?;
        let fallback = crate::sky::Skybox::new(
            result.gpu.clone(),
            &crate::ibl::build(2, 1, vec![[0.; 3]; 2], 2)?,
        )?;
        result.frame = Some(FrameBinding::new(
            result.gpu.clone(),
            &shadow_map,
            &fallback,
        )?);
        result.environment_fallback = Some(fallback);
        result.shadow_map = Some(shadow_map);
        result.recreate(size)?;
        Ok(result)
    }

    pub fn context(&self) -> Arc<Context> {
        self.gpu.surface.context.clone()
    }

    /// Uploads and idles in one step: stage + activate.
    pub fn set_scene(&mut self, snapshot: &GeometrySnapshot) -> GpuResult<()> {
        self.stage_scene(snapshot)?.activate();
        Ok(())
    }
    /// Every fallible GPU step of a scene replacement (ADR-0031): candidate
    /// upload, then an idle wait so the current scene is no longer in use.
    /// The returned stage borrows the renderer mutably, so no frame can be
    /// submitted before `activate`. Dropping it frees only the candidate.
    pub fn stage_scene(&mut self, snapshot: &GeometrySnapshot) -> GpuResult<StagedScene<'_>> {
        let started = std::time::Instant::now();
        let fault = self.scene_fault.take();
        let candidate = GpuScene::new(self.gpu.clone(), snapshot)?;
        if fault == Some(SceneFault::Upload) {
            return Err("Injected GPU upload failure; current GPU scene preserved".into());
        }
        self.wait_idle()?;
        if fault == Some(SceneFault::Wait) {
            return Err("Injected GPU idle-wait failure; current GPU scene preserved".into());
        }
        Ok(StagedScene {
            renderer: self,
            scene: candidate,
            vertices: snapshot.positions.len(),
            triangles: snapshot.indices.len() / 3,
            stage_ms: started.elapsed().as_millis(),
        })
    }
    /// ADR-0068: no model shown (Compare with nothing loaded yet). Waits for
    /// the GPU first, so the dropped scene is no longer in use.
    pub fn clear_scene(&mut self) -> GpuResult<()> {
        if self.scene.is_some() {
            self.injected_wait()?;
            self.wait_idle()?;
            self.scene = None;
            eprintln!("gpu_scene_cleared");
        }
        Ok(())
    }
    /// ADR-0068: the scene of a document — the main one or a Compare scene.
    pub(crate) fn scene_of(&self, document: DocumentId) -> Option<&GpuScene> {
        self.scene
            .iter()
            .chain(self.extras.iter().map(|(_, scene, _)| scene))
            .find(|scene| scene.document_id == document)
    }
    pub(crate) fn scene_of_mut(&mut self, document: DocumentId) -> Option<&mut GpuScene> {
        self.scene
            .iter_mut()
            .chain(self.extras.iter_mut().map(|(_, scene, _)| scene))
            .find(|scene| scene.document_id == document)
    }
    /// ADR-0068: uploads one more scene (a Compare model), drawn at the
    /// origin until placed. The same document is never uploaded twice.
    pub fn add_extra_scene(&mut self, snapshot: &GeometrySnapshot) -> GpuResult<()> {
        if self
            .extras
            .iter()
            .any(|(id, _, _)| *id == snapshot.document_id)
        {
            return Ok(());
        }
        let scene = GpuScene::new(self.gpu.clone(), snapshot)?;
        eprintln!(
            "gpu_extra_scene_added document={} geometry_bytes={} scenes={}",
            snapshot.document_id.0,
            scene.geometry_bytes(),
            self.extras.len() + 1
        );
        self.extras
            .push((snapshot.document_id, scene, ScenePlace::default()));
        Ok(())
    }
    /// Drops one extra scene after the GPU stopped using it.
    pub fn remove_extra_scene(&mut self, document: DocumentId) -> GpuResult<()> {
        if let Some(index) = self.extras.iter().position(|(id, _, _)| *id == document) {
            self.wait_idle()?;
            self.extras.remove(index);
            eprintln!(
                "gpu_extra_scene_removed document={} scenes={}",
                document.0,
                self.extras.len()
            );
        }
        Ok(())
    }
    /// Drops every extra scene (leaving Compare).
    pub fn clear_extra_scenes(&mut self) -> GpuResult<()> {
        if !self.extras.is_empty() {
            self.injected_wait()?;
            self.wait_idle()?;
            self.extras.clear();
            eprintln!("gpu_extra_scenes_cleared");
        }
        Ok(())
    }
    pub fn has_extra_scene(&self, document: DocumentId) -> bool {
        self.extras.iter().any(|(id, _, _)| *id == document)
    }
    pub fn extra_scenes(&self) -> usize {
        self.extras.len()
    }
    /// R1: buffer bytes held now in (device-local, system) memory.
    pub fn buffer_memory_bytes() -> (u64, u64) {
        crate::resources::buffer_memory_bytes()
    }
    /// Geometry bytes of the extra scenes (smoke evidence).
    pub fn extra_geometry_bytes(&self) -> usize {
        self.extras.iter().map(|(_, s, _)| s.geometry_bytes()).sum()
    }
    /// Places of the main scene (None hides it) and of the extra scenes;
    /// an extra scene not listed is not drawn. Invalid places are ignored.
    pub fn set_scene_places(
        &mut self,
        primary: Option<ScenePlace>,
        extras: &[(DocumentId, ScenePlace)],
    ) {
        self.hidden_extras = self
            .extras
            .iter()
            .map(|(id, _, _)| *id)
            .filter(|id| extras.iter().all(|(listed, _)| listed != id))
            .collect();
        self.primary_hidden = primary.is_none();
        self.primary_place = primary.filter(ScenePlace::is_valid).unwrap_or_default();
        for (document, place) in extras {
            if let Some(entry) = self.extras.iter_mut().find(|(id, _, _)| id == document)
                && place.is_valid()
            {
                entry.2 = *place;
            }
        }
    }
    /// ADR-0068: highlights on the floor under Compare models (empty: none).
    pub fn set_floor_glows(&mut self, glows: Vec<crate::grid::FloorGlow>) {
        self.glows = glows
            .into_iter()
            .filter(|g| {
                g.center.iter().chain(&g.color).all(|v| v.is_finite())
                    && g.floor_y.is_finite()
                    && g.radius.is_finite()
                    && g.radius > 0.
            })
            .map(|g| crate::grid::FloorGlow {
                color: g.color.map(crate::sky::srgb_to_linear),
                ..g
            })
            .collect();
    }
    pub fn floor_glows(&self) -> usize {
        self.glows.len()
    }
    /// ADR-0068 Viewports: each model in its own rectangle with its own
    /// camera (at most ten; empty for the normal single view).
    pub fn set_compare_viewports(&mut self, viewports: Vec<CompareViewport>) {
        self.viewports = viewports
            .into_iter()
            .filter(|v| {
                v.rect.width > 0
                    && v.rect.height > 0
                    && v.view_projection.iter().flatten().all(|x| x.is_finite())
                    && v.inverse_view_projection
                        .iter()
                        .flatten()
                        .all(|x| x.is_finite())
                    && v.eye.iter().all(|x| x.is_finite())
            })
            .take(crate::frame::MAX_VIEWPORTS)
            .map(|v| CompareViewport {
                shadow: v.shadow.filter(crate::shadow::ViewportShadow::valid),
                ..v
            })
            .collect();
    }
    /// ADR-0084: each viewport's shadow and its tile of the map.
    fn viewport_shadows(&self) -> Vec<(usize, crate::shadow::ViewportShadow, crate::shadow::Tile)> {
        let count = self.viewports.len();
        self.viewports
            .iter()
            .enumerate()
            .filter_map(|(i, v)| Some((i, v.shadow?, crate::shadow::tile(i, count))))
            .collect()
    }
    pub fn compare_viewports(&self) -> usize {
        self.viewports.len()
    }
    /// Device-local memory of the GPU (largest device-local heap).
    pub fn device_local_bytes(&self) -> u64 {
        // SAFETY: plain property query on the live physical device.
        let memory = unsafe {
            self.gpu
                .surface
                .context
                .instance
                .get_physical_device_memory_properties(self.gpu.physical)
        };
        memory.memory_heaps[..memory.memory_heap_count as usize]
            .iter()
            .filter(|h| h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
            .map(|h| h.size)
            .max()
            .unwrap_or(0)
    }
    /// ADR-0071 (R10): an injected idle-wait failure also reaches the
    /// steps that drop scenes (clear the main or the Compare scenes), before
    /// anything is dropped. Consumed once, like a scene upload fault.
    fn injected_wait(&mut self) -> GpuResult<()> {
        if self.scene_fault == Some(SceneFault::Wait) {
            self.scene_fault = None;
            return Err("Injected GPU idle-wait failure; GPU scenes preserved".into());
        }
        Ok(())
    }
    /// Smoke/test seam: the next `stage_scene` (or, for `Wait`, the next
    /// scene drop) fails at the given step. One-shot; never set by product UI.
    pub fn inject_scene_fault(&mut self, fault: Option<SceneFault>) {
        self.scene_fault = fault;
    }
    pub fn scene_tag(&self) -> Option<(DocumentId, u64)> {
        self.scene
            .as_ref()
            .map(|scene| (scene.document_id, scene.revision))
    }
    /// ADR-0040: show the floor grid at `grid`, or hide it with None.
    pub fn set_grid(&mut self, grid: Option<crate::grid::GridSettings>) {
        self.grid = grid.filter(|g| {
            [g.floor_y, g.center[0], g.center[1], g.extent, g.spacing]
                .iter()
                .all(|v| v.is_finite())
                && g.extent > 0.
                && g.spacing > 0.
        });
    }
    /// ADR-0040: environment sky for the next frames (view only).
    pub fn set_sky(&mut self, sky: Option<crate::sky::SkySettings>) {
        self.sky = sky.filter(|s| {
            s.inverse_view_projection
                .iter()
                .flatten()
                .all(|v| v.is_finite())
        });
    }
    /// ADR-0040: environment light for PBR shading; lamps stay unchanged.
    pub fn set_environment_light(&mut self, light: Option<crate::sky::EnvironmentLight>) {
        self.environment_light = light.filter(|l| l.valid() && l.strength > 0.);
    }
    /// Presented PBR frames lit by the environment (smoke evidence).
    pub fn environment_light_frames(&self) -> u64 {
        self.environment_light_frames
    }
    /// ADR-0040/0047: uploads the owner's panorama with its lighting data (or
    /// removes it with None). Waits for idle first and points the frame set at
    /// the black fallback before the old panorama goes; on failure the preset
    /// sky is drawn and nothing is lit by a panorama.
    pub fn set_environment_map(
        &mut self,
        map: Option<&crate::ibl::EnvironmentMap>,
    ) -> GpuResult<()> {
        self.wait_idle()?;
        let frame = self.frame.as_ref().expect("Frame binding initialized");
        let fallback = self
            .environment_fallback
            .as_ref()
            .expect("Environment fallback initialized");
        // SAFETY: waited for idle; the fallback outlives every frame.
        unsafe { frame.bind_environment(fallback) };
        self.skybox = None;
        if let Some(map) = map {
            let skybox = crate::sky::Skybox::new(self.gpu.clone(), map)?;
            // SAFETY: still idle; the skybox is kept until the next replacement,
            // which rebinds the fallback first.
            unsafe { frame.bind_environment(&skybox) };
            self.skybox = Some(skybox);
        }
        Ok(())
    }
    /// Point lamp at `position` with light equal to the sun-like lamp at
    /// `reference` distance; None shines along the lamp direction.
    pub fn set_lamp_position(&mut self, lamp: Option<([f32; 3], f32)>) {
        self.lamp_position = lamp
            .filter(|(p, r)| p.iter().all(|v| v.is_finite()) && r.is_finite() && *r > 0.)
            .map(|([x, y, z], r)| [x, y, z, r]);
    }
    /// ADR-0048: while an object is dragged, move these draws by `matrix`.
    pub fn set_node_preview(&mut self, preview: Option<([[f32; 4]; 4], Vec<usize>)>) {
        self.node_preview = preview.filter(|(m, _)| m.iter().flatten().all(|v| v.is_finite()));
    }
    /// Selected (solid) and hovered (dashed) draws to outline.
    pub fn set_outline(&mut self, outline: crate::outline::OutlineSettings) {
        self.outline = outline;
    }
    /// Frames with an outline recorded (smoke evidence).
    pub fn outline_frames(&self) -> u64 {
        self.outline_frames
    }
    /// Work-Tree: hidden and tinted draws, one entry per scene draw (an
    /// empty or mismatched list draws everything as it is).
    pub fn set_draw_overrides(&mut self, overrides: Vec<DrawOverride>) {
        self.overrides = overrides;
    }
    fn draw_override(&self, index: usize, draws: usize) -> DrawOverride {
        if self.overrides.len() == draws {
            self.overrides[index]
        } else {
            DrawOverride::default()
        }
    }
    /// Largest 2D image side the GPU accepts (SkyBox quality limit).
    pub fn max_image_side(&self) -> u32 {
        // SAFETY: plain property query on the live physical device.
        unsafe {
            self.gpu
                .surface
                .context
                .instance
                .get_physical_device_properties(self.gpu.physical)
                .limits
                .max_image_dimension2_d
        }
    }
    /// ADR-0047: the shown panorama lights PBR shading when the environment
    /// light is on: (panorama, yaw, strength).
    fn active_ibl(&self) -> Option<(&crate::sky::Skybox, f32, f32)> {
        let light = self.environment_light?;
        let yaw = self.sky.and_then(|sky| sky.panorama)?;
        let skybox = self.skybox.as_ref()?;
        (self.lighting.mode == ShadingMode::DirectPbr).then_some((skybox, yaw, light.strength))
    }
    /// Frames lit by the panorama (smoke evidence).
    pub fn ibl_frames(&self) -> u64 {
        self.ibl_frames
    }
    /// ADR-0041: while the model gizmo is dragged, draw the model with this
    /// view-projection, eye and lamp direction (already including the preview
    /// move, turn and scale, so the light stays put while the model turns).
    pub fn set_model_preview(&mut self, preview: Option<ModelPreview>) {
        self.model_preview = preview.filter(|(m, e, l)| {
            m.iter()
                .flatten()
                .chain(e.iter())
                .chain(l.iter())
                .all(|v| v.is_finite())
        });
    }
    /// ADR-0042: show a data channel instead of lit shading.
    pub fn set_channel(&mut self, channel: crate::lighting::Channel) {
        self.channel = channel;
    }
    /// ADR-0042: draw triangle edges over the model (when the GPU supports it).
    pub fn set_wireframe(&mut self, on: bool) {
        self.wireframe = on;
    }
    /// ADR-0067: Smooth, Flat or Hybrid surface shading.
    pub fn set_surface_shading(&mut self, surface: crate::lighting::SurfaceShading) {
        self.surface = surface;
    }
    pub fn wireframe_supported(&self) -> bool {
        self.gpu.wireframe
    }
    /// Frames with the wireframe overlay recorded (smoke evidence).
    pub fn blend_frames(&self) -> u64 {
        self.blend_frames
    }
    pub fn wire_frames(&self) -> u64 {
        self.wire_frames
    }
    /// Shadows act only with a lit lamp.
    fn active_shadow(&self) -> Option<crate::shadow::ShadowSettings> {
        self.shadow.filter(|_| self.lighting.enabled)
    }
    /// ADR-0044: lamp shadows for the next frames; None turns them off.
    pub fn set_shadow(&mut self, shadow: Option<crate::shadow::ShadowSettings>) {
        self.shadow = shadow.filter(crate::shadow::ShadowSettings::valid);
    }
    /// Frames with a recorded shadow pass (smoke evidence).
    pub fn shadow_frames(&self) -> u64 {
        self.shadow_frames
    }
    /// ADR-0084: «Вьюпорты» tiles of the last shadow pass (smoke evidence).
    pub fn shadow_tiles(&self) -> usize {
        self.shadow_tiles
    }
    pub fn has_skybox(&self) -> bool {
        self.skybox.is_some()
    }
    /// Frames in which the panorama was recorded (smoke evidence).
    pub fn panorama_frames(&self) -> u64 {
        self.panorama_frames
    }
    /// Frames in which the sky was recorded (smoke evidence).
    pub fn sky_frames(&self) -> u64 {
        self.sky_frames
    }
    /// Frames in which the floor grid was recorded (smoke evidence).
    pub fn grid_frames(&self) -> u64 {
        self.grid_frames
    }
    pub fn set_camera(&mut self, matrix: [[f32; 4]; 4], eye: [f32; 3]) -> GpuResult<()> {
        if matrix
            .iter()
            .flatten()
            .chain(eye.iter())
            .any(|v| !v.is_finite())
        {
            return Err("Nonfinite camera matrix/eye refused".into());
        }
        self.view_projection = matrix;
        self.eye = eye;
        Ok(())
    }
    pub fn set_lighting(&mut self, lighting: ViewLighting) -> GpuResult<()> {
        if !lighting.valid() {
            return Err("Invalid view lighting settings refused".into());
        }
        self.lighting = lighting;
        Ok(())
    }
    pub fn set_textures_enabled(&mut self, enabled: bool) {
        self.sample_textures = enabled;
    }
    pub fn set_mr_maps_enabled(&mut self, enabled: bool) {
        self.sample_mr_maps = enabled;
    }
    pub fn set_normal_maps_enabled(&mut self, enabled: bool) {
        self.sample_normal_maps = enabled;
    }
    pub fn set_occlusion_maps_enabled(&mut self, enabled: bool) {
        self.sample_occlusion_maps = enabled;
    }
    pub fn set_emission_enabled(&mut self, enabled: bool) {
        self.sample_emission = enabled;
    }

    fn wait_idle(&mut self) -> GpuResult<()> {
        // SAFETY: Fence is reset only immediately before a submitted presentation;
        // maintenance1 fences cover presentation payload lifetimes as well as GPU work.
        unsafe {
            if self.presentation_pending {
                self.gpu
                    .device
                    .wait_for_fences(&[self.presented], true, u64::MAX)?;
                self.gpu.device.reset_fences(&[self.presented])?;
                self.presentation_pending = false;
            }
            self.gpu.device.device_wait_idle()?;
        }
        Ok(())
    }

    /// ADR-0076 P9.1: the opened card and every card that can show the
    /// window.
    pub fn card(&self) -> &str {
        &self.gpu.name
    }
    pub fn cards(&self) -> &[String] {
        &self.gpu.cards
    }
    pub fn vsync(&self) -> bool {
        self.vsync
    }
    /// ADR-0076 P9.1: switch vertical sync; the swapchain is made again at
    /// `size` (nothing else changes).
    pub fn set_vsync(&mut self, on: bool, size: SurfaceSize) -> GpuResult<()> {
        if on == self.vsync {
            return Ok(());
        }
        self.vsync = on;
        self.recreate(size)
    }

    pub fn recreate(&mut self, size: SurfaceSize) -> GpuResult<()> {
        self.wait_idle()?;
        self.swapchain = None;
        if size.drawable() {
            self.swapchain = Swapchain::new(self.gpu.clone(), size, self.vsync)?;
            let images = self.swapchain.as_ref().map_or(0, |c| c.framebuffers.len());
            while self.finished.len() < images {
                // SAFETY: live device; the renderer owns the semaphore until Drop.
                let semaphore = unsafe {
                    self.gpu
                        .device
                        .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?
                };
                self.finished.push(semaphore);
            }
            if let (Some(overlay), Some(chain)) = (&self.overlay, &self.swapchain)
                && overlay.format != chain.format
            {
                return Err(
                    "Surface format changed; restart the viewer to rebuild UI color resources"
                        .into(),
                );
            }
        }
        self.recreations += 1;
        Ok(())
    }

    pub fn draw(&mut self) -> GpuResult<FrameResult> {
        self.draw_frame(None)
    }
    pub fn draw_ui(&mut self, frame: &mut UiFrame) -> GpuResult<FrameResult> {
        self.draw_frame(Some(frame))
    }
    pub fn drawable(&self) -> bool {
        self.swapchain.is_some()
    }

    fn draw_frame(&mut self, mut ui: Option<&mut UiFrame>) -> GpuResult<FrameResult> {
        let Some(chain) = self.swapchain.as_ref() else {
            return Ok(FrameResult::Suspended);
        };
        // SAFETY: One in-flight command buffer. Submit and presentation fences
        // are waited before reuse; image-specific semaphores cover image acquire.
        // Render pass transitions discard old color then finish in PRESENT layout.
        unsafe {
            let device = &self.gpu.device;
            device.wait_for_fences(&[self.submitted], true, u64::MAX)?;
            if self.presentation_pending {
                device.wait_for_fences(&[self.presented], true, u64::MAX)?;
                device.reset_fences(&[self.presented])?;
                self.presentation_pending = false;
            }
            if let Some(frame) = ui.as_deref_mut() {
                // No frame-data writes happen from the UI or camera setters.
                if self.overlay.is_none() {
                    self.overlay = Some(Overlay::new(
                        self.gpu.clone(),
                        chain.pass,
                        chain.format,
                        !chain.encode_srgb,
                    )?);
                }
                self.overlay
                    .as_mut()
                    .expect("UI painter initialized")
                    .update(frame, self.pool)?;
            }
            // ADR-0047: the panorama replaces the hemisphere approximation.
            let ibl = self.active_ibl().map(|(skybox, yaw, strength)| {
                let mut sh = [[0.; 4]; 9];
                for (row, c) in sh.iter_mut().zip(skybox.sh) {
                    *row = [c[0], c[1], c[2], 0.];
                }
                ([strength, skybox.max_lod, yaw, 1.], sh)
            });
            let sky_light = crate::sky::EnvironmentLight::frame_colors(
                self.environment_light.filter(|_| ibl.is_none()),
            );
            self.frame
                .as_ref()
                .expect("Frame binding initialized")
                .update(&FrameData {
                    view_projection: self.model_preview.map_or(self.view_projection, |p| p.0),
                    eye_exposure: [
                        self.model_preview.map_or(self.eye, |p| p.1)[0],
                        self.model_preview.map_or(self.eye, |p| p.1)[1],
                        self.model_preview.map_or(self.eye, |p| p.1)[2],
                        self.lighting.exposure_ev,
                    ],
                    lighting: [
                        self.lighting.key,
                        self.lighting.fill,
                        self.channel.index(),
                        self.surface.index(),
                    ],
                    sky_zenith: sky_light[0],
                    sky_horizon: sky_light[1],
                    sky_ground: sky_light[2],
                    light_direction: {
                        let d = self.model_preview.map_or(self.lighting.direction, |p| p.2);
                        [d[0], d[1], d[2], 0.]
                    },
                    light_view_projection: self
                        .active_shadow()
                        .map_or([[0.; 4]; 4], |s| s.light_view_projection),
                    shadow: self.active_shadow().map_or([0.; 4], |s| {
                        [
                            s.strength,
                            s.bias,
                            1. / crate::shadow::SIZE as f32,
                            s.normal_offset,
                        ]
                    }),
                    ibl: ibl.map_or([0.; 4], |i| i.0),
                    sh: ibl.map_or([[0.; 4]; 9], |i| i.1),
                    node_preview: self.node_preview.as_ref().map_or(
                        [
                            [1., 0., 0., 0.],
                            [0., 1., 0., 0.],
                            [0., 0., 1., 0.],
                            [0., 0., 0., 1.],
                        ],
                        |p| p.0,
                    ),
                    light_position: self.lamp_position.unwrap_or([0.; 4]),
                    viewport_view_projection: std::array::from_fn(|i| {
                        self.viewports
                            .get(i)
                            .map_or([[0.; 4]; 4], |v| v.view_projection)
                    }),
                    viewport_eye: std::array::from_fn(|i| {
                        self.viewports
                            .get(i)
                            .map_or([0.; 4], |v| [v.eye[0], v.eye[1], v.eye[2], 1.])
                    }),
                    light_color: if self.lighting.enabled {
                        let [r, g, b] = self.lighting.color.map(crate::sky::srgb_to_linear);
                        [r, g, b, 1.]
                    } else {
                        [0., 0., 0., 0.]
                    },
                    viewport_light: {
                        let mut light = [[[0.; 4]; 4]; crate::frame::MAX_VIEWPORTS];
                        for (i, shadow, _) in self.viewport_shadows() {
                            light[i] = shadow.light_view_projection;
                        }
                        light
                    },
                    viewport_shadow: {
                        let mut tiles = [[0.; 4]; crate::frame::MAX_VIEWPORTS];
                        for (i, shadow, tile) in self.viewport_shadows() {
                            let [x, y, side] = tile.uv();
                            tiles[i] = [x, y, side, shadow.normal_offset];
                        }
                        tiles
                    },
                })?;
            let (image, suboptimal) = match chain.loader.acquire_next_image(
                chain.handle,
                u64::MAX,
                self.acquired,
                vk::Fence::null(),
            ) {
                Ok(result) => result,
                Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => return Ok(FrameResult::Recreate),
                Err(error) => return Err(error.into()),
            };
            device.reset_command_buffer(self.command, vk::CommandBufferResetFlags::empty())?;
            device.begin_command_buffer(
                self.command,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
            // ADR-0066: a waiting GPU pose is skinned before any pass reads
            // the vertices (the previous frame retired above).
            // ADR-0068: and every Compare scene with a waiting pose.
            let mut skinned = false;
            for scene in self
                .scene
                .iter_mut()
                .chain(self.extras.iter_mut().map(|(_, scene, _)| scene))
            {
                if let Some(skin) = scene.skin.as_mut() {
                    skinned |= skin.record(self.command)?;
                }
            }
            if skinned {
                self.skin_frames += 1;
            }
            // ADR-0044: the lamp's depth map before the main pass.
            // ADR-0068: every drawn scene, each with its place.
            let mut drawn: Vec<(&GpuScene, ScenePlace, bool)> = Vec::new();
            if !self.primary_hidden
                && let Some(scene) = self.scene.as_ref()
            {
                drawn.push((scene, self.primary_place, true));
            }
            for (id, scene, place) in &self.extras {
                if !self.hidden_extras.contains(id) {
                    drawn.push((scene, *place, false));
                }
            }
            // ADR-0084: the whole map for the single view; in «Вьюпорты»
            // a tile per model, holding only that model, from its own fit.
            let casts: Vec<(crate::shadow::Tile, [[f32; 4]; 4], Option<DocumentId>)> =
                match self.active_shadow() {
                    None => Vec::new(),
                    Some(shadow) if self.viewports.is_empty() => {
                        vec![(
                            crate::shadow::Tile::WHOLE,
                            shadow.light_view_projection,
                            None,
                        )]
                    }
                    Some(_) => self
                        .viewport_shadows()
                        .into_iter()
                        .map(|(i, shadow, tile)| {
                            (
                                tile,
                                shadow.light_view_projection,
                                Some(self.viewports[i].document),
                            )
                        })
                        .collect(),
                };
            if let (Some(map), false, false) =
                (self.shadow_map.as_ref(), drawn.is_empty(), casts.is_empty())
            {
                map.begin(self.command);
                device.cmd_bind_pipeline(
                    self.command,
                    vk::PipelineBindPoint::GRAPHICS,
                    map.pipeline,
                );
                for (tile, light_view_projection, only) in &casts {
                    map.set_tile(self.command, *tile);
                    for (scene, place, primary) in &drawn {
                        if only.is_some_and(|d| scene.document_id != d) {
                            continue;
                        }
                        let (place_push, turn_push) = place.push();
                        let push = ShadowPush {
                            light_view_projection: *light_view_projection,
                            place: place_push,
                            turn: turn_push,
                        };
                        let bytes = std::slice::from_raw_parts(
                            (&push as *const ShadowPush).cast::<u8>(),
                            std::mem::size_of::<ShadowPush>(),
                        );
                        device.cmd_push_constants(
                            self.command,
                            map.layout,
                            vk::ShaderStageFlags::VERTEX,
                            0,
                            bytes,
                        );
                        device.cmd_bind_vertex_buffers(
                            self.command,
                            0,
                            &[scene.vertices.handle],
                            &[0],
                        );
                        device.cmd_bind_index_buffer(
                            self.command,
                            scene.indices.handle,
                            0,
                            vk::IndexType::UINT32,
                        );
                        for (index, draw) in scene.draws.iter().enumerate() {
                            if *primary && self.draw_override(index, scene.draws.len()).hidden {
                                continue;
                            }
                            device.cmd_draw_indexed(
                                self.command,
                                draw.index_count,
                                1,
                                draw.index_start,
                                0,
                                0,
                            );
                        }
                    }
                }
                device.cmd_end_render_pass(self.command);
                self.shadow_frames += 1;
            }
            self.shadow_tiles = if self.viewports.is_empty() {
                0
            } else {
                casts.len()
            };
            let scene_rect = if let Some(frame) = ui.as_deref() {
                frame.scene.and_then(|r| {
                    r.clipped(&SurfaceSize {
                        width: chain.extent.width,
                        height: chain.extent.height,
                    })
                })
            } else {
                Some(ViewportRect {
                    x: 0,
                    y: 0,
                    width: chain.extent.width,
                    height: chain.extent.height,
                })
            };
            // Object outline: the selected/hovered draws into the mask image.
            let outline_on = !self.outline.is_empty()
                && self.scene.is_some()
                && !self.primary_hidden
                && scene_rect.is_some();
            if let (true, Some(target), Some(scene), Some(rect)) = (
                outline_on,
                chain.outline.as_ref(),
                self.scene.as_ref(),
                scene_rect,
            ) {
                target.begin(self.command);
                device.cmd_bind_pipeline(
                    self.command,
                    vk::PipelineBindPoint::GRAPHICS,
                    target.mask_pipeline,
                );
                device.cmd_set_viewport(
                    self.command,
                    0,
                    &[vk::Viewport {
                        x: rect.x as f32,
                        y: rect.y as f32,
                        width: rect.width as f32,
                        height: rect.height as f32,
                        min_depth: 0.0,
                        max_depth: 1.0,
                    }],
                );
                device.cmd_set_scissor(
                    self.command,
                    0,
                    &[vk::Rect2D {
                        offset: vk::Offset2D {
                            x: rect.x as i32,
                            y: rect.y as i32,
                        },
                        extent: vk::Extent2D {
                            width: rect.width,
                            height: rect.height,
                        },
                    }],
                );
                device.cmd_bind_vertex_buffers(self.command, 0, &[scene.vertices.handle], &[0]);
                device.cmd_bind_index_buffer(
                    self.command,
                    scene.indices.handle,
                    0,
                    vk::IndexType::UINT32,
                );
                let view_projection = self.model_preview.map_or(self.view_projection, |p| p.0);
                for (draws, value) in [
                    (&self.outline.selected, [1., 0., 0., 1.]),
                    (&self.outline.hovered, [0., 1., 0., 1.]),
                ] {
                    let push = crate::outline::MaskPush {
                        view_projection,
                        value,
                    };
                    let bytes = std::slice::from_raw_parts(
                        (&push as *const crate::outline::MaskPush).cast::<u8>(),
                        std::mem::size_of::<crate::outline::MaskPush>(),
                    );
                    device.cmd_push_constants(
                        self.command,
                        target.mask_layout,
                        vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                        0,
                        bytes,
                    );
                    for &index in draws.iter() {
                        let Some(draw) = scene.draws.get(index) else {
                            continue;
                        };
                        if self.draw_override(index, scene.draws.len()).hidden {
                            continue;
                        }
                        device.cmd_draw_indexed(
                            self.command,
                            draw.index_count,
                            1,
                            draw.index_start,
                            0,
                            0,
                        );
                    }
                }
                device.cmd_end_render_pass(self.command);
            }
            let area = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent: chain.extent,
            };
            let clear = [
                vk::ClearValue {
                    color: vk::ClearColorValue {
                        float32: [0.018, 0.022, 0.03, 1.0],
                    },
                },
                vk::ClearValue {
                    // Reversed-Z: 0 is the far end (see crate::REVERSED_Z).
                    depth_stencil: vk::ClearDepthStencilValue {
                        depth: 0.0,
                        stencil: 0,
                    },
                },
            ];
            device.cmd_begin_render_pass(
                self.command,
                &vk::RenderPassBeginInfo::default()
                    .render_pass(chain.pass)
                    .framebuffer(chain.framebuffers[image as usize])
                    .render_area(area)
                    .clear_values(&clear),
                vk::SubpassContents::INLINE,
            );
            // ADR-0068: the views of this frame — the whole scene rectangle,
            // or one Compare viewport per model (index, rect, floor matrix,
            // sky, only this document, floor).
            let surface = SurfaceSize {
                width: chain.extent.width,
                height: chain.extent.height,
            };
            #[allow(clippy::type_complexity)]
            let views: Vec<(
                f32,
                ViewportRect,
                [[f32; 4]; 4],
                Option<crate::sky::SkySettings>,
                Option<DocumentId>,
                Option<crate::grid::GridSettings>,
            )> = if self.viewports.is_empty() {
                scene_rect
                    .map(|rect| (0., rect, self.view_projection, self.sky, None, self.grid))
                    .into_iter()
                    .collect()
            } else {
                self.viewports
                    .iter()
                    .enumerate()
                    .filter_map(|(i, v)| {
                        let rect = v.rect.clipped(&surface)?;
                        // The panorama stays off in the small viewports.
                        let sky = self.sky.map(|s| crate::sky::SkySettings {
                            inverse_view_projection: v.inverse_view_projection,
                            panorama: None,
                            ..s
                        });
                        Some((
                            (i + 1) as f32,
                            rect,
                            v.view_projection,
                            sky,
                            Some(v.document),
                            v.grid,
                        ))
                    })
                    .collect()
            };
            if !drawn.is_empty() && !views.is_empty() {
                let pipeline = chain
                    .pipeline
                    .as_ref()
                    .expect("Renderable swapchain owns mesh pipeline");
                for &(view_index, rect, view_matrix, view_sky, only, view_grid) in &views {
                    let in_view = |s: usize| only.is_none_or(|d| drawn[s].0.document_id == d);
                    device.cmd_bind_pipeline(
                        self.command,
                        vk::PipelineBindPoint::GRAPHICS,
                        pipeline.handle,
                    );
                    device.cmd_set_viewport(
                        self.command,
                        0,
                        &[vk::Viewport {
                            x: rect.x as f32,
                            y: rect.y as f32,
                            width: rect.width as f32,
                            height: rect.height as f32,
                            min_depth: 0.0,
                            max_depth: 1.0,
                        }],
                    );
                    device.cmd_set_scissor(
                        self.command,
                        0,
                        &[vk::Rect2D {
                            offset: vk::Offset2D {
                                x: rect.x as i32,
                                y: rect.y as i32,
                            },
                            extent: vk::Extent2D {
                                width: rect.width,
                                height: rect.height,
                            },
                        }],
                    );
                    // ADR-0040: sky behind everything, then the mesh pipeline again.
                    let panorama = view_sky.and_then(|sky| sky.panorama.map(|yaw| (sky, yaw)));
                    if let (Some((settings, yaw)), Some(skybox), Some(sky)) =
                        (panorama, self.skybox.as_ref(), chain.sky_panorama.as_ref())
                    {
                        let push = crate::sky::SkyPush::panorama(
                            settings,
                            yaw,
                            !chain.encode_srgb,
                            skybox.hdr,
                            self.lighting.exposure_ev,
                        );
                        device.cmd_bind_pipeline(
                            self.command,
                            vk::PipelineBindPoint::GRAPHICS,
                            sky.handle,
                        );
                        device.cmd_bind_descriptor_sets(
                            self.command,
                            vk::PipelineBindPoint::GRAPHICS,
                            sky.layout,
                            0,
                            &[skybox.set],
                            &[],
                        );
                        let bytes = std::slice::from_raw_parts(
                            (&push as *const crate::sky::SkyPush).cast::<u8>(),
                            std::mem::size_of::<crate::sky::SkyPush>(),
                        );
                        device.cmd_push_constants(
                            self.command,
                            sky.layout,
                            vk::ShaderStageFlags::FRAGMENT,
                            0,
                            bytes,
                        );
                        device.cmd_draw(self.command, 3, 1, 0, 0);
                        self.panorama_frames += 1;
                        device.cmd_bind_pipeline(
                            self.command,
                            vk::PipelineBindPoint::GRAPHICS,
                            pipeline.handle,
                        );
                    } else if let (Some(push), Some(sky)) = (
                        view_sky.and_then(|sky| crate::sky::SkyPush::new(sky, !chain.encode_srgb)),
                        chain.sky.as_ref(),
                    ) {
                        device.cmd_bind_pipeline(
                            self.command,
                            vk::PipelineBindPoint::GRAPHICS,
                            sky.handle,
                        );
                        let bytes = std::slice::from_raw_parts(
                            (&push as *const crate::sky::SkyPush).cast::<u8>(),
                            std::mem::size_of::<crate::sky::SkyPush>(),
                        );
                        device.cmd_push_constants(
                            self.command,
                            sky.layout,
                            vk::ShaderStageFlags::FRAGMENT,
                            0,
                            bytes,
                        );
                        device.cmd_draw(self.command, 3, 1, 0, 0);
                        self.sky_frames += 1;
                        device.cmd_bind_pipeline(
                            self.command,
                            vk::PipelineBindPoint::GRAPHICS,
                            pipeline.handle,
                        );
                    }
                    // A data channel samples every material map, like PBR does.
                    let shading = if self.channel == crate::lighting::Channel::Lit {
                        self.lighting
                    } else {
                        crate::lighting::ViewLighting {
                            mode: ShadingMode::DirectPbr,
                            ..self.lighting
                        }
                    };
                    let wire = self.wireframe && pipeline.wire != vk::Pipeline::null();
                    // glTF BLEND draws come last, after the floor, back to front
                    // (by the distance of their centres to the eye); they test
                    // depth but do not write it.
                    // ADR-0068: (scene, draw) pairs; blended draws of all scenes
                    // are sorted together, at their placed centres.
                    let eye = self.model_preview.map_or(self.eye, |p| p.1);
                    let mut blended: Vec<(usize, usize)> = drawn
                        .iter()
                        .enumerate()
                        .filter(|&(s, _)| in_view(s))
                        .flat_map(|(s, (scene, _, _))| {
                            (0..scene.draws.len())
                                .filter(|&i| scene.draws[i].blend)
                                .map(move |i| (s, i))
                        })
                        .collect();
                    blended.sort_by(|&(sa, a), &(sb, b)| {
                        let d = |s: usize, i: usize| {
                            let (scene, place, _) = &drawn[s];
                            let c = place.apply(scene.draws[i].centre);
                            (0..3)
                                .map(|k| (c[k] - eye[k]) * (c[k] - eye[k]))
                                .sum::<f32>()
                        };
                        d(sb, b).total_cmp(&d(sa, a))
                    });
                    // Passes: 0 opaque fill, 1 wireframe, 2 floor grid, 3 blended.
                    let mut passes = vec![0usize];
                    if wire {
                        passes.push(1);
                    }
                    passes.push(2);
                    if !blended.is_empty() && pipeline.blend != vk::Pipeline::null() {
                        passes.push(3);
                    }
                    for pass in passes {
                        if pass == 2 {
                            // ADR-0040: floor grid after the model, depth-tested only.
                            if let (Some(grid), Some(pipeline)) = (view_grid, chain.grid.as_ref()) {
                                let mut push = crate::grid::GridPush::new(view_matrix, grid);
                                // ADR-0084: the floor reads its viewport's shadow tile.
                                push.color_a[3] = view_index;
                                device.cmd_bind_pipeline(
                                    self.command,
                                    vk::PipelineBindPoint::GRAPHICS,
                                    pipeline.handle,
                                );
                                let bytes = std::slice::from_raw_parts(
                                    (&push as *const crate::grid::GridPush).cast::<u8>(),
                                    std::mem::size_of::<crate::grid::GridPush>(),
                                );
                                device.cmd_push_constants(
                                    self.command,
                                    pipeline.layout,
                                    vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                                    0,
                                    bytes,
                                );
                                device.cmd_bind_descriptor_sets(
                                    self.command,
                                    vk::PipelineBindPoint::GRAPHICS,
                                    pipeline.layout,
                                    0,
                                    &[self.frame.as_ref().expect("Frame binding initialized").set],
                                    &[],
                                );
                                device.cmd_draw(self.command, 6, 1, 0, 0);
                                self.grid_frames += 1;
                            }
                            // ADR-0068: highlights after the floor, under the
                            // models (depth-tested, a hair above the floor).
                            if let Some(pipeline) = chain.grid.as_ref() {
                                let glows: Vec<_> = self
                                    .glows
                                    .iter()
                                    .filter(|g| only.is_none_or(|d| g.document == d))
                                    .collect();
                                if !glows.is_empty() {
                                    device.cmd_bind_pipeline(
                                        self.command,
                                        vk::PipelineBindPoint::GRAPHICS,
                                        pipeline.handle,
                                    );
                                    device.cmd_bind_descriptor_sets(
                                        self.command,
                                        vk::PipelineBindPoint::GRAPHICS,
                                        pipeline.layout,
                                        0,
                                        &[self
                                            .frame
                                            .as_ref()
                                            .expect("Frame binding initialized")
                                            .set],
                                        &[],
                                    );
                                }
                                for glow in glows {
                                    let lifted = crate::grid::FloorGlow {
                                        floor_y: glow.floor_y + glow.radius * 0.002,
                                        ..*glow
                                    };
                                    let mut push =
                                        crate::grid::GridPush::glow(view_matrix, &lifted);
                                    push.color_a[3] = view_index;
                                    let bytes = std::slice::from_raw_parts(
                                        (&push as *const crate::grid::GridPush).cast::<u8>(),
                                        std::mem::size_of::<crate::grid::GridPush>(),
                                    );
                                    device.cmd_push_constants(
                                        self.command,
                                        pipeline.layout,
                                        vk::ShaderStageFlags::VERTEX
                                            | vk::ShaderStageFlags::FRAGMENT,
                                        0,
                                        bytes,
                                    );
                                    device.cmd_draw(self.command, 6, 1, 0, 0);
                                }
                            }
                            continue;
                        }
                        if pass == 1 {
                            device.cmd_bind_pipeline(
                                self.command,
                                vk::PipelineBindPoint::GRAPHICS,
                                pipeline.wire,
                            );
                            self.wire_frames += 1;
                        }
                        if pass == 3 {
                            device.cmd_bind_pipeline(
                                self.command,
                                vk::PipelineBindPoint::GRAPHICS,
                                pipeline.blend,
                            );
                            self.blend_frames += 1;
                        }
                        let order: Vec<(usize, usize)> = match pass {
                            3 => blended.clone(),
                            _ => drawn
                                .iter()
                                .enumerate()
                                .filter(|&(s, _)| in_view(s))
                                .flat_map(|(s, (scene, _, _))| {
                                    (0..scene.draws.len())
                                        .filter(move |&i| pass != 0 || !scene.draws[i].blend)
                                        .map(move |i| (s, i))
                                })
                                .collect(),
                        };
                        let mut bound = None;
                        for (s, index) in order {
                            let (scene, place, primary) = &drawn[s];
                            if bound != Some(s) {
                                bound = Some(s);
                                device.cmd_bind_vertex_buffers(
                                    self.command,
                                    0,
                                    &[
                                        scene.vertices.handle,
                                        scene.uvs.handle,
                                        scene.colors.handle,
                                        scene.normals.handle,
                                        scene.metallic_roughness_uvs.handle,
                                        scene.normal_uvs.handle,
                                        scene.tangents.handle,
                                        scene.occlusion_uvs.handle,
                                        scene.emissive_uvs.handle,
                                    ],
                                    &[0, 0, 0, 0, 0, 0, 0, 0, 0],
                                );
                                device.cmd_bind_index_buffer(
                                    self.command,
                                    scene.indices.handle,
                                    0,
                                    vk::IndexType::UINT32,
                                );
                            }
                            let draw = &scene.draws[index];
                            // Work-Tree marks and the object preview belong to
                            // the main scene only.
                            let mark = if *primary {
                                self.draw_override(index, scene.draws.len())
                            } else {
                                DrawOverride::default()
                            };
                            let (place_push, mut turn_push) = place.push();
                            turn_push[2] = view_index;
                            if mark.hidden {
                                continue;
                            }
                            // Tint packed as r + 256 g + 65536 b (exact in f32).
                            let (tint, tint_alpha) = mark.tint.map_or((0., 0.), |[r, g, b]| {
                                (
                                    f32::from(r) + 256. * f32::from(g) + 65536. * f32::from(b),
                                    TINT_ALPHA,
                                )
                            });
                            let push = Push {
                                base_color: draw.base_color,
                                material: [
                                    draw.metallic_roughness[0],
                                    draw.metallic_roughness[1],
                                    draw.alpha_cutoff.unwrap_or(-1.),
                                    draw.normal_scale,
                                ],
                                view: [
                                    shading.flags(
                                        self.sample_textures,
                                        self.sample_mr_maps,
                                        self.sample_normal_maps && draw.has_normal_map,
                                        self.sample_occlusion_maps && draw.has_occlusion_map,
                                        self.sample_emission && draw.has_emission,
                                        chain.encode_srgb,
                                    ),
                                    draw.occlusion_strength,
                                    tint,
                                    tint_alpha,
                                ],
                                emissive: [
                                    draw.emissive_factor[0],
                                    draw.emissive_factor[1],
                                    draw.emissive_factor[2],
                                    // ADR-0048: this draw follows the drag preview.
                                    if *primary
                                        && self
                                            .node_preview
                                            .as_ref()
                                            .is_some_and(|p| p.1.contains(&index))
                                    {
                                        1.
                                    } else {
                                        0.
                                    },
                                ],
                                place: place_push,
                                turn: turn_push,
                            };
                            // mesh.frag bit 128: wireframe line colour.
                            let push = if pass == 1 {
                                Push {
                                    view: [push.view[0] + 128., push.view[1], 0., 0.],
                                    ..push
                                }
                            } else {
                                push
                            };
                            // mesh.frag bit 256: blended, alpha from the material.
                            let push = if pass == 3 {
                                Push {
                                    view: [
                                        push.view[0] + 256.,
                                        push.view[1],
                                        push.view[2],
                                        push.view[3],
                                    ],
                                    ..push
                                }
                            } else {
                                push
                            };
                            device.cmd_bind_descriptor_sets(
                                self.command,
                                vk::PipelineBindPoint::GRAPHICS,
                                pipeline.layout,
                                0,
                                &[
                                    self.frame.as_ref().expect("Frame binding initialized").set,
                                    scene.textures.sets[draw.texture_slot],
                                ],
                                &[],
                            );
                            let bytes = std::slice::from_raw_parts(
                                (&push as *const Push).cast::<u8>(),
                                std::mem::size_of::<Push>(),
                            );
                            device.cmd_push_constants(
                                self.command,
                                pipeline.layout,
                                vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                                0,
                                bytes,
                            );
                            device.cmd_draw_indexed(
                                self.command,
                                draw.index_count,
                                1,
                                draw.index_start,
                                0,
                                0,
                            );
                        }
                    }
                }
                // Object outline over the scene (before the UI).
                if let (true, Some(target)) = (outline_on, chain.outline.as_ref()) {
                    let pipeline = if self.outline.color.is_none() {
                        target.invert_pipeline
                    } else {
                        target.blend_pipeline
                    };
                    device.cmd_bind_pipeline(
                        self.command,
                        vk::PipelineBindPoint::GRAPHICS,
                        pipeline,
                    );
                    device.cmd_bind_descriptor_sets(
                        self.command,
                        vk::PipelineBindPoint::GRAPHICS,
                        target.layout,
                        0,
                        &[target.set],
                        &[],
                    );
                    let push = crate::outline::OutlinePush::new(
                        self.outline.color,
                        !chain.encode_srgb,
                        if self.outline.width > 0. {
                            self.outline.width
                        } else {
                            crate::outline::DEFAULT_WIDTH
                        },
                    );
                    let bytes = std::slice::from_raw_parts(
                        (&push as *const crate::outline::OutlinePush).cast::<u8>(),
                        std::mem::size_of::<crate::outline::OutlinePush>(),
                    );
                    device.cmd_push_constants(
                        self.command,
                        target.layout,
                        vk::ShaderStageFlags::FRAGMENT,
                        0,
                        bytes,
                    );
                    device.cmd_draw(self.command, 3, 1, 0, 0);
                    self.outline_frames += 1;
                }
            } else if ui.is_none() {
                // Visible clear marker only until a real scene has been imported.
                let span = chain.extent.width.min(chain.extent.height) / 4;
                let thickness = (span / 4).max(1);
                let cx = chain.extent.width / 2;
                let cy = chain.extent.height / 2;
                let rects = [
                    vk::ClearRect {
                        rect: vk::Rect2D {
                            offset: vk::Offset2D {
                                x: (cx - span / 2) as i32,
                                y: (cy - thickness / 2) as i32,
                            },
                            extent: vk::Extent2D {
                                width: span,
                                height: thickness,
                            },
                        },
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    vk::ClearRect {
                        rect: vk::Rect2D {
                            offset: vk::Offset2D {
                                x: (cx - thickness / 2) as i32,
                                y: (cy - span / 2) as i32,
                            },
                            extent: vk::Extent2D {
                                width: thickness,
                                height: span,
                            },
                        },
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                ];
                let mark = [vk::ClearAttachment::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .color_attachment(0)
                    .clear_value(vk::ClearValue {
                        color: vk::ClearColorValue {
                            float32: [0.9, 0.015, 0.035, 1.0],
                        },
                    })];
                device.cmd_clear_attachments(self.command, &mark, &rects);
            }
            if let Some(frame) = ui {
                self.overlay
                    .as_mut()
                    .expect("UI painter initialized")
                    .draw(self.command, chain.extent, frame)?;
            }
            device.cmd_end_render_pass(self.command);
            device.end_command_buffer(self.command)?;
            let waits = [self.acquired];
            let stages = [vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT];
            let commands = [self.command];
            let signals = [self.finished[image as usize]];
            let submit = [vk::SubmitInfo::default()
                .wait_semaphores(&waits)
                .wait_dst_stage_mask(&stages)
                .command_buffers(&commands)
                .signal_semaphores(&signals)];
            // Reset only after acquire/record succeeded, avoiding an unsignaled
            // fence deadlock when an outdated surface skips frame submission.
            device.reset_fences(&[self.submitted])?;
            device.queue_submit(self.gpu.queue, &submit, self.submitted)?;
            let chains = [chain.handle];
            let images = [image];
            let fences = [self.presented];
            let mut fence_info = vk::SwapchainPresentFenceInfoEXT::default().fences(&fences);
            let present = vk::PresentInfoKHR::default()
                .wait_semaphores(&signals)
                .swapchains(&chains)
                .image_indices(&images)
                .push_next(&mut fence_info);
            let result = chain.loader.queue_present(self.gpu.queue, &present);
            match result {
                Ok(changed) => {
                    self.presentation_pending = true;
                    self.frames += 1;
                    if (self.scene.is_some() && !self.primary_hidden) || !self.extras.is_empty() {
                        self.mesh_frames += 1;
                        if self.lighting.mode == ShadingMode::DirectPbr {
                            self.pbr_frames += 1;
                            if self.environment_light.is_some() {
                                self.environment_light_frames += 1;
                            }
                            if self.active_ibl().is_some() {
                                self.ibl_frames += 1;
                            }
                            if self.sample_emission
                                && self.scene.as_ref().is_some_and(|scene| scene.has_emission)
                            {
                                self.emission_frames += 1;
                            }
                            if self.sample_occlusion_maps
                                && self
                                    .scene
                                    .as_ref()
                                    .is_some_and(|scene| scene.has_occlusion_maps)
                            {
                                self.occlusion_frames += 1;
                            }
                            if self.sample_normal_maps
                                && self
                                    .scene
                                    .as_ref()
                                    .is_some_and(|scene| scene.has_normal_maps)
                            {
                                self.normal_frames += 1;
                            }
                            if self.sample_mr_maps
                                && self.scene.as_ref().is_some_and(|scene| scene.has_mr_maps)
                            {
                                self.mr_frames += 1;
                            }
                        }
                    }
                    if suboptimal || changed {
                        Ok(FrameResult::Recreate)
                    } else {
                        Ok(FrameResult::Presented)
                    }
                }
                Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                    self.presentation_pending = true;
                    Ok(FrameResult::Recreate)
                }
                Err(error) => Err(error.into()),
            }
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        if let Err(error) = self.wait_idle() {
            eprintln!("GPU shutdown wait: {error}");
        }
        self.overlay = None;
        self.swapchain = None;
        self.scene = None;
        self.extras.clear();
        self.frame = None;
        // SAFETY: All queued work and presentation payloads were retired above;
        // on device loss Vulkan allows destruction. Partial-init handles may be null.
        unsafe {
            self.gpu.device.destroy_command_pool(self.pool, None);
            self.gpu.device.destroy_fence(self.submitted, None);
            self.gpu.device.destroy_fence(self.presented, None);
            self.gpu.device.destroy_semaphore(self.acquired, None);
            for semaphore in self.finished.drain(..) {
                self.gpu.device.destroy_semaphore(semaphore, None);
            }
        }
        eprintln!(
            "renderer_shutdown frames={} recreations={} skin_frames={}",
            self.frames, self.recreations, self.skin_frames
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{SceneFault, ScenePlace, ShadowPush};

    #[test]
    fn scene_fault_names_are_explicit_and_unknown_names_refuse() {
        assert_eq!("upload".parse(), Ok(SceneFault::Upload));
        assert_eq!("wait".parse(), Ok(SceneFault::Wait));
        for bad in ["", "Upload", "none", "device-lost"] {
            assert!(bad.parse::<SceneFault>().is_err());
        }
    }

    #[test]
    fn scene_place_turns_scales_then_moves_like_the_shaders() {
        // ADR-0068: the shadow push matches shadow.vert (mat4, vec4, vec4).
        assert_eq!(std::mem::size_of::<ShadowPush>(), 96);
        let identity = ScenePlace::default();
        assert_eq!(identity.apply([1., 2., 3.]), [1., 2., 3.]);
        assert_eq!(identity.push(), ([0., 0., 0., 1.], [1., 0., 0., 0.]));
        let place = ScenePlace {
            offset: [10., 0., 0.],
            scale: 2.,
            yaw: std::f32::consts::FRAC_PI_2,
        };
        // A quarter turn about +Y takes +X to -Z (mesh.vert turned()).
        let p = place.apply([1., 1., 0.]);
        assert!((p[0] - 10.).abs() < 1e-5 && (p[1] - 2.).abs() < 1e-5 && (p[2] + 2.).abs() < 1e-5);
        assert!(
            !ScenePlace {
                scale: 0.,
                ..identity
            }
            .is_valid()
        );
        assert!(
            !ScenePlace {
                yaw: f32::NAN,
                ..identity
            }
            .is_valid()
        );
    }
}
