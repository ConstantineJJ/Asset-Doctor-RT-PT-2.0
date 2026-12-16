use crate::hint::Hint;
use crate::{imports::PreparedAsset, ui_model::SceneTree};
use ad_render_vulkan::{
    SurfaceSize,
    lighting::ViewLighting,
    ui::{UiFrame, ViewportRect},
};
use egui::Color32;
use winit::{event::WindowEvent, window::Window};

#[path = "compare_ui.rs"]
mod compare_ui;
#[path = "panels.rs"]
mod panels;
#[path = "playback_bar.rs"]
mod playback_bar;
#[path = "rig_ui.rs"]
mod rig_ui;
#[path = "skeleton_ui.rs"]
pub mod skeleton_ui;
#[path = "update_ui.rs"]
mod update_ui;
pub(crate) use panels::OUTLINE_COLORS;
#[path = "view_settings.rs"]
pub mod view_settings;

/// How the program window is shown («Настройки → Окно», F11). The window
/// can also lose its frame and title bar (F1, `ViewerUi::frameless`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowMode {
    /// A window (with its frame unless frameless).
    #[default]
    Normal,
    /// Borderless full screen (F11; Esc returns to the window).
    Fullscreen,
}
impl WindowMode {
    pub fn key(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Fullscreen => "fullscreen",
        }
    }
    /// Also reads the modes of 2026-11-25 builds (maximized, borderless)
    /// as a normal window.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "normal" | "maximized" | "borderless" => Some(Self::Normal),
            "fullscreen" => Some(Self::Fullscreen),
            _ => None,
        }
    }
}

/// Drop-down menus of the top bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TopMenu {
    Settings,
    View,
    Shading,
    Grid,
    // Owner 13.12: «Лампа» left the top bar (the lamp button in the Basic
    // bar opens its settings on a right click).
    Exposure,
    Scene,
    Sky,
    Model,
}
/// Tabs of Basic's right block (ADR-0075: Rigging became the Rig and
/// Animation modes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Health,
    Info,
    /// ADR-0068 §7: tab «Параметры» (owner 2026-11-28).
    Params,
}

/// ADR-0076 P9.3: what the start window offers to restore.
#[derive(Clone, Debug, PartialEq)]
pub struct RecoveryOffer {
    pub name: String,
    pub source: Option<String>,
    /// Local time of the copy, «ДД.ММ.ГГГГ ЧЧ:ММ» (UTC when unknown).
    pub saved: String,
    pub revision: u64,
}
impl RecoveryOffer {
    pub fn of(found: &crate::recovery::Found) -> Self {
        Self {
            name: found.manifest.name.clone(),
            source: found
                .manifest
                .source
                .as_ref()
                .map(|p| p.display().to_string()),
            saved: crate::log::stamp_of(found.manifest.saved),
            revision: found.manifest.revision,
        }
    }
}

/// ADR-0076 P9.1: where the normal (not full-screen) window stood — outer
/// position and inner size in physical pixels — and whether it was
/// maximized (then the place is the one it returns to).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowPlace {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
    /// ADR-0076 P9.6: the monitor's scale in percent when it was saved
    /// (0: unknown, a P9.1 file), so another scale keeps the logical size.
    pub scale_percent: u16,
}
impl WindowPlace {
    /// Sizes the window accepts (the minimum is 320 × 240).
    pub fn valid(&self) -> bool {
        (320..=16_384).contains(&self.width)
            && (240..=16_384).contains(&self.height)
            && (-32_000..=32_000).contains(&self.x)
            && (-32_000..=32_000).contains(&self.y)
    }
}

/// ADR-0075: one workspace mode at a time, each with its own left, right
/// and bottom blocks and viewport tools; the frame, camera, view settings,
/// status line, document and its history are shared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Basic,
    Rig,
    Animation,
    Compare,
}
impl Mode {
    pub const ALL: [Self; 4] = [Self::Basic, Self::Rig, Self::Animation, Self::Compare];
    pub fn label(self) -> &'static str {
        match self {
            Self::Basic => "Basic",
            Self::Rig => "Rig",
            Self::Animation => "Animation",
            Self::Compare => "Multi Compare",
        }
    }
    /// Stable name in the view settings.
    pub fn key(self) -> &'static str {
        match self {
            Self::Basic => "basic",
            Self::Rig => "rig",
            Self::Animation => "animation",
            Self::Compare => "compare",
        }
    }
}
/// Pages of «Здоровье».
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HealthPage {
    #[default]
    Analysis,
    Repair,
}

/// Owner 2026-12-09: how the status line looks (kept in the view settings).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusStyle {
    /// A filled backing under the text (off: the frame and text only).
    pub backing: bool,
    /// Backing opacity, 0…1.
    pub opacity: f32,
    /// Backing colour (sRGB).
    pub color: [u8; 3],
    /// Text size, points.
    pub font_size: f32,
}
impl StatusStyle {
    pub const FONT_MIN: f32 = 10.;
    pub const FONT_MAX: f32 = 24.;
}
impl Default for StatusStyle {
    fn default() -> Self {
        Self {
            backing: true,
            opacity: 0.85,
            color: [22, 24, 30],
            font_size: 14.,
        }
    }
}

#[derive(Default)]
pub struct Actions {
    pub(crate) playback: Option<crate::rig_playback::Controls>,
    pub(crate) animation_key: Option<ad_document::AnimationKey>,
    pub(crate) clip_edit: Option<ad_document::ClipEdit>,
    /// RIG-03: rename a node or add a joint.
    pub(crate) joint_edit: Option<ad_document::JointEdit>,
    /// RIG-05: start or stop the joint fit search.
    pub(crate) fit_search: bool,
    pub(crate) fit_cancel: bool,
    pub(crate) animation_preview: Option<Option<ad_document::ChannelValue>>,
    /// ADR-0070: a morph slider moved (primitive, target, weight; None
    /// releases it), or every slider released.
    pub(crate) morph_weight: Option<(usize, usize, Option<f32>)>,
    pub(crate) morph_reset: bool,
    /// Owner 2026-12-01: «Очистить сцену» confirmed in its dialog.
    pub clear_scene: bool,
    /// Owner 2026-12-09: «авто-Compare» was switched (saved with the view).
    pub auto_compare_changed: bool,
    pub open: bool,
    /// ADR-0068: switch Basic / Multi Compare, or go to the given mode;
    /// show or remove a slot's model.
    pub compare_toggle: bool,
    /// ADR-0075: a mode button was pressed.
    pub mode: Option<Mode>,
    pub compare_show: Option<usize>,
    pub compare_remove: Option<usize>,
    pub compare_arrangement: Option<crate::compare::Arrangement>,
    pub compare_same_height: Option<bool>,
    pub compare_submode: Option<crate::compare::SubMode>,
    pub compare_sync: Option<bool>,
    pub compare_free_reset: bool,
    /// ADR-0068 step 5: a slot's clip (-1 previous, 0 play/pause, +1 next)
    /// and play / pause every model.
    pub compare_clip: Option<(usize, i8)>,
    /// ADR-0068 step 6: hide / show a slot, solo, show all, open in Basic,
    /// floor highlight.
    pub compare_hide: Option<(usize, bool)>,
    pub compare_solo: Option<usize>,
    pub compare_show_all: bool,
    pub compare_open_basic: Option<usize>,
    pub compare_highlight: Option<bool>,
    pub compare_play_all: Option<bool>,
    pub fit: bool,
    pub cancel: bool,
    /// Start a read-only repair preview for this source primitive.
    pub preview: Option<(ad_document::MeshId, ad_heal::RepairKind)>,
    /// ADR-0082: show this finding on the model.
    pub show_finding: Option<crate::scan::FindingKey>,
    /// ADR-0083: scan the model at this level.
    pub scan: Option<crate::scan::Level>,
    /// ADR-0078: export the cards of the open model.
    pub export_cards: bool,
    /// Plan step 4: save the open card's picture as PNG.
    pub save_picture: bool,
    /// ADR-0082: stop showing it.
    pub clear_focus: bool,
    pub apply: bool,
    pub discard_preview: bool,
    pub undo: bool,
    pub redo: bool,
    pub cancel_edit: bool,
    pub save_copy: bool,
    /// «Сохранить» over the working file (ADR-0035).
    pub save: bool,
    /// HEAL-02 queue (ADR-0038).
    pub queue_start: bool,
    pub queue_stop: bool,
    /// HEAL-03 history window (ADR-0039).
    pub history_open: bool,
    pub history_clear: bool,
    /// ADR-0040 skybox: choose a panorama file / remove the loaded one.
    pub skybox_load: bool,
    pub skybox_remove: bool,
    /// SkyBox quality changed: prepare this panorama again.
    pub skybox_reload: Option<std::path::PathBuf>,
    /// Right-click menu «Удалить»: take this object out of the scene.
    pub delete_object: Option<ad_document::NodeId>,
    /// Fixed camera view chosen in the viewport corner.
    pub camera_view: Option<crate::camera::View>,
    /// SkyBox window: show this panorama; choose the library folder.
    pub skybox_open: Option<std::path::PathBuf>,
    pub skybox_folder_choose: bool,
    /// ADR-0049: check for updates; download and install the shown one;
    /// stop a running check or download.
    pub update_check: bool,
    /// «Настройки → Выход»: close the program (unsaved edits are asked about).
    pub exit: bool,
    /// ADR-0076 P9.1: «Сбросить» in «Сбросить настройки вида?».
    pub reset_view_settings: bool,
    /// ADR-0076 P9.1: «Папка настроек».
    pub open_settings_folder: bool,
    /// ADR-0085: the owner's «Отключить» beside «Агент: имя».
    pub agent_disconnect: bool,
    /// ADR-0087: «Проверить движение».
    pub motion_check: bool,
    /// ADR-0076 P9.2: open a file or folder in Windows (a crash report,
    /// the logs folder).
    pub open_path: Option<std::path::PathBuf>,
    /// ADR-0076 P9.3: «Восстановить» / «Удалить» the unsaved edits.
    pub recover: bool,
    pub discard_recovery: bool,
    pub update_install: bool,
    pub update_cancel: bool,
    /// ADR-0040 lamp gizmo dragged by (dx, dy) logical points this frame.
    pub lamp_drag: Option<[f32; 2]>,
    /// Lamp context menu: point the lamp from the camera.
    pub lamp_from_camera: bool,
    /// Lamp handles: degrees of azimuth and elevation to turn this frame,
    /// and model radii to move the lamp closer (−) or farther (+).
    pub lamp_turn: Option<[f32; 2]>,
    pub lamp_distance: Option<f32>,
    /// ADR-0041 model gizmo: handle dragged by (dx, dy) in viewport units
    /// (0..1 of its width/height), released this frame, or reset requested.
    pub model_drag: Option<(crate::model_gizmo::Handle, [f32; 2])>,
    /// A ring or knob drag (ADR-0063): axis and the pointer's screen angle
    /// step around the gizmo centre (radians, y down).
    pub model_ring_drag: Option<(usize, f32)>,
    pub model_drag_end: bool,
    /// Owner 2026-12-16: wheel notches over the gizmo's centre square (up
    /// enlarges); the change is published once the wheel rests.
    pub scale_wheel: Option<f32>,
    /// Owner 2026-12-16: «Параметры» · «Размер» slider — the factor from
    /// the current size while dragging (released: `model_drag_end`).
    pub scale_preview: Option<f32>,
    pub model_reset: bool,
    /// ADR-0041 numeric fields: preview of the edited placement, and the
    /// placement to publish (one edit) when a field is released or a button
    /// is pressed.
    pub place_preview: Option<ad_document::Placement>,
    pub place: Option<ad_document::Placement>,
}
/// ADR-0041 model gizmo for this frame: viewport positions (0..1, y down) of
/// the bottom centre, the X/Y/Z arrow tips, the X and Y rotation rings and
/// their knobs (None behind the camera).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelGizmo {
    pub pivot: [f32; 2],
    pub ends: [Option<[f32; 2]>; 3],
    /// Corners of the XY, YZ and XZ plane squares.
    pub planes: [[Option<[f32; 2]>; 4]; 3],
    pub rings: [[Option<[f32; 2]>; crate::model_gizmo::RING_POINTS]; 3],
    pub knobs: [Option<[f32; 2]>; 3],
    /// Radians turned by the ring being dragged (shown next to the pointer).
    pub turned: Option<f32>,
}
impl Default for ModelGizmo {
    fn default() -> Self {
        Self {
            pivot: [0.; 2],
            ends: [None; 3],
            planes: [[None; 4]; 3],
            rings: [[None; crate::model_gizmo::RING_POINTS]; 3],
            knobs: [None; 3],
            turned: None,
        }
    }
}
/// ADR-0040 lamp gizmo for this frame: viewport positions (0..1, y down) of
/// the lamp and the model centre, set by the application from the camera,
/// with the guides of its azimuth and elevation handles.
#[derive(Clone, Default)]
pub struct LampGizmo {
    pub lamp: [f32; 2],
    pub center: [f32; 2],
    pub guides: Option<std::sync::Arc<crate::lamp::Guides>>,
}
/// Lamp parts the pointer can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LampPart {
    Icon,
    Azimuth,
    Elevation,
    Distance,
}
/// Repair history as shown by the UI; filled by the application on demand.
#[derive(Default)]
pub struct HistoryUi {
    pub open: bool,
    /// (written by this run, formatted record), newest first.
    pub lines: Vec<(bool, String)>,
    pub corrupt: usize,
    pub error: Option<String>,
    pub path: String,
    pub only_session: bool,
    pub confirm_clear: bool,
}
/// ADR-0082: the default colour of a finding shown on the model.
pub const FOCUS_COLOR: [u8; 3] = [255, 214, 64];

/// ADR-0082: the shown finding, for the «Здоровье» tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusInfo {
    pub title: String,
    pub count: usize,
    pub fetched: usize,
    pub instances: usize,
}

/// One history record as a single readable line.
pub fn history_line(r: &crate::history::Record) -> String {
    let mesh = r
        .mesh
        .map_or(String::new(), |m| format!(" · примитив #{m}"));
    let what = match r.action.as_str() {
        "save" => "Сохранить".to_owned(),
        "save-copy" => "Сохранить копию".to_owned(),
        "undo" => "Отмена правки".to_owned(),
        "redo" => "Возврат правки".to_owned(),
        "queue" => format!("Очередь · {}", r.rule),
        _ => format!("Ремонт {}", r.rule),
    };
    let mut line = format!(
        "{} · {} · {what}{mesh}",
        crate::history::format_utc(r.time),
        r.model
    );
    if r.mesh.is_some() {
        line.push_str(&format!(
            " · треугольники {} -> {} · вершины {} -> {}",
            r.triangles.0, r.triangles.1, r.vertices.0, r.vertices.1
        ));
        if r.normals > 0 {
            line.push_str(&format!(" · нормалей {}", r.normals));
        }
        if let Some(left) = r.left {
            line.push_str(&format!(" · осталось {} {left}", r.rule));
        }
        line.push_str(if r.complete {
            " · анализ полный"
        } else {
            " · анализ неполный"
        });
    }
    line.push_str(&format!(" · ревизия {}", r.revision));
    // ADR-0080 (А3): the owner's steps are the default and stay unmarked.
    if let crate::history::Actor::Agent(name) = &r.actor {
        line.push_str(&format!(" · агент {name}"));
    }
    line
}
/// Repair-queue state shown by the UI (ADR-0038).
#[derive(Clone, Default)]
pub struct QueueUi {
    pub running: bool,
    pub done: Vec<String>,
    pub skipped: Vec<String>,
    pub current: Option<String>,
    pub stop: Option<String>,
}
/// Facts of a prepared, not yet applied repair (ADR-0031 Preview).
#[derive(Clone)]
pub struct PreviewInfo {
    pub kind: ad_heal::RepairKind,
    pub mesh: ad_document::MeshId,
    /// Triangles before/after the edit.
    pub before: usize,
    pub after: usize,
    pub vertices_before: usize,
    pub vertices_after: usize,
    /// BIN bytes a saved copy appends after the original data.
    pub appended_bytes: usize,
    /// G006 boundary edges of the primitive before/after a vertex merge.
    pub boundary_edges: Option<(usize, usize)>,
    /// Normals a G004/G005 repair rewrites.
    pub changed_normals: usize,
    /// Source node references, including inactive nodes; not visible copies.
    pub references: usize,
    pub complete: bool,
    /// Findings of the repaired rule left on this primitive after the edit.
    pub target_left: Option<usize>,
    pub geometry_bytes: usize,
}
/// Edit state shown by the UI; owned and refreshed by the application.
#[derive(Default)]
pub struct EditUi {
    pub busy: Option<String>,
    pub preview: Option<PreviewInfo>,
    pub can_undo: bool,
    pub can_redo: bool,
    /// A model is open; Save Copy also works for an unchanged model.
    pub can_save: bool,
    /// A working file exists that «Сохранить» may replace.
    pub can_overwrite: bool,
    pub queue: Option<QueueUi>,
    /// Revision/origin differs from the imported file or last verified copy.
    pub dirty: bool,
}
pub struct ViewerUi {
    pub(crate) playback: crate::rig_playback::Controls,
    /// ADR-0068 §7: the owner's icons.
    pub icons: crate::icons::Icons,
    /// ADR-0068: Multi Compare is open (slots shown), set by the app each frame.
    pub compare: Option<crate::compare::View>,
    /// ADR-0068 step 7: width of the comparison curtain (points; 0 = closed).
    curtain: f32,
    #[cfg(test)]
    ruler_rect: egui::Rect,
    #[cfg(test)]
    curtain_rows: usize,
    #[cfg(test)]
    mode_rects: Vec<(Mode, egui::Rect)>,
    #[cfg(test)]
    slot_rects: Vec<egui::Rect>,
    #[cfg(test)]
    compare_button_rect: egui::Rect,
    /// Owner 14.12: «Compare» and the lamp switch at the bottom-left (the
    /// bottom bars keep clear of them).
    bottom_left_rect: egui::Rect,
    #[cfg(test)]
    arrangement_rects: Vec<(crate::compare::Arrangement, egui::Rect)>,
    #[cfg(test)]
    same_height_rect: egui::Rect,
    #[cfg(test)]
    submode_rects: Vec<(crate::compare::SubMode, egui::Rect)>,
    #[cfg(test)]
    sync_rect: egui::Rect,
    #[cfg(test)]
    clip_rects: Vec<(usize, i8, egui::Rect)>,
    #[cfg(test)]
    cell_rects: Vec<(usize, egui::Rect, egui::Rect)>,
    #[cfg(test)]
    highlight_rect: egui::Rect,
    pub context: egui::Context,
    input: Option<egui_winit::State>,
    pub show_tree: bool,
    /// ADR-0075 step 2: the Rig mode's left block (the skeleton), shown by
    /// default; Q hides it in Rig as it hides the Work-Tree in Basic.
    pub show_skeleton: bool,
    skeleton_rect: egui::Rect,
    /// ADR-0075 step 3: the Animation mode's left block (clips and their
    /// nodes), shown by default; Q hides it in Animation.
    pub show_clips: bool,
    clips_rect: egui::Rect,
    pub show_summary: bool,
    pub textures: bool,
    pub mr_maps: bool,
    /// ADR-0040 floor theme under the model (view only); None = no surface.
    pub floor: Option<ad_render_vulkan::grid::FloorTheme>,
    /// ADR-0040 environment (sky) preset; view only, never touches lighting.
    pub environment: ad_render_vulkan::sky::Environment,
    /// ADR-0040 environment light switch and strength (PBR only, view only).
    pub environment_light: bool,
    pub environment_strength: f32,
    /// ADR-0040 skybox: loaded file name, shown or not, yaw in degrees and the
    /// colours it lights the model with.
    pub skybox_name: Option<String>,
    /// File of the shown skybox (view settings load it again next run).
    pub skybox_path: Option<std::path::PathBuf>,
    /// ADR-0047: widest SkyBox level kept on the GPU (2048, 4096 or 8192).
    pub skybox_width: u32,
    /// SkyBox window: open, its folder (kept in the view settings), the
    /// panoramas there and the one under the pointer.
    pub show_skybox: bool,
    pub skybox_folder: Option<std::path::PathBuf>,
    pub skybox_library: crate::skybox_library::Library,
    skybox_hover: Option<usize>,
    /// Program log window, its file switch (view settings) and the warnings
    /// already seen (the bug turns amber for new ones).
    pub show_log: bool,
    pub log_to_file: bool,
    /// ADR-0049 update window and its state.
    pub update: crate::updates::Panel,
    /// Object outline (Tab, amoeba icon): on/off and colour (None: dynamic
    /// contrast, Some: index into the seven fixed colours). The hovered node
    /// is set by the application from the pointer.
    pub outline_on: bool,
    pub outline_color: Option<usize>,
    /// Outline width in pixels (1..32).
    pub outline_width: f32,
    pub hover_node: Option<ad_document::NodeId>,
    /// ADR-0048: the gizmo works on this object instead of the whole model.
    pub object_gizmo: Option<ad_document::NodeId>,
    /// Right-click menu: where (points) and on which object.
    context_menu: Option<(egui::Pos2, Option<ad_document::NodeId>)>,
    log_seen_warnings: u64,
    log_filter: String,
    log_only_warnings: bool,
    pub skybox_on: bool,
    pub skybox_yaw: f32,
    pub skybox_light: Option<[[f32; 3]; 3]>,
    /// ADR-0040 lamp gizmo: where to draw it (None = off screen) and whether
    /// the owner keeps the icon visible.
    pub lamp_gizmo: Option<LampGizmo>,
    pub lamp_icon: bool,
    /// Colour temperature last chosen for the lamp, kelvin.
    pub lamp_kelvin: f32,
    /// ADR-0041 model gizmo: positions from the app, the owner's visibility
    /// choice, and the current placement shown in Сводка.
    pub model_gizmo: Option<ModelGizmo>,
    pub model_gizmo_on: bool,
    /// ADR-0042 render channel, wireframe and helpers (view only).
    pub channel: ad_render_vulkan::lighting::Channel,
    /// ADR-0043 input bindings, the slot being captured, a pending conflict
    /// (action, slot, chord, owner), and a change the app should save.
    pub bindings: crate::input::Bindings,
    pub input_capture: Option<(crate::input::Action, usize)>,
    pub input_conflict: Option<(
        crate::input::Action,
        usize,
        crate::input::Chord,
        crate::input::Conflict,
    )>,
    pub bindings_changed: bool,
    pub show_controls: bool,
    pub wireframe: bool,
    /// ADR-0067 surface shading (Smooth / Flat / Hybrid), and whether its
    /// menu sits inside «Вид» (narrow windows).
    pub surface: ad_render_vulkan::lighting::SurfaceShading,
    shading_in_view: bool,
    pub wireframe_supported: bool,
    pub show_axes: bool,
    /// ADR-0044 lamp shadows on the model and the floor.
    pub shadows: bool,
    pub shadow_strength: f32,
    pub show_bounds: bool,
    pub helper_overlay: Option<crate::helpers::Overlay>,
    /// Window mode chosen in «Настройки → Окно» (applied by the app) and
    /// the window without frame and title bar (F1).
    pub window_mode: WindowMode,
    pub frameless: bool,
    /// ADR-0076 P9.1 (owner 2026-12-10): the window's place and size at
    /// close, restored at start (None: the first start's default).
    pub window_place: Option<WindowPlace>,
    /// ADR-0076 P9.1: the video card to open at the next start and vertical
    /// sync (saved); the cards found and the one in use (this run).
    pub card: ad_render_vulkan::presentation::CardChoice,
    pub vsync: bool,
    pub cards: Vec<String>,
    pub card_in_use: String,
    /// ADR-0076 P9.1: «Сбросить настройки вида?» is open.
    pub confirm_reset_view: bool,
    /// ADR-0076 P9.2: the previous run ended without exiting (Some), with
    /// its crash report when there is one.
    pub previous_crash: Option<Option<std::path::PathBuf>>,
    /// ADR-0076 P9.2: «Папка журналов» in the log window.
    open_logs: bool,
    /// ADR-0076 P9.3: unsaved edits left by a run that did not exit.
    pub recovery: Option<RecoveryOffer>,
    /// A widget (a gizmo handle or ring) is being dragged right now.
    pub gizmo_dragging: bool,
    /// The pointer was over a gizmo ring/handle, the lamp or a joint in the
    /// last frame: the left button belongs to that, not to selection.
    pub pointer_on_gizmo: bool,
    /// Selection box in viewport coordinates (corners, remove mode).
    pub marquee: Option<([f32; 2], [f32; 2], bool)>,
    /// P7 joint gizmo (built by the app), its axes (local or world) and the
    /// drag in progress: handle, start pointer, last previewed value.
    pub joint_gizmo: Option<crate::joint_gizmo::JointGizmo>,
    pub joint_local_axes: bool,
    /// Joint gizmo size, 0.5–2× of `joint_gizmo::RADIUS_PX`.
    pub joint_gizmo_size: f32,
    /// Owner 2026-12-16: the joint gizmo of Rig and Animation is shown
    /// (button under «Размер gizmo», the gizmo key — 0 as in Basic).
    pub joint_gizmo_on: bool,
    /// Owner 2026-12-16: the «Размер» slider's factor while it is dragged.
    pub scale_draft: Option<f32>,
    /// Owner 2026-12-16: the model and object gizmo size, a factor in
    /// `model_gizmo::SIZE_RANGE` (Small / Medium / Large and a slider).
    pub gizmo_size: f32,
    /// Owner 2026-12-16: the selection is frozen — viewport clicks do not
    /// change it and only the selected objects can be hit (and dragged).
    pub selection_frozen: bool,
    /// ADR-0085: «Настройки» → «Агенты» (all off by default).
    pub agents: crate::agent::Switches,
    /// The connected agent's name (status line «Агент: имя»).
    pub agent_client: Option<String>,
    /// What the channel is doing, under the switches.
    pub agent_note: String,
    joint_drag: Option<(skeleton_ui::JointHandle, [f32; 2], [f32; 4])>,
    /// ADR-0063: the ring turn in progress (model gizmo: axis and track;
    /// joint gizmo: the track of the dragged ring).
    model_turn: Option<(usize, crate::gizmo_paint::TurnTrack)>,
    /// The plane or ring of the model gizmo being dragged.
    model_free_drag: Option<crate::model_gizmo::Handle>,
    /// The Work-Tree strip over the viewport's top-left (not camera input).
    strip_rect: egui::Rect,
    joint_turn: Option<crate::gizmo_paint::TurnTrack>,
    /// P7 skeleton overlay (bones and joints of the skins) and its switch.
    pub skeleton_on: bool,
    pub skeleton: Option<skeleton_ui::SkeletonOverlay>,
    /// ANIM-01: start the first clip when a model with clips opens.
    pub autoplay: bool,
    /// Owner 2026-12-09: a single model dropped or opened while one is open
    /// goes to Multi Compare (on) or replaces it (off, the default).
    pub auto_compare: bool,
    /// Owner 2026-12-09: the status line at the top of the viewport — its
    /// backing on/off, opacity (0…1), colour and font size (points).
    pub status_style: StatusStyle,
    /// Where the status line was drawn (the camera ignores the pointer there).
    status_rect: egui::Rect,
    #[cfg(test)]
    auto_compare_rect: egui::Rect,
    /// RIG-05: joint fit results and their viewport projection (current,
    /// suggested, selected).
    pub fit: crate::joint_fit::FitState,
    #[allow(clippy::type_complexity)]
    pub fit_uv: Vec<(Option<[f32; 2]>, Option<[f32; 2]>, bool)>,
    /// ADR-0082: the shown finding — segments and points (0..1, y down).
    #[allow(clippy::type_complexity)]
    pub focus_uv: Option<(Vec<([f32; 2], [f32; 2])>, Vec<[f32; 2]>)>,
    pub focus_info: Option<FocusInfo>,
    /// ADR-0082 (owner 13.12): the colour of a finding shown on the model,
    /// chosen in «Параметры» (Basic).
    pub focus_color: [u8; 3],
    /// Owner 14.12: Rig, Animation and Compare show «Параметры» of their
    /// mode in place of their block while this is on.
    pub mode_params: bool,
    #[cfg(test)]
    mode_params_rect: egui::Rect,
    /// ANIM-05: root motion card state and its projected path (points,
    /// the point at the current time).
    pub root_path: crate::root_motion::PathState,
    /// Owner 2026-12-01: there is a model to clear (set by the app), and
    /// the «Очистить сцену?» dialog is open.
    pub can_clear: bool,
    pub confirm_clear: bool,
    /// Owner 2026-12-08: the curtain's sizes at rest or in the shown pose.
    pub compare_size_mode: crate::compare::SizeMode,
    #[cfg(test)]
    clear_rect: egui::Rect,
    #[cfg(test)]
    clear_confirm_rect: egui::Rect,
    /// ADR-0070: the morph sliders' weights shown now (set by the app).
    pub morph_preview: Option<std::sync::Arc<ad_document::MorphPreview>>,
    #[allow(clippy::type_complexity)]
    pub root_path_uv: Option<(Vec<Option<[f32; 2]>>, Option<[f32; 2]>)>,
    /// Interface scale (egui zoom), 0.75–2; Ctrl + / Ctrl - change it too.
    pub ui_scale: f32,
    applied_scale: f32,
    /// The playback bar and the corner buttons (view, Undo/Redo) as drawn
    /// last frame: the bar keeps clear of the corner.
    bar_rect: egui::Rect,
    /// ADR-0075 step 2: the Rig mode's bottom block.
    rig_bar_rect: egui::Rect,
    /// ADR-0075 step 4: the Basic mode's bottom block.
    basic_bar_rect: egui::Rect,
    #[cfg(test)]
    basic_gizmo_rects: [egui::Rect; 2],
    #[cfg(test)]
    lamp_button_rect: egui::Rect,
    #[cfg(test)]
    freeze_button_rect: egui::Rect,
    #[cfg(test)]
    basic_place_rects: [egui::Rect; 2],
    #[cfg(test)]
    reset_view_rect: egui::Rect,
    #[cfg(test)]
    crash_close_rect: egui::Rect,
    #[cfg(test)]
    recover_rect: egui::Rect,
    #[cfg(test)]
    discard_recovery_rect: egui::Rect,
    corner_rect: egui::Rect,
    pub placement: ad_document::Placement,
    /// Numeric fields being edited (None: they follow the model).
    placement_draft: Option<ad_document::Placement>,
    /// Theme G brings back after hiding the floor.
    last_floor: ad_render_vulkan::grid::FloorTheme,
    pub normal_maps: bool,
    pub ao_maps: bool,
    pub emission: bool,
    pub lighting: ViewLighting,
    /// Owner layout (2026-11-21): open top menu, its button, all menu
    /// buttons of this frame and their width, right tab and health page.
    menu: Option<TopMenu>,
    menu_anchor: egui::Rect,
    menu_buttons: Vec<egui::Rect>,
    menu_group_width: f32,
    pub tab: Tab,
    /// ADR-0075: the mode outside Multi Compare (never `Mode::Compare`).
    pub work: Mode,
    health_page: HealthPage,
    /// ADR-0083: the three card ribbons (Deep/Full, Fast/Balanced, System).
    carousels: [crate::diagnostic_ui::Carousel; 3],
    /// Owner 14.12: findings of every part or of the selected one.
    parts: crate::diagnostic_ui::PartFilter,
    /// Plan step 4: the picture on an open card's back.
    pub picture: crate::snapshot::CardPicture,
    /// Plan step 4 («Параметры» о модели): the open model's materials
    /// (read once per revision) and its history lines, newest first (filled
    /// by the application; Err when the history cannot be read).
    materials: Option<(ad_document::DocumentTag, Vec<crate::model_info::Material>)>,
    pub model_history: Result<Vec<String>, String>,
    /// «Материалы PBR» and «История модели»: headers and open sections.
    #[cfg(test)]
    about: Vec<(egui::Rect, Option<egui::Rect>)>,
    #[cfg(test)]
    verdict: String,
    /// ADR-0083: the current scan's cards, and the level running now.
    pub scan: Option<std::sync::Arc<crate::scan::Scan>>,
    /// ADR-0087: the bone map of the shown model (None: no skin).
    pub bone_map: Option<std::sync::Arc<crate::bone_map_ui::BoneMapView>>,
    /// ADR-0087 (7.2): the latest motion check and whether one runs.
    pub motion: Option<std::sync::Arc<ad_analysis::motion::MotionReport>>,
    pub motion_running: bool,
    pub scanning: Option<crate::scan::Level>,
    /// ADR-0078: the cards are being written.
    pub exporting: bool,
    #[cfg(test)]
    export_rect: egui::Rect,
    /// Owner 14.12: the card a repair preview was asked from (its height
    /// and colour), and the right panel's left edge this frame (None when
    /// the panel is hidden): the preview slides out from there.
    preview_anchor: Option<crate::diagnostic_ui::PreviewAnchor>,
    side_edge: Option<f32>,
    /// A preview was out last frame (its anchor is dropped once it closes).
    preview_out: bool,
    #[cfg(test)]
    preview_section: Option<egui::Rect>,
    /// Lamp part under the pointer or held in the last frame.
    lamp_hot: Option<LampPart>,
    help: bool,
    pub tree: SceneTree,
    scene: egui::Rect,
    pub status: String,
    /// Refusal or failure: drawn in the warning colour until the next status.
    pub status_warning: bool,
    pub history: HistoryUi,
    pub error: Option<String>,
    pub edit: EditUi,
    #[cfg(test)]
    exit_rect: egui::Rect,
    #[cfg(test)]
    open_rect: egui::Rect,
    #[cfg(test)]
    apply_rect: egui::Rect,
    #[cfg(test)]
    discard_rect: egui::Rect,
    #[cfg(test)]
    undo_rect: egui::Rect,
    #[cfg(test)]
    play_rect: egui::Rect,
    #[cfg(test)]
    redo_rect: egui::Rect,
    #[cfg(test)]
    preview_rect: egui::Rect,
    #[cfg(test)]
    preview_rects: Vec<(ad_heal::RepairKind, egui::Rect)>,
    #[cfg(test)]
    save_rect: egui::Rect,
    #[cfg(test)]
    overwrite_rect: egui::Rect,
    #[cfg(test)]
    queue_top_rect: egui::Rect,
    #[cfg(test)]
    queue_start_rect: egui::Rect,
    #[cfg(test)]
    reset_lighting_rect: egui::Rect,
    #[cfg(test)]
    lamp_gizmo_rect: egui::Rect,
    #[cfg(test)]
    model_gizmo_rects: Vec<(crate::model_gizmo::Handle, egui::Rect)>,
    #[cfg(test)]
    mr_maps_rect: egui::Rect,
    #[cfg(test)]
    normal_maps_rect: egui::Rect,
    #[cfg(test)]
    ao_maps_rect: egui::Rect,
    #[cfg(test)]
    emission_rect: egui::Rect,
    #[cfg(test)]
    menu_rects: Vec<(TopMenu, egui::Rect)>,
    #[cfg(test)]
    tab_rects: Vec<(Tab, egui::Rect)>,
    #[cfg(test)]
    page_rects: Vec<(HealthPage, egui::Rect)>,
    #[cfg(test)]
    tree_rect: egui::Rect,
    #[cfg(test)]
    lamp_switch_rect: egui::Rect,
    #[cfg(test)]
    lamp_handle_rects: Vec<(LampPart, egui::Rect)>,
    #[cfg(test)]
    skybox_button_rect: egui::Rect,
    #[cfg(test)]
    bug_rect: egui::Rect,
    #[cfg(test)]
    amoeba_rect: egui::Rect,
    #[cfg(test)]
    view_rects: Vec<(crate::camera::View, egui::Rect)>,
    #[cfg(test)]
    skybox_tile_rects: Vec<egui::Rect>,
}
impl Default for ViewerUi {
    fn default() -> Self {
        let context = egui::Context::default();
        context.set_theme(egui::Theme::Dark);
        let mut visuals = egui::Visuals::dark();
        // Owner 2026-11-26: lighter text everywhere.
        visuals.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(222, 226, 234);
        visuals.widgets.inactive.fg_stroke.color = Color32::from_rgb(232, 235, 242);
        visuals.widgets.hovered.fg_stroke.color = Color32::WHITE;
        visuals.widgets.active.fg_stroke.color = Color32::WHITE;
        visuals.widgets.open.fg_stroke.color = Color32::WHITE;
        visuals.weak_text_color = Some(Color32::from_rgb(158, 166, 182));
        visuals.panel_fill = Color32::from_rgb(26, 29, 35);
        visuals.window_fill = Color32::from_rgb(30, 33, 40);
        visuals.selection.bg_fill = Color32::from_rgb(100, 42, 49);
        visuals.selection.stroke = egui::Stroke::new(1., Color32::from_rgb(255, 205, 208));
        context.set_visuals(visuals);
        // Owner 2026-11-29: bolder hints after half a second.
        crate::hint::install(&context);
        let icons = crate::icons::Icons::load(&context);
        Self {
            icons,
            compare: None,
            curtain: 0.,
            #[cfg(test)]
            ruler_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            curtain_rows: 0,
            #[cfg(test)]
            mode_rects: Vec::new(),
            #[cfg(test)]
            slot_rects: Vec::new(),
            #[cfg(test)]
            compare_button_rect: egui::Rect::NOTHING,
            bottom_left_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            arrangement_rects: Vec::new(),
            #[cfg(test)]
            same_height_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            submode_rects: Vec::new(),
            #[cfg(test)]
            sync_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            clip_rects: Vec::new(),
            #[cfg(test)]
            cell_rects: Vec::new(),
            #[cfg(test)]
            highlight_rect: egui::Rect::NOTHING,
            context,
            input: None,
            show_tree: false,
            show_skeleton: true,
            skeleton_rect: egui::Rect::NOTHING,
            show_clips: true,
            clips_rect: egui::Rect::NOTHING,
            show_summary: true,
            textures: true,
            mr_maps: true,
            floor: Some(ad_render_vulkan::grid::FloorTheme::StudioGrid),
            last_floor: ad_render_vulkan::grid::FloorTheme::StudioGrid,
            environment: ad_render_vulkan::sky::Environment::DarkStudio,
            environment_light: false,
            environment_strength: 1.,
            skybox_name: None,
            skybox_path: None,
            skybox_width: ad_render_vulkan::ibl::DEFAULT_WIDTH,
            show_skybox: false,
            skybox_folder: None,
            skybox_library: Default::default(),
            skybox_hover: None,
            show_log: false,
            log_to_file: false,
            update: Default::default(),
            outline_on: true,
            outline_color: None,
            outline_width: ad_render_vulkan::outline::DEFAULT_WIDTH,
            hover_node: None,
            object_gizmo: None,
            context_menu: None,
            log_seen_warnings: 0,
            log_filter: String::new(),
            log_only_warnings: false,
            skybox_on: false,
            skybox_yaw: 0.,
            skybox_light: None,
            lamp_gizmo: None,
            lamp_icon: true,
            lamp_kelvin: 6500.,
            model_gizmo: None,
            model_gizmo_on: true,
            channel: ad_render_vulkan::lighting::Channel::Lit,
            bindings: crate::input::Bindings::default(),
            input_capture: None,
            input_conflict: None,
            bindings_changed: false,
            show_controls: false,
            wireframe: false,
            surface: Default::default(),
            shading_in_view: false,
            wireframe_supported: true,
            show_axes: false,
            shadows: true,
            shadow_strength: 0.7,
            show_bounds: false,
            skeleton_on: true,
            skeleton: None,
            joint_gizmo: None,
            joint_local_axes: true,
            joint_gizmo_size: 1.,
            joint_gizmo_on: true,
            scale_draft: None,
            gizmo_size: 1.,
            selection_frozen: false,
            agents: Default::default(),
            agent_client: None,
            agent_note: String::new(),
            joint_drag: None,
            model_turn: None,
            model_free_drag: None,
            strip_rect: egui::Rect::NOTHING,
            joint_turn: None,
            marquee: None,
            pointer_on_gizmo: false,
            gizmo_dragging: false,
            window_mode: WindowMode::Normal,
            frameless: false,
            window_place: None,
            card: Default::default(),
            vsync: true,
            cards: Vec::new(),
            card_in_use: String::new(),
            confirm_reset_view: false,
            previous_crash: None,
            open_logs: false,
            recovery: None,
            helper_overlay: None,
            placement: ad_document::Placement::IDENTITY,
            placement_draft: None,
            normal_maps: true,
            ao_maps: true,
            emission: true,
            lighting: ViewLighting::default(),
            menu: None,
            menu_anchor: egui::Rect::NOTHING,
            menu_buttons: Vec::new(),
            menu_group_width: 0.,
            tab: Tab::Health,
            work: Mode::Basic,
            playback: crate::rig_playback::Controls::default(),
            health_page: HealthPage::Analysis,
            carousels: Default::default(),
            parts: Default::default(),
            picture: Default::default(),
            materials: None,
            model_history: Ok(Vec::new()),
            #[cfg(test)]
            about: Vec::new(),
            #[cfg(test)]
            verdict: String::new(),
            scan: None,
            bone_map: None,
            motion: None,
            motion_running: false,
            scanning: None,
            exporting: false,
            #[cfg(test)]
            export_rect: egui::Rect::NOTHING,
            preview_anchor: None,
            side_edge: None,
            preview_out: false,
            #[cfg(test)]
            preview_section: None,
            lamp_hot: None,
            help: false,
            tree: SceneTree::default(),
            scene: egui::Rect::NOTHING,
            status: "Готов к открытию GLB".into(),
            status_warning: false,
            history: HistoryUi::default(),
            error: None,
            edit: EditUi::default(),
            #[cfg(test)]
            exit_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            open_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            apply_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            discard_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            undo_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            play_rect: egui::Rect::NOTHING,
            bar_rect: egui::Rect::NOTHING,
            rig_bar_rect: egui::Rect::NOTHING,
            basic_bar_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            basic_gizmo_rects: [egui::Rect::NOTHING; 2],
            #[cfg(test)]
            lamp_button_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            freeze_button_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            basic_place_rects: [egui::Rect::NOTHING; 2],
            #[cfg(test)]
            reset_view_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            crash_close_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            recover_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            discard_recovery_rect: egui::Rect::NOTHING,
            ui_scale: 1.,
            applied_scale: 1.,
            autoplay: true,
            auto_compare: false,
            status_style: StatusStyle::default(),
            status_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            auto_compare_rect: egui::Rect::NOTHING,
            fit: Default::default(),
            fit_uv: Vec::new(),
            focus_uv: None,
            focus_info: None,
            focus_color: FOCUS_COLOR,
            mode_params: false,
            #[cfg(test)]
            mode_params_rect: egui::Rect::NOTHING,
            morph_preview: None,
            can_clear: false,
            confirm_clear: false,
            compare_size_mode: Default::default(),
            #[cfg(test)]
            clear_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            clear_confirm_rect: egui::Rect::NOTHING,
            root_path: crate::root_motion::PathState {
                show: true,
                ..Default::default()
            },
            root_path_uv: None,
            corner_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            redo_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            preview_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            preview_rects: Vec::new(),
            #[cfg(test)]
            save_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            overwrite_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            queue_top_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            queue_start_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            reset_lighting_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            lamp_gizmo_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            model_gizmo_rects: Vec::new(),
            #[cfg(test)]
            mr_maps_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            normal_maps_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            ao_maps_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            emission_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            menu_rects: Vec::new(),
            #[cfg(test)]
            tab_rects: Vec::new(),
            #[cfg(test)]
            page_rects: Vec::new(),
            #[cfg(test)]
            tree_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            lamp_switch_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            lamp_handle_rects: Vec::new(),
            #[cfg(test)]
            skybox_button_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            bug_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            amoeba_rect: egui::Rect::NOTHING,
            #[cfg(test)]
            view_rects: Vec::new(),
            #[cfg(test)]
            skybox_tile_rects: Vec::new(),
        }
    }
}
impl ViewerUi {
    /// ADR-0075: the mode on screen.
    pub fn mode(&self) -> Mode {
        if self.compare.is_some() {
            Mode::Compare
        } else {
            self.work
        }
    }
    /// ADR-0075: a mode change ends every drag and hover of the viewport
    /// tools, so no handle stays held or lit in the next mode.
    pub fn end_mode_drags(&mut self) {
        self.joint_drag = None;
        self.model_turn = None;
        self.model_free_drag = None;
        self.marquee = None;
        self.object_gizmo = None;
        self.pointer_on_gizmo = false;
    }
}

impl ViewerUi {
    /// G key: hides the floor or brings back the last theme; true when shown.
    pub fn toggle_floor(&mut self) -> bool {
        self.floor = match self.floor {
            Some(theme) => {
                self.last_floor = theme;
                None
            }
            None => Some(self.last_floor),
        };
        self.floor.is_some()
    }
    /// Replaces the status line; `warning` marks a refusal or failure.
    pub fn set_status(&mut self, text: impl Into<String>, warning: bool) {
        self.status = text.into();
        self.status_warning = warning;
        crate::log::push(format!(
            "status{}: {}",
            if warning { " warning" } else { "" },
            self.status
        ));
    }
    pub fn attach(&mut self, window: &Window) {
        self.input = Some(egui_winit::State::new(
            self.context.clone(),
            egui::ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(4096),
        ));
    }
    pub fn on_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        self.input
            .as_mut()
            .is_some_and(|input| input.on_window_event(window, event).consumed)
    }
    /// ADR-0041 numeric placement: where the imported bottom centre moved
    /// (X/Y/Z), turn about Y and X in degrees and uniform scale, all about
    /// that point. Dragging or typing previews; releasing the field (or
    /// leaving it, or Enter) publishes one edit. «На пол» / «В центр» move
    /// the model's bottom to Y = 0 / its bottom centre above the origin.
    fn placement_fields_ui(
        &mut self,
        ui: &mut egui::Ui,
        bounds: ad_document::Bounds,
        source: ad_document::Bounds,
        actions: &mut Actions,
    ) {
        use crate::model_gizmo::Fields;
        use ad_document::Placement;
        let draft = self.placement_draft.unwrap_or(self.placement);
        let mut fields = Fields::of(draft, source);
        let before = fields;
        let extent = (0..3)
            .map(|a| source.max[a] - source.min[a])
            .fold(0f32, f32::max)
            .max(1e-6);
        let (mut changed, mut commit) = (false, false);
        // A wheel step over a field changes it by `step` and is one edit.
        let mut track = |ui: &egui::Ui,
                         r: egui::Response,
                         value: &mut f32,
                         step: f32,
                         range: std::ops::RangeInclusive<f32>| {
            let wheel = crate::accent::wheel_value(ui, &r, value, step, range);
            changed |= r.changed() || wheel;
            commit |= r.drag_stopped() || r.lost_focus() || wheel;
        };
        ui.horizontal(|ui| {
            ui.label("Сдвиг");
            for (axis, name) in ["X", "Y", "Z"].iter().enumerate() {
                let range = -Placement::MAX_TRANSLATION..=Placement::MAX_TRANSLATION;
                let r = ui.add(
                    egui::DragValue::new(&mut fields.offset[axis])
                        .prefix(format!("{name} "))
                        .speed(extent * 0.005)
                        .range(range.clone())
                        .max_decimals(4),
                )
                .hint("Куда сдвинута нижняя точка центра модели от исходного положения, в единицах файла. Тяните или введите число и нажмите Enter; отпускание — одна правка. Колёсико — шаг 1 % размера модели.");
                track(ui, r, &mut fields.offset[axis], extent * 0.01, range);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Поворот");
            let r = ui
                .add(
                    egui::DragValue::new(&mut fields.yaw)
                        .prefix("Y ")
                        .suffix(" град.")
                        .speed(0.5)
                        .range(-180.0..=180.0)
                        .max_decimals(2),
                )
                .hint(
                    "Поворот вокруг вертикальной оси (по горизонтали) от нижней точки центра. Колёсико — шаг 1°.",
                );
            track(ui, r, &mut fields.yaw, 1., -180.0..=180.0);
            let r = ui
                .add(
                    egui::DragValue::new(&mut fields.pitch)
                        .prefix("X ")
                        .suffix(" град.")
                        .speed(0.5)
                        .range(-89.9..=89.9)
                        .max_decimals(2),
                )
                .hint(
                    "Наклон вокруг горизонтальной оси X (по вертикали) от нижней точки центра. Колёсико — шаг 1°.",
                );
            track(ui, r, &mut fields.pitch, 1., -89.9..=89.9);
        });
        let scale_speed = (fields.scale * 0.005).max(1e-6);
        ui.horizontal(|ui| {
            let r = ui
                .add(
                    egui::DragValue::new(&mut fields.scale)
                        .prefix("Масштаб x")
                        .speed(scale_speed)
                        .range(Placement::MIN_SCALE..=Placement::MAX_SCALE)
                        .max_decimals(4),
                )
                .hint(
                    "Равномерный масштаб относительно исходного размера, от нижней точки центра. Колёсико — шаг 0.01.",
                );
            track(
                ui,
                r,
                &mut fields.scale,
                0.01,
                Placement::MIN_SCALE..=Placement::MAX_SCALE,
            );
            if ui
                .button("На пол")
                .hint("Поставить нижнюю точку модели на Y = 0")
                .clicked()
            {
                actions.place = Some(crate::model_gizmo::on_floor(self.placement, bounds));
            }
            if ui
                .button("В центр")
                .hint("Нижнюю точку центра модели — над началом координат (X = Z = 0)")
                .clicked()
            {
                actions.place = Some(crate::model_gizmo::centred(self.placement, bounds));
            }
        });
        if changed && fields != before {
            let target = fields.placement(draft, source);
            if target.valid() {
                self.placement_draft = Some(target);
                actions.place_preview = Some(target);
            }
        }
        if commit
            && let Some(target) = self.placement_draft.take()
            && target != self.placement
            && target.valid()
        {
            actions.place = Some(target);
        }
        if actions.place.is_some() {
            self.placement_draft = None;
        }
    }
    /// The «Модель» number fields hold an unpublished preview.
    pub fn editing_placement(&self) -> bool {
        self.placement_draft.is_some()
    }
    pub fn reset_placement_draft(&mut self) {
        self.placement_draft = None;
    }
    fn controls_ui(&mut self, ui: &mut egui::Ui) {
        use crate::input::Action;
        if let Some((action, slot, chord, owner)) = self.input_conflict {
            ui.colored_label(
                Color32::from_rgb(240, 180, 80),
                format!(
                    "«{}» уже назначено на «{}». Переназначить на «{}»?",
                    chord.name(),
                    owner.action.label(),
                    action.label()
                ),
            );
            ui.horizontal(|ui| {
                if crate::accent::decision(ui, crate::accent::Decision::Confirm, true, "Заменить")
                    .clicked()
                {
                    let _ = self.bindings.assign(action, slot, chord, true);
                    self.bindings_changed = true;
                    self.input_conflict = None;
                }
                if crate::accent::decision(ui, crate::accent::Decision::Cancel, true, "Отмена")
                    .clicked()
                {
                    self.input_conflict = None;
                }
            });
            ui.separator();
        }
        if let Some((action, _)) = self.input_capture {
            ui.colored_label(
                Color32::from_rgb(120, 190, 255),
                format!(
                    "«{}»: нажмите клавишу (с Ctrl/Shift/Alt при желании) или кнопку мыши, включая боковые. Esc — отмена.",
                    action.label()
                ),
            );
        } else {
            ui.weak(
                "Нажмите на поле, затем клавишу или кнопку мыши. Правая кнопка по полю — очистить.",
            );
        }
        egui::ScrollArea::vertical()
            .max_height(380.)
            .show(ui, |ui| {
                egui::Grid::new("bindings_grid")
                    .striped(true)
                    .num_columns(4)
                    .show(ui, |ui| {
                        for action in Action::ALL {
                            ui.label(action.label());
                            let slots = self.bindings.slots(action);
                            for (slot, chord) in slots.iter().enumerate() {
                                let capturing = self.input_capture == Some((action, slot));
                                let text = if capturing {
                                    "Нажмите...".to_owned()
                                } else {
                                    chord.map_or("—".into(), |c| c.name())
                                };
                                let response = ui.add(
                                    egui::Button::new(text)
                                        .selected(capturing)
                                        .min_size(egui::vec2(140., 0.)),
                                );
                                if response.clicked() {
                                    self.input_capture = Some((action, slot));
                                    self.input_conflict = None;
                                }
                                response.context_menu(|ui| {
                                    if ui.button("Очистить").clicked() {
                                        self.bindings.clear(action, slot);
                                        self.bindings_changed = true;
                                        ui.close();
                                    }
                                });
                            }
                            if ui
                                .small_button("Сброс")
                                .hint("Вернуть значения по умолчанию для этого действия")
                                .clicked()
                            {
                                self.bindings.reset(action);
                                self.bindings_changed = true;
                            }
                            ui.end_row();
                        }
                    });
            });
        ui.separator();
        if ui
            .checkbox(&mut self.bindings.invert_zoom, "Обратный зум колесом")
            .changed()
        {
            self.bindings_changed = true;
        }
        if ui.button("Сбросить всё").clicked() {
            self.bindings.reset_all();
            self.bindings_changed = true;
            self.input_capture = None;
        }
    }
    /// ADR-0042 helpers: world axes (negative halves dimmer) and the model's
    /// bounding box with its size, clipped to the viewport.
    fn helpers_ui(root: &egui::Ui, scene: egui::Rect, overlay: &crate::helpers::Overlay) {
        use crate::helpers::Kind;
        let at = |p: [f32; 2]| {
            egui::pos2(
                scene.min.x + p[0] * scene.width(),
                scene.min.y + p[1] * scene.height(),
            )
        };
        let axis = [
            Color32::from_rgb(232, 72, 72),
            Color32::from_rgb(96, 204, 96),
            Color32::from_rgb(80, 140, 240),
        ];
        let painter = root.painter().with_clip_rect(scene);
        let stroke = |kind: Kind| match kind {
            Kind::Axis(a) => egui::Stroke::new(1.5, axis[a]),
            Kind::Back(a) => egui::Stroke::new(1., axis[a].gamma_multiply(0.45)),
            Kind::Bounds => egui::Stroke::new(1., Color32::from_rgb(250, 214, 110)),
        };
        for (a, b, kind) in &overlay.lines {
            painter.line_segment([at(*a), at(*b)], stroke(*kind));
        }
        for (p, text, kind) in &overlay.labels {
            painter.text(
                at(*p) + egui::vec2(4., -4.),
                egui::Align2::LEFT_BOTTOM,
                text,
                egui::FontId::proportional(13.),
                stroke(*kind).color,
            );
        }
    }
    /// ADR-0041/0063 model gizmo: X (red), Y (green), Z (blue) arrows from
    /// the bottom centre move the model, the plane squares move it in two
    /// axes, the rings (or their knobs) turn it about X, Y and Z by the
    /// pointer's angle around the centre, the square at the centre scales
    /// it. One handle is hot at a time: arrows, knobs and the centre first,
    /// then a plane square under the pointer, then the nearest ring.
    fn model_gizmo_ui(
        &mut self,
        context: &egui::Context,
        root: &egui::Ui,
        gizmo: ModelGizmo,
        actions: &mut Actions,
    ) {
        use crate::gizmo_paint as gp;
        use crate::model_gizmo::Handle;
        let scene = self.scene;
        let at = |p: [f32; 2]| {
            egui::pos2(
                scene.min.x + p[0] * scene.width(),
                scene.min.y + p[1] * scene.height(),
            )
        };
        let pivot = at(gizmo.pivot);
        if !scene.shrink(10.).contains(pivot) {
            self.model_turn = None;
            self.model_free_drag = None;
            return;
        }
        // Released outside the window: the drag ends too.
        if self.model_free_drag.is_some()
            && context.pointer_hover_pos().is_none()
            && !context.input(|i| i.pointer.primary_down())
        {
            actions.model_drag_end = true;
            self.model_turn = None;
            self.model_free_drag = None;
        }
        let colors = [
            Color32::from_rgb(232, 72, 72),
            Color32::from_rgb(96, 204, 96),
            Color32::from_rgb(80, 140, 240),
        ];
        let painter = root.painter().with_clip_rect(scene);
        let pointer = context.pointer_hover_pos();
        // Fixed handles: arrow heads, ring knobs and the centre square.
        let mut handles = Vec::new();
        for (axis, end) in gizmo.ends.iter().enumerate() {
            if let Some(end) = end.map(at) {
                painter.line_segment([pivot, end], egui::Stroke::new(2.5, colors[axis]));
                let dir = (end - pivot).normalized();
                let grab = if (end - pivot).length() < 6. {
                    end
                } else {
                    end + dir * 7.
                };
                if scene.shrink(10.).contains(grab) {
                    handles.push((Handle::Axis(axis), grab, colors[axis]));
                }
            }
        }
        for (slot, axis) in crate::model_gizmo::RING_AXES.into_iter().enumerate() {
            if let Some(knob) = gizmo.knobs[slot].map(at)
                && scene.shrink(10.).contains(knob)
            {
                handles.push((Handle::Rotate(axis), knob, colors[axis]));
            }
        }
        handles.push((Handle::Scale, pivot, Color32::from_rgb(235, 235, 235)));
        let fixed_id = |h: Handle| egui::Id::new(("model_gizmo", format!("{h:?}")));
        let free_id = |h: Handle| egui::Id::new(("model_free", format!("{h:?}")));
        let free_handles = [
            Handle::Plane(0),
            Handle::Plane(1),
            Handle::Plane(2),
            Handle::Rotate(0),
            Handle::Rotate(1),
            Handle::Rotate(2),
        ];
        let fixed_busy = handles
            .iter()
            .any(|(h, _, _)| context.is_being_dragged(fixed_id(*h)));
        let on_fixed =
            pointer.is_some_and(|p| handles.iter().any(|(_, at, _)| at.distance(p) < 13.));
        let planes = gizmo.planes.map(|q| {
            let [a, b, c, d] = q;
            Some([at(a?), at(b?), at(c?), at(d?)])
        });
        let rings = gizmo.rings.map(|ring| ring.map(|p| p.map(at)));
        let ring_distance = |slot: usize, p: egui::Pos2| {
            let ring = &rings[slot];
            (0..ring.len())
                .filter_map(|i| match (ring[i], ring[(i + 1) % ring.len()]) {
                    (Some(a), Some(b)) => Some(segment_distance(p, a, b)),
                    _ => None,
                })
                .fold(f32::INFINITY, f32::min)
        };
        // The free handle that is hot: the dragged one, or the best under
        // the pointer when no fixed handle is there.
        // A drag keeps its handle until release, even when the pointer leaves
        // the square or ring.
        let hot_free = self
            .model_free_drag
            .or_else(|| {
                free_handles
                    .into_iter()
                    .find(|h| context.is_being_dragged(free_id(*h)))
            })
            .or_else(|| {
                let p = pointer.filter(|p| scene.contains(*p))?;
                if fixed_busy || on_fixed {
                    return None;
                }
                (0..3)
                    .find(|&i| planes[i].is_some_and(|q| gp::in_quad(p, &q)))
                    .map(Handle::Plane)
                    .or_else(|| {
                        crate::model_gizmo::RING_AXES
                            .into_iter()
                            .enumerate()
                            .map(|(slot, axis)| {
                                let points: Vec<_> =
                                    rings[slot].iter().flatten().copied().collect();
                                let d = ring_distance(slot, p);
                                (axis, d, gp::ring_score(d, gp::openness(&points)))
                            })
                            .filter(|(_, d, _)| *d < 8.)
                            .min_by(|a, b| a.2.total_cmp(&b.2))
                            .map(|(axis, _, _)| Handle::Rotate(axis))
                    })
            });
        for (i, quad) in planes.iter().enumerate() {
            if let Some(quad) = quad {
                let color = colors[gp::PLANE_NORMAL[i]];
                gp::plane(&painter, quad, color, hot_free == Some(Handle::Plane(i)));
            }
        }
        let turning = self.model_turn.map(|(axis, _)| axis);
        for (slot, axis) in crate::model_gizmo::RING_AXES.into_iter().enumerate() {
            let hot = hot_free == Some(Handle::Rotate(axis)) || turning == Some(axis);
            let color = if hot {
                colors[axis]
            } else {
                colors[axis].gamma_multiply(0.8)
            };
            let ring = &rings[slot];
            for i in 0..ring.len() {
                if let (Some(a), Some(b)) = (ring[i], ring[(i + 1) % ring.len()]) {
                    painter
                        .line_segment([a, b], egui::Stroke::new(if hot { 3. } else { 1.6 }, color));
                }
            }
        }
        self.pointer_on_gizmo |= hot_free.is_some() || on_fixed || fixed_busy;
        // The free grab follows the pointer. One area for the whole gizmo,
        // shown every frame: a new area is invisible in its first frame and
        // would miss a quick press.
        let grab = hot_free.zip(pointer);
        egui::Area::new(egui::Id::new("model_free_grab"))
            .order(egui::Order::Middle)
            .fixed_pos(grab.map_or(pivot, |g| g.1) - egui::vec2(10., 10.))
            .show(context, |ui| {
                if let Some((handle, p)) = grab {
                    let rect = egui::Rect::from_center_size(p, egui::vec2(20., 20.));
                    let response = ui.interact(rect, free_id(handle), egui::Sense::drag());
                    if response.drag_started_by(egui::PointerButton::Primary) {
                        self.model_free_drag = Some(handle);
                    }
                    if response.dragged_by(egui::PointerButton::Primary) {
                        self.model_free_drag = Some(handle);
                        let d = response.drag_delta();
                        match handle {
                            Handle::Rotate(axis) => {
                                let step = self.model_turn_step(axis, pivot, p, d);
                                if step != 0. {
                                    actions.model_ring_drag = Some((axis, step));
                                }
                            }
                            _ if d != egui::Vec2::ZERO => {
                                actions.model_drag =
                                    Some((handle, [d.x / scene.width(), d.y / scene.height()]));
                            }
                            _ => {}
                        }
                    }
                    if response.drag_stopped_by(egui::PointerButton::Primary)
                        || (self.model_free_drag.is_some()
                            && !ui.input(|i| i.pointer.primary_down()))
                    {
                        actions.model_drag_end = true;
                        self.model_turn = None;
                        self.model_free_drag = None;
                    }
                    response.hint(match handle {
                        Handle::Plane(0) => "Тяните квадрат — сдвиг в плоскости XY (вровень со стеной, смотрящей вдоль Z). Отпускание — одна правка (Ctrl+Z отменит).",
                        Handle::Plane(1) => "Тяните квадрат — сдвиг в плоскости YZ (вровень со стеной, смотрящей вдоль X). Отпускание — одна правка (Ctrl+Z отменит).",
                        Handle::Plane(_) => "Тяните квадрат — сдвиг по полу (X и Z, высота не меняется). Отпускание — одна правка (Ctrl+Z отменит).",
                        Handle::Rotate(0) => "Тяните по красному кольцу — наклон вокруг X. Чем дальше мышь от центра, тем точнее; угол виден у курсора.",
                        Handle::Rotate(2) => "Тяните по синему кольцу — наклон вокруг Z. Чем дальше мышь от центра, тем точнее; угол виден у курсора.",
                        _ => "Тяните по зелёному кольцу — поворот вокруг Y. Чем дальше мышь от центра, тем точнее; угол виден у курсора.",
                    });
                }
            });
        for (handle, position, color) in handles {
            let id = fixed_id(handle);
            egui::Area::new(id)
                .order(egui::Order::Middle)
                .fixed_pos(position - egui::vec2(11., 11.))
                .show(context, |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(22., 22.), egui::Sense::click_and_drag());
                    #[cfg(test)]
                    {
                        self.model_gizmo_rects.push((handle, rect));
                    }
                    let hot = response.hovered() || response.dragged_by(egui::PointerButton::Primary);
                    let painter = ui.painter();
                    let dark = egui::Stroke::new(1.5, Color32::from_rgb(24, 26, 32));
                    match handle {
                        Handle::Axis(axis) => {
                            let end = gizmo.ends[axis].map(at).unwrap_or(rect.center());
                            gp::arrow_head(painter, pivot, end, if hot { 9. } else { 7. }, color);
                        }
                        Handle::Rotate(_) => {
                            let r = if hot { 8.5 } else { 7. };
                            painter.circle_filled(rect.center(), r, Color32::from_rgb(24, 26, 32));
                            painter.circle_stroke(rect.center(), r, egui::Stroke::new(2.5, color));
                            painter.circle_filled(rect.center(), 2.5, color);
                        }
                        Handle::Scale | Handle::Plane(_) => {
                            let half = if hot { 7. } else { 5.5 };
                            let square =
                                egui::Rect::from_center_size(rect.center(), egui::vec2(half * 2., half * 2.));
                            painter.rect_filled(square, 1., color);
                            painter.rect_stroke(square, 1., dark, egui::StrokeKind::Outside);
                        }
                    }
                    // Owner 2026-12-16: the centre square sizes by the wheel,
                    // not by a drag.
                    if handle == Handle::Scale && response.hovered() {
                        let steps: f32 = ui.input(|i| {
                            i.events
                                .iter()
                                .map(|e| match e {
                                    egui::Event::MouseWheel { unit, delta, .. } => match unit {
                                        egui::MouseWheelUnit::Point => delta.y / 50.,
                                        _ => delta.y,
                                    },
                                    _ => 0.,
                                })
                                .sum()
                        });
                        if steps != 0. {
                            actions.scale_wheel = Some(steps);
                        }
                    }
                    if response.dragged_by(egui::PointerButton::Primary) && handle != Handle::Scale {
                        let d = response.drag_delta();
                        match handle {
                            Handle::Rotate(axis) => {
                                if let Some(p) = response.interact_pointer_pos() {
                                    let step = self.model_turn_step(axis, pivot, p, d);
                                    if step != 0. {
                                        actions.model_ring_drag = Some((axis, step));
                                    }
                                }
                            }
                            _ if d != egui::Vec2::ZERO => {
                                actions.model_drag =
                                    Some((handle, [d.x / scene.width(), d.y / scene.height()]));
                            }
                            _ => {}
                        }
                    }
                    if response.drag_stopped_by(egui::PointerButton::Primary) {
                        actions.model_drag_end = true;
                        self.model_turn = None;
                    }
                    let hint = match handle {
                        Handle::Axis(0) => "Тяните — сдвинуть модель по X. Отпускание — одна правка (Ctrl+Z отменит).",
                        Handle::Axis(1) => "Тяните — сдвинуть модель по Y. Отпускание — одна правка (Ctrl+Z отменит).",
                        Handle::Axis(_) => "Тяните — сдвинуть модель по Z. Отпускание — одна правка (Ctrl+Z отменит).",
                        Handle::Rotate(0) => "Тяните по кругу вокруг центра — наклонить модель вокруг оси X. Чем дальше мышь, тем точнее. Отпускание — одна правка (Ctrl+Z отменит).",
                        Handle::Rotate(2) => "Тяните по кругу вокруг центра — наклонить модель вокруг оси Z. Чем дальше мышь, тем точнее. Отпускание — одна правка (Ctrl+Z отменит).",
                        Handle::Rotate(_) => "Тяните по кругу вокруг центра — повернуть модель вокруг оси Y. Чем дальше мышь, тем точнее. Отпускание — одна правка (Ctrl+Z отменит).",
                        Handle::Plane(_) => "Тяните — сдвинуть модель в плоскости квадрата. Отпускание — одна правка (Ctrl+Z отменит).",
                        Handle::Scale => "Колёсико над квадратом: вверх — крупнее, вниз — мельче (шаг 10 %, от нижней точки центра); когда колёсико остановится — одна правка (Ctrl+Z отменит). Точно — ползунок «Размер» в «Параметрах». ПКМ — меню.",
                    };
                    let response = response.hint(hint);
                    if handle == Handle::Scale {
                        response.context_menu(|ui| {
                            if ui
                                .add_enabled(
                                    !self.placement.is_identity(),
                                    egui::Button::new("Сбросить положение модели"),
                                )
                                .clicked()
                            {
                                actions.model_reset = true;
                                ui.close();
                            }
                            if ui.button("Скрыть гизмо модели").clicked() {
                                self.model_gizmo_on = false;
                                ui.close();
                            }
                        });
                    }
                });
        }
        // The angle being turned, next to the pointer.
        if let (Some((axis, track)), Some(p)) = (self.model_turn, pointer) {
            let degrees = gizmo.turned.unwrap_or(0.).to_degrees();
            gp::turn_indicator(&painter, pivot, p, &track, degrees, colors[axis]);
        }
    }
    /// One pointer step of a ring or knob drag: the screen angle it turned
    /// around `pivot` (0 inside the dead zone). Starts the turn track at the
    /// pointer's previous position on the first step.
    fn model_turn_step(
        &mut self,
        axis: usize,
        pivot: egui::Pos2,
        p: egui::Pos2,
        d: egui::Vec2,
    ) -> f32 {
        if self.model_turn.is_none_or(|(a, _)| a != axis) {
            self.model_turn = crate::gizmo_paint::TurnTrack::new(pivot, p - d).map(|t| (axis, t));
        }
        match self.model_turn.as_mut() {
            Some((_, track)) => track.step(pivot, p),
            None => {
                // Grabbed inside the dead zone: start once the pointer leaves it.
                self.model_turn = crate::gizmo_paint::TurnTrack::new(pivot, p).map(|t| (axis, t));
                0.
            }
        }
    }
    /// ADR-0040 lamp gizmo over the viewport: a sun icon on a line from the
    /// model centre. Dragging it turns the lamp, right click opens its menu.
    /// Hidden when the lamp is outside the viewport.
    fn lamp_gizmo_ui(
        &mut self,
        context: &egui::Context,
        root: &egui::Ui,
        gizmo: LampGizmo,
        actions: &mut Actions,
    ) {
        let at = |p: [f32; 2]| {
            egui::pos2(
                self.scene.min.x + p[0] * self.scene.width(),
                self.scene.min.y + p[1] * self.scene.height(),
            )
        };
        let (lamp, center) = (at(gizmo.lamp), at(gizmo.center));
        let was = self.lamp_hot.take();
        if !self.scene.shrink(14.).contains(lamp) {
            return;
        }
        let scene = self.scene;
        if let Some(guides) = gizmo.guides.as_deref() {
            let painter = root.painter().with_clip_rect(scene);
            let path = |points: &[Option<[f32; 2]>], closed: bool, color: Color32| {
                let n = points.len();
                let last = if closed { n } else { n - 1 };
                for i in 0..last {
                    if let (Some(a), Some(b)) = (points[i], points[(i + 1) % n]) {
                        painter.line_segment([at(a), at(b)], egui::Stroke::new(1.5, color));
                    }
                }
            };
            let (azimuth_color, elevation_color) = (
                Color32::from_rgb(90, 200, 235),
                Color32::from_rgb(245, 160, 60),
            );
            match was {
                Some(LampPart::Azimuth) => path(&guides.orbit, true, azimuth_color),
                Some(LampPart::Elevation) => path(&guides.arc, false, elevation_color),
                Some(LampPart::Icon) => {
                    path(&guides.orbit, true, azimuth_color.gamma_multiply(0.45));
                    path(&guides.arc, false, elevation_color.gamma_multiply(0.45));
                }
                Some(LampPart::Distance) | None => {}
            }
            for (part, tangent, color, hint) in [
                (
                    LampPart::Azimuth,
                    guides.azimuth,
                    azimuth_color,
                    "Тяните — вести лампу по горизонтали вокруг модели (азимут); высота не меняется.",
                ),
                (
                    LampPart::Elevation,
                    guides.elevation,
                    elevation_color,
                    "Тяните — поднять или опустить лампу (высота); азимут не меняется.",
                ),
                (
                    LampPart::Distance,
                    guides.distance,
                    Color32::from_rgb(200, 120, 245),
                    "Тяните — приблизить или отдалить лампу (расстояние до модели); ближе — ярче.",
                ),
            ] {
                let Some(t) = tangent else {
                    continue;
                };
                let t_px = egui::vec2(t[0] * scene.width(), t[1] * scene.height());
                if !t_px.is_finite() || t_px.length() < 1e-4 {
                    continue;
                }
                let dir = t_px.normalized();
                let position = lamp + dir * 34.;
                if !scene.shrink(12.).contains(position) {
                    continue;
                }
                painter.line_segment(
                    [lamp + dir * 13., position - dir * 9.],
                    egui::Stroke::new(1.5, color.gamma_multiply(0.7)),
                );
                egui::Area::new(egui::Id::new(("lamp_handle", format!("{part:?}"))))
                    .order(egui::Order::Middle)
                    .fixed_pos(position - egui::vec2(11., 11.))
                    .show(context, |ui| {
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(22., 22.),
                            egui::Sense::click_and_drag(),
                        );
                        #[cfg(test)]
                        {
                            self.lamp_handle_rects.push((part, rect));
                        }
                        let hot =
                            response.hovered() || response.dragged_by(egui::PointerButton::Primary);
                        if hot {
                            self.lamp_hot = Some(part);
                        }
                        let size = if hot { 5.5 } else { 4.5 };
                        let painter = ui.painter();
                        painter.circle_filled(rect.center(), if hot { 4. } else { 3. }, color);
                        crate::diagnostic_ui::triangle(
                            painter,
                            rect.center() + dir * 6.,
                            size,
                            dir,
                            color,
                        );
                        crate::diagnostic_ui::triangle(
                            painter,
                            rect.center() - dir * 6.,
                            size,
                            -dir,
                            color,
                        );
                        if response.dragged_by(egui::PointerButton::Primary) {
                            let d = response.drag_delta();
                            let turn = crate::lamp::handle_turn([d.x, d.y], [t_px.x, t_px.y]);
                            if turn != 0. {
                                match part {
                                    LampPart::Azimuth => actions.lamp_turn = Some([turn, 0.]),
                                    LampPart::Distance => {
                                        actions.lamp_distance = Some(turn.clamp(-1., 1.));
                                    }
                                    _ => actions.lamp_turn = Some([0., turn]),
                                }
                            }
                        }
                        response.hint(hint);
                    });
            }
        }
        let [r, g, b] = self.lighting.color.map(|c| (c.clamp(0., 1.) * 255.) as u8);
        let color = Color32::from_rgb(r.max(60), g.max(60), b.max(60));
        root.painter().with_clip_rect(self.scene).line_segment(
            [center, lamp],
            egui::Stroke::new(1., Color32::from_rgba_unmultiplied(255, 214, 120, 110)),
        );
        egui::Area::new(egui::Id::new("lamp_gizmo"))
            .order(egui::Order::Middle)
            .fixed_pos(lamp - egui::vec2(14., 14.))
            .show(context, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(28., 28.), egui::Sense::click_and_drag());
                #[cfg(test)]
                {
                    self.lamp_gizmo_rect = rect;
                }
                let hot = response.hovered() || response.dragged_by(egui::PointerButton::Primary);
                if hot && self.lamp_hot.is_none() {
                    self.lamp_hot = Some(LampPart::Icon);
                }
                // ADR-0068 §7: the same sun as the lamp switch.
                if let Some(image) = self.icons.image(crate::icons::Icon::Sun, 28.) {
                    let side = if hot { 28. } else { 24. };
                    image.paint_at(
                        ui,
                        egui::Rect::from_center_size(rect.center(), egui::vec2(side, side)),
                    );
                } else {
                    let radius = if hot { 8. } else { 6. };
                    let painter = ui.painter();
                    let dark = egui::Stroke::new(1.5, Color32::from_rgb(40, 36, 24));
                    painter.circle_filled(rect.center(), radius, color);
                    painter.circle_stroke(rect.center(), radius, dark);
                    for i in 0..8 {
                        let a = i as f32 * std::f32::consts::FRAC_PI_4;
                        let v = egui::vec2(a.cos(), a.sin());
                        painter.line_segment(
                            [
                                rect.center() + v * (radius + 2.),
                                rect.center() + v * (radius + 5.),
                            ],
                            egui::Stroke::new(2., color),
                        );
                    }
                }
                if response.dragged_by(egui::PointerButton::Primary) {
                    let d = response.drag_delta();
                    if d != egui::Vec2::ZERO {
                        actions.lamp_drag = Some([d.x, d.y]);
                    }
                }
                let response = response.hint(
                    "Лампа. Тяните — повернуть свет вокруг модели; голубые стрелки — только по горизонтали, оранжевые — только по высоте; правая кнопка — меню.",
                );
                response.context_menu(|ui| {
                    if ui.button("Сбросить положение").clicked() {
                        self.lighting.direction =
                            ad_render_vulkan::lighting::DEFAULT_LAMP_DIRECTION;
                        ui.close();
                    }
                    if ui.button("Свет сверху").clicked() {
                        let (azimuth, _) = crate::lamp::angles(self.lighting.direction);
                        self.lighting.direction =
                            crate::lamp::from_angles(azimuth, crate::lamp::MAX_ELEVATION);
                        ui.close();
                    }
                    if ui.button("Свет от камеры").clicked() {
                        actions.lamp_from_camera = true;
                        ui.close();
                    }
                    ui.checkbox(&mut self.lighting.enabled, "Лампа включена");
                    ui.horizontal(|ui| {
                        ui.label("Цвет");
                        ui.color_edit_button_rgb(&mut self.lighting.color);
                    });
                    if ui
                        .add(
                            egui::Slider::new(&mut self.lamp_kelvin, 1500.0..=10000.0)
                                .text("Температура, K"),
                        )
                        .changed()
                    {
                        self.lighting.color = crate::lamp::kelvin_to_rgb(self.lamp_kelvin);
                    }
                    if ui.button("Белый свет").clicked() {
                        self.lighting.color = [1.; 3];
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Скрыть значок").clicked() {
                        self.lamp_icon = false;
                        ui.close();
                    }
                });
            });
    }
    /// Opens the right-click menu at a window position (pixels).
    pub fn open_context_menu(&mut self, x: f64, y: f64, node: Option<ad_document::NodeId>) {
        let scale = self.context.pixels_per_point() as f64;
        self.context_menu = Some((egui::pos2((x / scale) as f32, (y / scale) as f32), node));
        self.menu = None;
    }
    /// Viewport coordinates (0..1, y down) of a window position in pixels.
    /// Window pixel of a viewport position (0..1): the inverse of
    /// `viewport_uv` (smoke clicks).
    pub fn viewport_pixel(&self, uv: [f32; 2]) -> (f64, f64) {
        let scale = self.context.pixels_per_point() as f64;
        (
            (self.scene.min.x + uv[0] * self.scene.width()) as f64 * scale,
            (self.scene.min.y + uv[1] * self.scene.height()) as f64 * scale,
        )
    }
    /// ADR-0068 step 7: the comparison curtain is open (Compare only).
    pub fn curtain_open(&self) -> bool {
        self.curtain > 0.
    }
    /// Smoke: open or close the curtain (points).
    pub fn set_curtain(&mut self, width: f32) {
        self.curtain = width.max(0.);
    }
    pub fn viewport_uv(&self, x: f64, y: f64) -> Option<[f32; 2]> {
        let scale = self.context.pixels_per_point() as f64;
        let p = egui::pos2((x / scale) as f32, (y / scale) as f32);
        self.scene.contains(p).then(|| {
            [
                (p.x - self.scene.min.x) / self.scene.width(),
                (p.y - self.scene.min.y) / self.scene.height(),
            ]
        })
    }
    /// Viewport size in points (zero before the first layout).
    pub fn scene_size(&self) -> [f32; 2] {
        [self.scene.width().max(0.), self.scene.height().max(0.)]
    }
    /// A viewport point (0..1, y down) in window pixels.
    pub fn uv_px(&self, uv: [f32; 2]) -> [f64; 2] {
        let scale = f64::from(self.context.pixels_per_point());
        let p =
            self.scene.min + egui::vec2(uv[0] * self.scene.width(), uv[1] * self.scene.height());
        [f64::from(p.x) * scale, f64::from(p.y) * scale]
    }
    /// Viewport centre in window pixels.
    pub fn scene_centre_px(&self) -> [f64; 2] {
        let scale = f64::from(self.context.pixels_per_point());
        let c = self.scene.center();
        [f64::from(c.x) * scale, f64::from(c.y) * scale]
    }
    /// Like `viewport_uv`, also outside the viewport (selection box ends).
    pub fn viewport_uv_unclamped(&self, x: f64, y: f64) -> Option<[f32; 2]> {
        let scale = self.context.pixels_per_point() as f64;
        let (w, h) = (self.scene.width(), self.scene.height());
        (w > 0. && h > 0.).then(|| {
            [
                ((x / scale) as f32 - self.scene.min.x) / w,
                ((y / scale) as f32 - self.scene.min.y) / h,
            ]
        })
    }
    pub fn camera_at(&self, x: f64, y: f64) -> bool {
        let scale = self.context.pixels_per_point() as f64;
        let p = egui::pos2((x / scale) as f32, (y / scale) as f32);
        self.scene.contains(p) && !self.strip_rect.contains(p) && !self.status_rect.contains(p)
    }
    pub fn help(&mut self) {
        self.help = true;
    }
    pub fn dismiss_help(&mut self) {
        self.help = false;
        self.confirm_clear = false;
    }
    pub fn camera_height(&self) -> f32 {
        self.scene.height() * self.context.pixels_per_point()
    }
    pub fn frame(
        &mut self,
        window: &Window,
        asset: Option<&PreparedAsset>,
        loading: bool,
    ) -> (UiFrame, Actions) {
        let raw = self
            .input
            .as_mut()
            .expect("UI attached to window")
            .take_egui_input(window);
        let (output, scene, actions) = self.layout(raw, asset, loading);
        self.input
            .as_mut()
            .expect("UI attached to window")
            .handle_platform_output(window, output.platform_output);
        let pixels_per_point = output.pixels_per_point;
        let mut primitives = self.context.tessellate(output.shapes, pixels_per_point);
        let size = window.inner_size();
        let clip = egui::Rect::from_min_max(
            egui::Pos2::ZERO,
            egui::pos2(
                size.width as f32 / pixels_per_point,
                size.height as f32 / pixels_per_point,
            ),
        );
        for p in &mut primitives {
            p.clip_rect = p.clip_rect.intersect(clip);
        }
        primitives.retain(|p| p.clip_rect.is_positive());
        (
            UiFrame {
                primitives,
                textures: output.textures_delta,
                pixels_per_point,
                scene: ViewportRect::from_logical(
                    [scene.min.x, scene.min.y],
                    [scene.max.x, scene.max.y],
                    pixels_per_point,
                    &SurfaceSize {
                        width: size.width,
                        height: size.height,
                    },
                ),
            },
            actions,
        )
    }
    /// Owner 14.12: the repair preview slides out beside the card it was
    /// asked from, a strip of the card's colour under its title. The face
    /// holds the change, the check and the decision; «i» opens the rest.
    fn repair_preview(&mut self, context: &egui::Context, loading: bool, actions: &mut Actions) {
        let id = egui::Id::new("repair_preview");
        let Some(info) = self.edit.preview.clone() else {
            // Folded, so the next preview slides out again.
            crate::flyout::progress(context, id, false);
            // The anchor waits for the preview it was asked for and goes
            // when that preview closes.
            if std::mem::take(&mut self.preview_out) {
                self.preview_anchor = None;
            }
            #[cfg(test)]
            {
                self.preview_section = None;
            }
            return;
        };
        self.preview_out = true;
        let ready = !loading && self.edit.busy.is_none();
        let code = crate::edits::repair_label(info.kind);
        let screen = context.content_rect();
        let anchor = self.preview_anchor;
        let place = crate::flyout::Place {
            edge: self.side_edge.unwrap_or(screen.right() - 8.),
            top: anchor.map_or(screen.top() + 120., |a| a.top),
            side: crate::flyout::Side::Left,
        };
        let accent = anchor
            .and_then(|a| a.accent)
            .or(Some(Color32::from_rgb(128, 134, 139)));
        let mut open = true;
        let section = crate::flyout::slide(
            context,
            id,
            place,
            &mut open,
            &format!("Ремонт {code} · предпросмотр"),
            accent,
            |ui| {
                let vertices = matches!(
                    info.kind,
                    ad_heal::RepairKind::UnusedVertices | ad_heal::RepairKind::DuplicateVertices
                );
                let normals = matches!(
                    info.kind,
                    ad_heal::RepairKind::MissingNormals | ad_heal::RepairKind::ZeroNormals
                );
                let big = |text: String| {
                    egui::RichText::new(text)
                        .size(18.)
                        .strong()
                        .color(crate::accent::VALUE)
                };
                if normals {
                    ui.label(big(format!(
                        "Нормали: {} из {} вершин",
                        info.changed_normals, info.vertices_before
                    )));
                    ui.weak("Позиции, треугольники и остальные данные не меняются.");
                } else if vertices {
                    ui.label(big(format!(
                        "Вершины: было {}, станет {}",
                        info.vertices_before, info.vertices_after
                    )));
                    ui.weak(format!(
                        "удаляется {} · треугольники не меняются: {}",
                        info.vertices_before - info.vertices_after,
                        info.before
                    ));
                    if let Some((before, after)) = info.boundary_edges {
                        ui.label(format!(
                            "Граничные рёбра (G006): было {before}, станет {after}"
                        ));
                    }
                } else {
                    ui.label(big(format!(
                        "Треугольники: было {}, станет {}",
                        info.before, info.after
                    )));
                    ui.weak(format!("удаляется {}", info.before - info.after));
                }
                ui.add_space(2.);
                match (info.complete, info.target_left) {
                    (true, Some(0)) => ui.colored_label(
                        crate::accent::pastel::MINT,
                        format!("Проверено полным анализом: {code} в этом примитиве не останется."),
                    ),
                    (true, Some(n)) => ui.colored_label(
                        Color32::from_rgb(255, 190, 120),
                        format!("Проверено полным анализом: {code} останется: {n}."),
                    ),
                    _ => ui.colored_label(
                        Color32::from_rgb(255, 190, 120),
                        format!("Проверка результата неполная: отсутствие {code} не доказано."),
                    ),
                };
                // «i»: everything else, unshortened.
                let details_id = ui.id().with("details");
                let mut details = egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    details_id,
                    false,
                );
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    let shown = details.is_open();
                    let turn = match self.icons.image(crate::icons::Icon::Details, 24.) {
                        Some(image) => {
                            ui.add(egui::Button::image(image).frame(false).selected(shown))
                        }
                        None => ui.add(egui::Button::selectable(shown, "i")),
                    }
                    .hint(if shown {
                        "Свернуть подробности"
                    } else {
                        "Подробности: что именно меняется, сохранение, память"
                    });
                    if turn.clicked() {
                        details.toggle(ui);
                    }
                    let apply = crate::accent::decision(
                        ui,
                        crate::accent::Decision::Confirm,
                        ready,
                        "Применить",
                    )
                    .hint("Опубликовать правку целиком: индексы, история, анализ и сцена. Отменяется через «Отменить правку».");
                    let discard = crate::accent::decision(
                        ui,
                        crate::accent::Decision::Cancel,
                        true,
                        "Отмена",
                    )
                    .hint("Закрыть предпросмотр; модель не изменится.");
                    #[cfg(test)]
                    {
                        self.apply_rect = apply.rect;
                        self.discard_rect = discard.rect;
                    }
                    actions.apply |= apply.clicked();
                    actions.discard_preview |= discard.clicked();
                });
                details.show_body_unindented(ui, |ui| {
                    ui.separator();
                    ui.label(format!(
                        "Исходный примитив #{} · ссылок из узлов: {} (включая неактивные; это не число видимых копий).",
                        info.mesh.0, info.references
                    ));
                    ui.label(if vertices {
                        "Правка меняет общий примитив: все узлы, которые его используют, получат одинаковые вершины и индексы."
                    } else {
                        "Правка меняет общий примитив: все узлы, которые его используют, получат одинаковые индексы."
                    });
                    ui.weak(match info.kind {
                        ad_heal::RepairKind::DuplicateTriangles=>"Удаляются только точные повторы с тем же обходом; первый экземпляр, порядок и все атрибуты сохраняются.",
                        ad_heal::RepairKind::DegenerateTriangles=>"Удаляются только треугольники точно нулевой площади (повторяющийся индекс или три вершины на одной прямой); остальные треугольники, их порядок, вершины и атрибуты сохраняются. Освободившиеся вершины остаются (G003). У детали со скином или морф-целями удаляются только треугольники с повтором вершины: три разные вершины на прямой в покое могут раскрыться в позе анимации.",
                        ad_heal::RepairKind::UnusedVertices=>"Удаляются только вершины, на которые не ссылается ни один треугольник этого примитива. Порядок и все атрибуты оставшихся вершин сохраняются, индексы перенумеровываются. Другие примитивы с общим буфером вершин продолжают использовать прежние данные.",
                        ad_heal::RepairKind::MissingNormals=>"Нормали вычисляются по граням с учётом их площади, по индексам вершин: разрезанные швы остаются острыми. В копии GLB появится новый атрибут NORMAL.",
                        ad_heal::RepairKind::ZeroNormals=>"Заменяются только нулевые нормали; авторские нормали сохраняются без изменений. Новые значения вычисляются по граням с учётом их площади.",
                        ad_heal::RepairKind::DuplicateVertices=>"Объединяются только вершины, у которых совпадают все данные: позиция, нормаль, касательная, цвет и все UV. Треугольники переходят на первую такую вершину; швы с разными UV или нормалями остаются. Ремонт отклоняется, если топология примитива ухудшится.",
                    });
                    ui.label("Сохранение: результат совместим с проверенным экспортом копии GLB.");
                    ui.weak(format!(
                        "Копия GLB станет больше примерно на {:.1} КиБ: новые данные пишутся в конец файла, исходные данные остаются.",
                        info.appended_bytes as f64 / 1024.
                    ));
                    ui.weak(format!(
                        "Новая сцена на GPU: {:.1} МиБ геометрии; текстуры загружаются заново. Новые G006 после удаления треугольников — не обязательно новые дыры.",
                        info.geometry_bytes as f64 / 1048576.
                    ));
                });
            },
        );
        #[cfg(test)]
        {
            self.preview_section = section;
        }
        let _ = section;
        // «×» closes the preview like «Отмена».
        actions.discard_preview |= !open;
    }

    fn layout(
        &mut self,
        mut raw: egui::RawInput,
        asset: Option<&PreparedAsset>,
        loading: bool,
    ) -> (egui::FullOutput, egui::Rect, Actions) {
        let context = self.context.clone();
        self.pointer_on_gizmo = false;
        self.side_edge = None;
        self.picture.want = None;
        // Tab is the outline switch and Space plays / pauses the animation:
        // egui must not use them to move focus or press a focused button,
        // except inside a text field.
        if !context.egui_wants_keyboard_input() {
            raw.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::Tab | egui::Key::Space,
                        ..
                    }
                )
            });
        }
        // The side mouse buttons turn and move the camera (owner 2026-11-28):
        // the interface never sees them, so a gizmo under the pointer does
        // not take them as a drag.
        raw.events.retain(|event| {
            !matches!(
                event,
                egui::Event::PointerButton {
                    button: egui::PointerButton::Extra1 | egui::PointerButton::Extra2,
                    ..
                }
            )
        });
        let mut actions = Actions::default();
        // Interface scale: the setting wins over egui's own keyboard zoom
        // only when the setting itself changed.
        if (context.zoom_factor() - self.applied_scale).abs() > 1e-4 {
            self.ui_scale = context.zoom_factor().clamp(0.75, 2.);
        }
        self.ui_scale = self.ui_scale.clamp(0.75, 2.);
        if (self.ui_scale - context.zoom_factor()).abs() > 1e-4 {
            context.set_zoom_factor(self.ui_scale);
        }
        self.applied_scale = self.ui_scale;
        self.gizmo_dragging = context.dragged_id().is_some();
        let output=context.run_ui(raw,|root| {
            let width=root.max_rect().width();
            let height=root.max_rect().height();
            self.top_bar(root, width, loading, &mut actions);
            // ADR-0068: Compare has its slots and its own bottom block, and
            // none of the Basic panels, gizmos or the playback bar.
            let compare=self.compare.clone();
            let basic=compare.is_none();
            // ADR-0075: each mode draws and hit-tests only its own tools.
            let mode=self.mode();
            if let Some(view)=compare.as_ref() {
                self.compare_slots(root,view,&mut actions);
            }
            if let Some(view)=compare.as_ref() {
                self.compare_block(root,view,&mut actions);
            }
            if self.show_tree && mode==Mode::Basic {
                self.work_tree_panel(root);
            }
            // ADR-0075 step 2: the Rig mode's left block is the skeleton.
            self.skeleton_rect=egui::Rect::NOTHING;
            // The left block of Rig and Animation needs a wide window: the
            // viewport keeps room for the gizmo and the timeline.
            if self.show_skeleton && mode==Mode::Rig && width>=1200. {
                let panel=egui::Panel::left("skeleton_panel")
                    .default_size(330.)
                    .min_size(260.)
                    .max_size(570.)
                    .show(root, |ui| {
                        ui.add_space(4.);
                        let controls=self.playback;
                        rig_ui::skeleton_panel(ui,asset,controls,&mut actions);
                    });
                self.skeleton_rect=panel.response.rect;
            }
            // ADR-0075 step 3: the Animation mode's left block.
            self.clips_rect=egui::Rect::NOTHING;
            if self.show_clips && mode==Mode::Animation && width>=1200. {
                let panel=egui::Panel::left("clips_panel")
                    .default_size(330.)
                    .min_size(260.)
                    .max_size(570.)
                    .show(root, |ui| {
                        ui.add_space(4.);
                        let controls=self.playback;
                        rig_ui::clips_panel(ui,asset,controls,&mut actions);
                    });
                self.clips_rect=panel.response.rect;
            }
            if self.show_summary && width>=680. && basic {
                self.right_panel(root,asset,loading,&mut actions);
            }
            // Leave the central root area unclaimed by egui. A CentralPanel would
            // mark it as UI-owned and consume the viewport's mouse input.
            {
                self.scene=root.available_rect_before_wrap();
                if asset.is_some() && let Some(overlay)=self.helper_overlay.as_ref() {
                    Self::helpers_ui(root,self.scene,overlay);
                }
                if let Some((a,b,remove))=self.marquee {
                    let at=|p:[f32;2]| egui::pos2(self.scene.min.x+p[0]*self.scene.width(),self.scene.min.y+p[1]*self.scene.height());
                    let rect=egui::Rect::from_two_pos(at(a),at(b));
                    let color=if remove {Color32::from_rgb(255,120,90)} else {Color32::from_rgb(120,190,255)};
                    let painter=root.painter().with_clip_rect(self.scene);
                    painter.rect_filled(rect,0.,color.gamma_multiply(0.12));
                    painter.rect_stroke(rect,0.,egui::Stroke::new(1.,color),egui::StrokeKind::Inside);
                }
                if matches!(mode,Mode::Rig|Mode::Animation) && asset.is_some() && self.skeleton_on && let Some(overlay)=self.skeleton.take() {
                    self.skeleton_ui(&context,root,&overlay,asset.map(PreparedAsset::document),&mut actions);
                    self.skeleton=Some(overlay);
                }
                if mode==Mode::Rig && asset.is_some() && !self.fit_uv.is_empty() {
                    self.fit_ui(root);
                }
                if mode==Mode::Basic && asset.is_some() && self.focus_uv.is_some() {
                    self.focus_ui(root);
                }
                if mode==Mode::Animation && asset.is_some() && let Some(path)=self.root_path_uv.take() {
                    self.root_path_ui(root,&path);
                    self.root_path_uv=Some(path);
                }
                if matches!(mode,Mode::Rig|Mode::Animation) && asset.is_some() && let Some(gizmo)=self.joint_gizmo.take() {
                    self.joint_gizmo_ui(&context,root,&gizmo,&mut actions);
                    self.joint_gizmo=Some(gizmo);
                } else {
                    self.joint_drag=None;
                }
                // ADR-0068: the simplified gizmo of «Свободный» too.
                let free=compare.as_ref().is_some_and(|v| v.submode==crate::compare::SubMode::Free);
                if (mode==Mode::Basic || free) && asset.is_some() && self.model_gizmo_on && let Some(gizmo)=self.model_gizmo {
                    self.model_gizmo_ui(&context,root,gizmo,&mut actions);
                } else {
                    self.model_turn=None;
                    self.model_free_drag=None;
                }
                if asset.is_some() && self.lamp_icon && let Some(gizmo)=self.lamp_gizmo.clone() {
                    self.lamp_gizmo_ui(&context,root,gizmo,&mut actions);
                }
                if !(asset.is_some() && self.lamp_icon && self.lamp_gizmo.is_some()) {
                    self.lamp_hot=None;
                }
                self.pointer_on_gizmo |= self.lamp_hot.is_some();
                if mode==Mode::Basic || free {
                    self.freeze_frame(root);
                }
                // Owner 2026-12-09: the status line at the top of the viewport.
                self.status_line(&context,basic,loading,width,&mut actions);
                if basic {
                    if mode==Mode::Basic {
                        self.work_tree_strip(root,width);
                    } else {
                        self.strip_rect=egui::Rect::NOTHING;
                    }
                    self.corner_overlay(&context,width,loading,&mut actions);
                    // ADR-0075: the timeline is the Animation mode's bottom block.
                    if mode==Mode::Animation {
                        self.playback_bar(&context,asset,&mut actions);
                    } else {
                        self.bar_rect=egui::Rect::NOTHING;
                    }
                    if mode==Mode::Rig {
                        self.rig_bar(&context,asset);
                    } else {
                        self.rig_bar_rect=egui::Rect::NOTHING;
                    }
                    if mode==Mode::Basic {
                        self.basic_bar(&context,asset,&mut actions);
                    } else {
                        self.basic_bar_rect=egui::Rect::NOTHING;
                    }
                    self.compare_button(&context,&mut actions);
                } else {
                    if let Some(view)=compare.as_ref() {
                        self.viewport_labels(root,view);
                        self.chosen_ring(root,view);
                        self.comparison_curtain(&context,view,width);
                    }
                    // Owner 2026-12-16: «Свободный» chooses a model among
                    // others and drags it by the gizmo — the freeze too.
                    if free {
                        self.freeze_area(&context);
                    } else {
                        self.bottom_left_rect=egui::Rect::NOTHING;
                    }
                    self.strip_rect=egui::Rect::NOTHING;
                    self.corner_rect=egui::Rect::NOTHING;
                    self.bar_rect=egui::Rect::NOTHING;
                }
                if asset.is_none() {
                    let center=self.scene.center();
                    let (title,hint)=if basic {("Откройте модель","Ctrl+O или перетащите GLB в окно; несколько файлов — Compare")} else {("Multi Compare","Перетащите модели в окно или Ctrl+O · до 10 моделей")};
                    root.painter().text(center-egui::vec2(0.,16.),egui::Align2::CENTER_CENTER,title,egui::FontId::proportional(24.),Color32::from_rgb(220,224,232));
                    root.painter().text(center+egui::vec2(0.,22.),egui::Align2::CENTER_CENTER,hint,egui::FontId::proportional(14.),Color32::from_rgb(154,164,181));
                }
            }
            self.menu_popup(&context,height,asset,&mut actions);
            #[cfg(test)]
            self.skybox_tile_rects.clear();
            self.skybox_window(&context,&mut actions);
            self.log_window(&context);
            if std::mem::take(&mut self.open_logs) {
                actions.open_path = crate::log::default_folder();
            }
            self.update_window(&context,&mut actions);
            self.reset_view_question(&context,&mut actions);
            self.previous_crash_window(&context,&mut actions);
            if mode==Mode::Basic {
                self.context_menu_ui(&context,asset,&mut actions);
            }
            self.repair_preview(&context,loading,&mut actions);
            if self.history.open {
                let mut open=true;
                egui::Window::new("История ремонта").id(egui::Id::new("repair_history")).open(&mut open).resizable(true).default_size([620.,360.]).show(&context,|ui| {
                    ui.colored_label(Color32::from_rgb(255,190,120),"Записи описывают прошлые ремонты и проверки. Состояние текущей модели — только в окне «Диагностика».");
                    if !self.history.path.is_empty() {ui.weak(format!("Файл: {}",self.history.path));}
                    if let Some(error)=&self.history.error {ui.colored_label(Color32::from_rgb(255,173,173),error);}
                    if self.history.corrupt>0 {ui.colored_label(Color32::from_rgb(255,190,120),format!("Пропущено повреждённых записей: {}",self.history.corrupt));}
                    ui.checkbox(&mut self.history.only_session,"Только эта сессия");
                    egui::ScrollArea::vertical().max_height(240.).show(ui,|ui|{
                        let mut shown=0;
                        for (session,line) in &self.history.lines {
                            if self.history.only_session && !session {continue;}
                            ui.label(line);
                            shown+=1;
                        }
                        if shown==0 {ui.weak("Записей нет.");}
                    });
                    ui.separator();
                    if self.history.confirm_clear {
                        ui.horizontal(|ui| {
                            ui.label("Удалить всю историю ремонта?");
                            if crate::accent::decision(ui, crate::accent::Decision::Confirm, true, "Да, очистить").clicked() {actions.history_clear=true;self.history.confirm_clear=false;}
                            if crate::accent::decision(ui, crate::accent::Decision::Cancel, true, "Нет").clicked() {self.history.confirm_clear=false;}
                        });
                    } else if ui.add_enabled(!self.history.lines.is_empty(),egui::Button::new("Очистить историю…")).clicked() {
                        self.history.confirm_clear=true;
                    }
                });
                self.history.open&=open;
            }
            self.clear_dialog(&context, &mut actions);
            if self.show_controls {
                let mut open = true;
                egui::Window::new("Управление").id(egui::Id::new("input_bindings")).open(&mut open).resizable(true).default_size([560.,520.]).show(&context,|ui| {
                    self.controls_ui(ui);
                });
                if !open {
                    self.show_controls=false;
                    self.input_capture=None;
                    self.input_conflict=None;
                }
            }
            egui::Window::new("Справка").open(&mut self.help).resizable(true).show(&context,|ui| {
                ui.strong(concat!("AD RT-PT v", env!("CARGO_PKG_VERSION")));
                ui.label(format!("Открыть: {} или перетащить GLB в окно.",self.bindings.describe(crate::input::Action::Open)));
                ui.label(format!("{} — вращение; {} — перемещение; колесо — масштаб.",self.bindings.describe(crate::input::Action::Orbit),self.bindings.describe(crate::input::Action::Pan)));
                ui.label(format!("{} — вписать модель; {} — скрыть или вернуть пол; значок лампы во вьюпорте — тянуть, чтобы повернуть свет (его голубые стрелки — только по горизонтали, оранжевые — только по высоте), правая кнопка — меню лампы; стрелки X/Y/Z — сдвинуть модель, кольца — повернуть вокруг Y и X, квадрат — масштаб (каждое отпускание — одна правка, {} отменит); {} — отменить загрузку или подготовку правки; {} — справка.", self.bindings.describe(crate::input::Action::Fit), self.bindings.describe(crate::input::Action::ToggleFloor), self.bindings.describe(crate::input::Action::Undo), self.bindings.describe(crate::input::Action::Cancel), self.bindings.describe(crate::input::Action::Help)));
                ui.label("Все клавиши и кнопки мыши, включая боковые, можно переназначить: «Настройки», затем «Клавиши и мышь…».");
                ui.label("Верхние меню «Вид», «Освещение», «Сцена» и «Модель» открываются треугольником; разделы внутри сворачиваются. Лампочка рядом включает и выключает лампу.");
                ui.label("Ремонты G001–G005 и G012: вкладка «Здоровье», карточки в «Анализ и диагностика» (стрелки или свайп), затем «Предпросмотр ремонта…» и «Применить»; список и очередь — в «Ремонт». Undo и Redo — в правом нижнем углу вьюпорта (Ctrl+Z / Ctrl+Y).");
                ui.label("«Сохранить» (Ctrl+S) перезаписывает рабочий файл после подтверждения и проверки; «Сохранить копию…» (Ctrl+Shift+S) пишет проверенный GLB в новый файл. При закрытии или открытии другой модели с несохранёнными правками программа спросит, что делать.");
                ui.separator();ui.label("Выбор узла показывает сведения. Подсветка узлов появится позднее.");
                ui.label("Меню «Вид»: базовый вид или PBR с авторскими нормалями, металлом и шероховатостью. Экспозиция и свет меняют только просмотр. Сведения о модели — вкладка «Инфо».");
                ui.label("Цвет, металл/шероховатость, нормали, окклюзия и свечение: встроенные PNG/JPEG до 8 бит/канал с независимыми переключателями. AO затемняет заполняющий свет и свет окружения. Нормали используют авторские касательные либо приближённую UV-основу без MikkTSpace. Свечение не освещает соседние объекты, ореола нет. Скайбокс PNG/JPEG или HDR со включённым «Свет окружения» освещает модель (IBL); тени — от лампы. Обе стороны граней видимы.");
                ui.collapsing("Лицензии встроенных шрифтов",|ui| {
                    egui::ScrollArea::vertical().max_height(280.).show(ui,|ui| {
                        ui.label(include_str!("../../../assets/font-licenses.txt"));
                    });
                });
            });
        });
        (output, self.scene, actions)
    }
}

/// Distance from a point to a segment (screen points).
fn segment_distance(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0., 1.);
    (a + ab * t - p).length()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ad_render_vulkan::lighting::ShadingMode;
    fn raw(width: f32, height: f32) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, height),
            )),
            ..Default::default()
        }
    }
    #[test]
    fn panels_leave_viewport_and_tree_starts_hidden_at_compact_and_normal_sizes() {
        let mut ui = ViewerUi::default();
        assert!(!ui.show_tree);
        for (w, h) in [(1200., 760.), (320., 240.)] {
            let (out, rect, _) = ui.layout(raw(w, h), None, false);
            assert!(rect.width() > 100. && rect.height() > 100.);
            // Owner 2026-12-09: no bottom status bar — the viewport reaches
            // the window's bottom edge; the status line sits at its top.
            assert!(rect.top() >= 48. && rect.bottom() <= h);
            if w > 680. {
                assert!(rect.right() < w - 200.);
            }
            out.drop_without_applying_deltas();
        }
    }
    #[test]
    fn empty_viewport_leaves_pointer_for_camera_but_toolbar_captures_it() {
        let mut ui = ViewerUi::default();
        let (out, rect, _) = ui.layout(raw(1200., 760.), None, false);
        out.drop_without_applying_deltas();
        for (position, captured) in [(rect.center(), false), (egui::pos2(90., 24.), true)] {
            let mut input = raw(1200., 760.);
            input.events.push(egui::Event::PointerMoved(position));
            let (out, _, _) = ui.layout(input, None, false);
            assert_eq!(ui.context.egui_wants_pointer_input(), captured);
            out.drop_without_applying_deltas();
        }
    }
    #[test]
    fn camera_hit_test_tracks_egui_zoom_as_well_as_native_dpi() {
        let mut ui = ViewerUi::default();
        ui.context.set_zoom_factor(3.);
        let (out, rect, _) = ui.layout(raw(1200., 760.), None, false);
        let scale = out.pixels_per_point as f64;
        out.drop_without_applying_deltas();
        assert!(ui.camera_at(
            rect.center().x as f64 * scale,
            rect.center().y as f64 * scale
        ));
        assert!(!ui.camera_at(24. * scale, 24. * scale));
    }
    #[test]
    fn lighting_reset_keeps_pbr_mode_and_does_not_change_texture_view_or_asset() {
        let mut ui = ViewerUi {
            lighting: ViewLighting {
                mode: ShadingMode::DirectPbr,
                exposure_ev: 2.,
                key: 7.,
                fill: 0.8,
                direction: [0., 1., 0.],
                distance: 4.,
                color: [1., 0.5, 0.2],
                enabled: false,
            },
            textures: false,
            mr_maps: false,
            normal_maps: false,
            ao_maps: false,
            emission: false,
            menu: Some(TopMenu::Sky),
            ..Default::default()
        };
        let source = std::sync::Arc::<[u8]>::from(
            include_bytes!("../../../tests/fixtures/Pbr_Factors.glb").as_slice(),
        );
        let document = ad_formats::import_glb(
            source.clone(),
            "factors".into(),
            ad_document::DocumentId(1),
            ad_document::ImportLimits::default(),
            &ad_document::Cancellation::default(),
        )
        .unwrap();
        let snapshot = std::sync::Arc::new(
            document
                .snapshot(
                    ad_document::ImportLimits::default(),
                    &ad_document::Cancellation::default(),
                )
                .unwrap(),
        );
        let diagnostics = ad_analysis::analyze(
            &document,
            ad_analysis::Limits::default(),
            &ad_document::Cancellation::default(),
        );
        let stamp = document.stamp();
        let asset = PreparedAsset {
            session: std::sync::Arc::new(
                ad_commands::Session::new(
                    document,
                    ad_commands::HistoryLimits::default(),
                    ad_document::ImportLimits::default(),
                )
                .unwrap(),
            ),
            generation: crate::imports::Generation {
                snapshot,
                diagnostics,
                stamp,
            },
        };
        for _ in 0..3 {
            let (out, rect, _) = ui.layout(raw(1200., 1000.), Some(&asset), false);
            out.drop_without_applying_deltas();
            assert!(rect.width() > 100.);
        }
        let position = ui.reset_lighting_rect.center();
        assert!(ui.reset_lighting_rect.is_positive());
        for pressed in [true, false] {
            let mut input = raw(1200., 1000.);
            input.events = vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                },
            ];
            let (out, _, _) = ui.layout(input, Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        assert_eq!(
            ui.lighting,
            ViewLighting {
                mode: ShadingMode::DirectPbr,
                ..Default::default()
            }
        );
        assert!(!ui.textures);
        assert!(!ui.mr_maps);
        assert!(!ui.normal_maps);
        assert!(!ui.ao_maps);
        assert!(!ui.emission);
        assert!(std::sync::Arc::ptr_eq(asset.document().source(), &source));
        assert_eq!(asset.snapshot().fallback_normal_vertices, 6);
    }
    #[test]
    fn mr_switch_is_independent_of_color_texture_sampling() {
        let mut ui = ViewerUi {
            lighting: ViewLighting {
                mode: ShadingMode::DirectPbr,
                ..Default::default()
            },
            menu: Some(TopMenu::View),
            ..Default::default()
        };
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1200., 1000.), None, false);
            out.drop_without_applying_deltas();
        }
        let position = ui.mr_maps_rect.center();
        for pressed in [true, false] {
            let mut input = raw(1200., 1000.);
            input.events = vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                },
            ];
            let (out, _, _) = ui.layout(input, None, false);
            out.drop_without_applying_deltas();
        }
        assert!(!ui.mr_maps && ui.textures);
    }
    #[test]
    fn normal_switch_leaves_mr_and_color_sampling_independent() {
        let mut ui = ViewerUi {
            lighting: ViewLighting {
                mode: ShadingMode::DirectPbr,
                ..Default::default()
            },
            menu: Some(TopMenu::View),
            ..Default::default()
        };
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1200., 1000.), None, false);
            out.drop_without_applying_deltas();
        }
        let position = ui.normal_maps_rect.center();
        for pressed in [true, false] {
            let mut input = raw(1200., 1000.);
            input.events = vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                },
            ];
            let (out, _, _) = ui.layout(input, None, false);
            out.drop_without_applying_deltas();
        }
        assert!(!ui.normal_maps && ui.mr_maps && ui.textures);
    }
    #[test]
    fn ao_switch_leaves_other_material_channels_enabled() {
        let mut ui = ViewerUi {
            lighting: ViewLighting {
                mode: ShadingMode::DirectPbr,
                ..Default::default()
            },
            menu: Some(TopMenu::View),
            ..Default::default()
        };
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1200., 1000.), None, false);
            out.drop_without_applying_deltas();
        }
        let position = ui.ao_maps_rect.center();
        for pressed in [true, false] {
            let mut input = raw(1200., 1000.);
            input.events = vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                },
            ];
            let (out, _, _) = ui.layout(input, None, false);
            out.drop_without_applying_deltas();
        }
        assert!(!ui.ao_maps && ui.normal_maps && ui.mr_maps && ui.textures);
    }
    #[test]
    fn emission_switch_leaves_other_material_channels_enabled() {
        let mut ui = ViewerUi {
            lighting: ViewLighting {
                mode: ShadingMode::DirectPbr,
                ..Default::default()
            },
            menu: Some(TopMenu::View),
            ..Default::default()
        };
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1200., 1000.), None, false);
            out.drop_without_applying_deltas();
        }
        let position = ui.emission_rect.center();
        for pressed in [true, false] {
            let mut input = raw(1200., 1000.);
            input.events = vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                },
            ];
            let (out, _, _) = ui.layout(input, None, false);
            out.drop_without_applying_deltas();
        }
        assert!(!ui.emission && ui.ao_maps && ui.normal_maps && ui.mr_maps && ui.textures);
    }
    #[test]
    fn tabs_fill_the_right_block_and_health_has_analysis_and_repair_pages() {
        let mut ui = ViewerUi::default();
        assert_eq!(ui.tab, Tab::Health);
        let (out, _, _) = ui.layout(raw(1200., 1000.), None, false);
        out.drop_without_applying_deltas();
        let labels: Vec<_> = ui.tab_rects.iter().map(|(t, _)| *t).collect();
        assert!(labels.starts_with(&[Tab::Health, Tab::Info]));
        let info = ui.tab_rects[1].1;
        click(&mut ui, None, info, (1200., 1000.));
        assert_eq!(ui.tab, Tab::Info);
        let health = ui.tab_rects[0].1;
        click(&mut ui, None, health, (1200., 1000.));
        assert_eq!(ui.tab, Tab::Health);
        let repair = ui
            .page_rects
            .iter()
            .find(|(p, _)| *p == HealthPage::Repair)
            .unwrap()
            .1;
        click(&mut ui, None, repair, (1200., 1000.));
        assert_eq!(ui.health_page, HealthPage::Repair);
        // The right block is about one and a half times the former 260 px.
        let (out, rect, _) = ui.layout(raw(1200., 1000.), None, false);
        out.drop_without_applying_deltas();
        assert!(1200. - rect.right() >= 380., "{rect:?}");
    }
    #[test]
    fn compare_shows_ten_slots_without_the_basic_panels() {
        // ADR-0068: Basic has the «Compare» button and the right block.
        let mut ui = ViewerUi::default();
        let size = (1400., 900.);
        warm(&mut ui, None, size);
        assert!(ui.compare_button_rect.is_positive());
        assert!(!ui.tab_rects.is_empty());
        let button = ui.compare_button_rect;
        let actions = click(&mut ui, None, button, size);
        assert!(actions.compare_toggle);
        // Compare: two filled slots of ten, no tabs, no Work-Tree strip.
        let mut view = crate::compare::View {
            slots: (0..crate::compare::SLOTS).map(|_| None).collect(),
            shown: Some(0),
            queued: 1,
            submode: crate::compare::SubMode::Lineup,
            sync_cameras: false,
            arrangement: crate::compare::Arrangement::Line,
            same_height: false,
            highlight: false,
            stats: Vec::new(),
            chosen_ring: Vec::new(),
        };
        view.slots[0] = Some(crate::compare::SlotView {
            name: "Basic.glb".into(),
            basic: true,
            ..Default::default()
        });
        view.slots[3] = Some(crate::compare::SlotView {
            name: "Other.glb".into(),
            basic: false,
            clips: 2,
            clip: Some("Walk".into()),
            playing: false,
            hidden: false,
        });
        ui.compare = Some(view);
        ui.tab_rects.clear();
        let (out, scene, _) = ui.layout(raw(size.0, size.1), None, false);
        out.drop_without_applying_deltas();
        assert_eq!(ui.slot_rects.len(), crate::compare::SLOTS);
        assert!(ui.tab_rects.is_empty(), "no right block in Compare");
        assert!(!ui.strip_rect.is_positive());
        // Two rows of five under the top bar, above the viewport.
        let rows: std::collections::BTreeSet<i32> =
            ui.slot_rects.iter().map(|r| r.top() as i32).collect();
        assert_eq!(rows.len(), 2);
        assert!(ui.slot_rects.iter().all(|r| r.bottom() <= scene.top()));
        // The viewport takes the width of the closed side panels.
        assert!(scene.width() > size.0 - 20., "{scene:?}");
        let slot = ui.slot_rects[3];
        let actions = click(&mut ui, None, slot, size);
        assert_eq!(actions.compare_show, Some(3));
        // ADR-0068 step 5: the clip buttons of a model with clips, on top of
        // its slot (they do not choose the slot).
        let buttons: Vec<_> = ui
            .clip_rects
            .iter()
            .filter(|(s, _, _)| *s == 3)
            .map(|(_, step, rect)| (*step, *rect))
            .collect();
        assert_eq!(buttons.iter().map(|b| b.0).collect::<Vec<_>>(), [-1, 0, 1]);
        assert!(buttons.iter().all(|b| slot.contains_rect(b.1)));
        let actions = click(&mut ui, None, buttons[1].1, size);
        assert_eq!(actions.compare_clip, Some((3, 0)));
        assert_eq!(actions.compare_show, None);
        assert!(
            ui.clip_rects.iter().all(|(s, _, _)| *s == 3),
            "no buttons without clips"
        );
        // An empty slot does nothing.
        let empty = ui.slot_rects[5];
        let actions = click(&mut ui, None, empty, size);
        assert_eq!(actions.compare_show, None);
        // Owner 2026-12-01: the square at the left end opens the model in
        // Basic, the cross at the right end removes it; the clip buttons sit
        // left of the cross. The Basic slot's cross does nothing; empty
        // slots have neither.
        let cells = ui.cell_rects.clone();
        assert_eq!(cells.iter().map(|c| c.0).collect::<Vec<_>>(), [0, 3]);
        let (_, square, cross) = cells[1];
        assert!(slot.contains_rect(square) && slot.contains_rect(cross));
        assert!(square.right() < buttons[0].1.left());
        assert!(buttons[2].1.right() < cross.left());
        let actions = click(&mut ui, None, square, size);
        assert_eq!(actions.compare_open_basic, Some(3));
        assert_eq!(actions.compare_show, None);
        let actions = click(&mut ui, None, cross, size);
        assert_eq!(actions.compare_remove, Some(3));
        assert_eq!(actions.compare_show, None);
        let (_, basic_square, basic_cross) = cells[0];
        let actions = click(&mut ui, None, basic_cross, size);
        assert_eq!(actions.compare_remove, None, "the Basic model stays");
        let actions = click(&mut ui, None, basic_square, size);
        assert_eq!(actions.compare_open_basic, Some(0));
        // «В линейку»: arrangements and one height.
        let circle = ui
            .arrangement_rects
            .iter()
            .find(|(a, _)| *a == crate::compare::Arrangement::Circle)
            .unwrap()
            .1;
        let actions = click(&mut ui, None, circle, size);
        assert_eq!(
            actions.compare_arrangement,
            Some(crate::compare::Arrangement::Circle)
        );
        let height = ui.same_height_rect;
        let actions = click(&mut ui, None, height, size);
        assert_eq!(actions.compare_same_height, Some(true));
        let glow = ui.highlight_rect;
        let actions = click(&mut ui, None, glow, size);
        assert_eq!(actions.compare_highlight, Some(true));
        // «Вьюпорты»: chosen from the block; there, «Синхронная камера»
        // takes the place of the arrangements.
        let viewports = ui
            .submode_rects
            .iter()
            .find(|(m, _)| *m == crate::compare::SubMode::Viewports)
            .unwrap()
            .1;
        let actions = click(&mut ui, None, viewports, size);
        assert_eq!(
            actions.compare_submode,
            Some(crate::compare::SubMode::Viewports)
        );
        if let Some(view) = ui.compare.as_mut() {
            view.submode = crate::compare::SubMode::Viewports;
        }
        warm(&mut ui, None, size);
        assert!(ui.arrangement_rects.is_empty());
        let sync = ui.sync_rect;
        let actions = click(&mut ui, None, sync, size);
        assert_eq!(actions.compare_sync, Some(true));
        // «Свободный» is chosen the same way.
        let free = ui
            .submode_rects
            .iter()
            .find(|(m, _)| *m == crate::compare::SubMode::Free)
            .unwrap()
            .1;
        let actions = click(&mut ui, None, free, size);
        assert_eq!(actions.compare_submode, Some(crate::compare::SubMode::Free));
        // ADR-0068 step 7: the ruler opens the curtain with the table.
        assert!(!ui.curtain_open());
        let ruler = ui.ruler_rect;
        click(&mut ui, None, ruler, size);
        assert!(ui.curtain_open());
        if let Some(view) = ui.compare.as_mut() {
            view.stats = vec![crate::compare::ModelStats {
                slot: 3,
                name: "Other.glb".into(),
                draw_calls: 5,
                ..Default::default()
            }];
        }
        warm(&mut ui, None, size);
        assert_eq!(ui.curtain_rows, 16);
        let ruler = ui.ruler_rect;
        click(&mut ui, None, ruler, size);
        assert!(!ui.curtain_open(), "a second click closes it");
        // The Basic mode button asks to go back.
        let basic = ui
            .mode_rects
            .iter()
            .find(|(m, _)| *m == Mode::Basic)
            .unwrap()
            .1;
        let actions = click(&mut ui, None, basic, size);
        assert_eq!(actions.mode, Some(Mode::Basic));
    }
    #[test]
    fn basic_tabs_fit_the_narrowest_right_block() {
        // ADR-0068 §7 / ADR-0075: Basic's three tabs and «Скрыть» stay
        // inside the block at its minimum width (Rigging became modes).
        let mut ui = ViewerUi::default();
        let (out, _, _) = ui.layout(raw(900., 800.), None, false);
        out.drop_without_applying_deltas();
        let tabs: Vec<_> = ui.tab_rects.iter().map(|(t, _)| *t).collect();
        assert_eq!(tabs, [Tab::Health, Tab::Info, Tab::Params]);
        let params = ui.tab_rects[2].1;
        assert!(params.right() <= 900., "{params:?}");
        click(&mut ui, None, params, (900., 800.));
        assert_eq!(ui.tab, Tab::Params);
        // Every tab sits on one row.
        let y = ui.tab_rects[0].1.center().y;
        assert!(
            ui.tab_rects
                .iter()
                .all(|(_, r)| (r.center().y - y).abs() < 1.)
        );
        // The open tab is wider: it shows its name next to the icon.
        let (out, _, _) = ui.layout(raw(900., 800.), None, false);
        out.drop_without_applying_deltas();
        assert!(ui.tab_rects[2].1.width() > ui.tab_rects[0].1.width() + 20.);
    }
    #[test]
    fn menus_open_with_their_triangle_button_and_close_outside() {
        let mut ui = ViewerUi::default();
        let size = (1900., 900.);
        warm(&mut ui, None, size);
        let mut menus = ui.menu_rects.clone();
        menus.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
        let order: Vec<_> = menus.iter().map(|(m, _)| *m).collect();
        assert_eq!(
            order,
            [
                TopMenu::Settings,
                TopMenu::View,
                TopMenu::Shading,
                TopMenu::Grid,
                TopMenu::Exposure,
                TopMenu::Scene,
                TopMenu::Sky,
                TopMenu::Model
            ]
        );
        let rect_of = |m: TopMenu| menus.iter().find(|(x, _)| *x == m).unwrap().1;
        // The view group sits in the right part, ending at the viewport edge.
        assert!(
            rect_of(TopMenu::View).left() > ui.open_rect.right(),
            "{menus:?}"
        );
        let end = ui.amoeba_rect.right();
        assert!(
            end <= ui.scene.right() && end > ui.scene.right() - 30.,
            "{end} {:?}",
            ui.scene
        );
        let view = rect_of(TopMenu::View);
        click(&mut ui, None, view, size);
        assert_eq!(ui.menu, Some(TopMenu::View));
        // Another menu button switches menus.
        let exposure = rect_of(TopMenu::Exposure);
        click(&mut ui, None, exposure, size);
        assert_eq!(ui.menu, Some(TopMenu::Exposure));
        // A press in the viewport closes the menu.
        let (out, rect, _) = ui.layout(raw(size.0, size.1), None, false);
        out.drop_without_applying_deltas();
        let empty = egui::Rect::from_center_size(
            rect.right_bottom() - egui::vec2(300., 120.),
            egui::vec2(2., 2.),
        );
        click(&mut ui, None, empty, size);
        assert_eq!(ui.menu, None);
        // Settings holds the controls window.
        let settings = rect_of(TopMenu::Settings);
        click(&mut ui, None, settings, size);
        assert_eq!(ui.menu, Some(TopMenu::Settings));
    }
    #[test]
    fn skybox_window_lists_the_folder_and_a_preview_click_opens_the_panorama() {
        let dir = std::env::temp_dir().join(format!("ad-sky-window-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut hdr = b"#?RADIANCE
FORMAT=32-bit_rle_rgbe

-Y 8 +X 16
"
        .to_vec();
        for _ in 0..8 * 16 {
            hdr.extend([128, 160, 255, 129]);
        }
        for name in ["one.hdr", "two.hdr"] {
            std::fs::write(dir.join(name), &hdr).unwrap();
        }
        let mut ui = ViewerUi {
            skybox_folder: Some(dir.clone()),
            ..Default::default()
        };
        let size = (1900., 1000.);
        warm(&mut ui, None, size);
        let button = ui.skybox_button_rect;
        assert!(button.is_positive());
        click(&mut ui, None, button, size);
        assert!(ui.show_skybox);
        assert_eq!(ui.skybox_library.entries.len(), 2);
        warm(&mut ui, None, size);
        assert_eq!(ui.skybox_tile_rects.len(), 2);
        let tile = ui.skybox_tile_rects[1];
        warm(&mut ui, None, size);
        let actions = click(&mut ui, None, tile, size);
        assert_eq!(actions.skybox_open, Some(dir.join("two.hdr")));
        // Help moved to the settings menu: no top-bar «Справка».
        ui.menu = Some(TopMenu::Settings);
        warm(&mut ui, None, size);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn tab_does_not_walk_the_menus_and_settings_offer_window_modes_and_exit() {
        let mut ui = ViewerUi::default();
        let size = (1600., 900.);
        warm(&mut ui, None, size);
        for _ in 0..3 {
            let mut input = raw(size.0, size.1);
            input.events = vec![egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }];
            let (out, _, _) = ui.layout(input, None, false);
            out.drop_without_applying_deltas();
        }
        assert!(
            ui.context.memory(|m| m.focused()).is_none(),
            "Tab must not focus the top menus"
        );
        ui.menu = Some(TopMenu::Settings);
        warm(&mut ui, None, size);
        assert!(ui.exit_rect.is_positive(), "Settings has «Выход»");
        let exit = ui.exit_rect;
        let actions = click(&mut ui, None, exit, size);
        assert!(actions.exit);
        assert_eq!(ui.window_mode, WindowMode::Normal);
        assert_eq!(
            WindowMode::from_key("fullscreen"),
            Some(WindowMode::Fullscreen)
        );
        assert_eq!(WindowMode::from_key("big"), None);
        assert_eq!(WindowMode::from_key("borderless"), Some(WindowMode::Normal));
        assert_eq!(WindowMode::from_key("maximized"), Some(WindowMode::Normal));
    }
    #[test]
    fn view_buttons_choose_camera_views_and_the_bug_opens_the_log() {
        let mut ui = ViewerUi::default();
        let size = (1600., 900.);
        warm(&mut ui, None, size);
        let views: Vec<_> = ui.view_rects.iter().map(|(v, _)| *v).collect();
        assert_eq!(views, crate::camera::View::ALL);
        // The view buttons sit left of Undo/Redo in the bottom-right corner.
        let top = ui.view_rects[4].1;
        assert!(
            top.right() < ui.undo_rect.left()
                && (top.center().y - ui.undo_rect.center().y).abs() < 2.
        );
        let actions = click(&mut ui, None, top, size);
        assert_eq!(actions.camera_view, Some(crate::camera::View::Top));
        assert!(ui.undo_rect.width() < 50., "Undo is an icon now");
        // Owner 2026-12-09: the log button ends the status line at the top.
        let bug = ui.bug_rect;
        assert!(
            bug.is_positive() && ui.status_rect.contains_rect(bug) && bug.top() < 120.,
            "{bug:?} {:?}",
            ui.status_rect
        );
        click(&mut ui, None, bug, size);
        assert!(ui.show_log);
        crate::log::push("test line for the log window");
        warm(&mut ui, None, size);
    }
    /// Owner 2026-12-09: the status line sits at the top of the viewport,
    /// right of «Work-Tree» (no grey strip behind it) and left of the right
    /// block; the camera ignores the pointer over it; its style is kept in
    /// the view settings; the backing can be switched off.
    #[test]
    fn the_status_line_sits_at_the_top_and_keeps_its_style() {
        let mut ui = ViewerUi::default();
        let size = (1600., 900.);
        ui.set_status("Открыт Twin_Cubes.glb", false);
        warm(&mut ui, None, size);
        let line = ui.status_rect;
        assert!(line.is_positive(), "{line:?}");
        assert!(line.top() >= super::panels::TOP_BAR && line.top() < super::panels::TOP_BAR + 20.);
        assert!(line.left() > ui.tree_rect.right(), "right of Work-Tree");
        assert!(line.right() <= ui.scene.right(), "inside the viewport");
        assert!(ui.strip_rect.width() < 160., "only the button, no strip");
        let scale = ui.context.pixels_per_point() as f64;
        let c = line.center();
        assert!(!ui.camera_at(c.x as f64 * scale, c.y as f64 * scale));
        // Larger text makes a taller line.
        ui.status_style.font_size = 22.;
        warm(&mut ui, None, size);
        assert!(ui.status_rect.height() > line.height());
        // Style and «авто-Compare» are saved and read back.
        ui.status_style = StatusStyle {
            backing: false,
            opacity: 0.4,
            color: [10, 60, 120],
            font_size: 18.,
        };
        ui.auto_compare = true;
        let saved = ui.view_settings();
        let mut back = ViewerUi::default();
        let mut warnings = Vec::new();
        back.apply_view_settings(&saved, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back.status_style, ui.status_style);
        assert!(back.auto_compare);
        // Out-of-range values keep the defaults and are reported.
        let mut bad = saved.clone();
        bad["status_bar"]["opacity"] = serde_json::json!(3.0);
        bad["status_bar"]["color"] = serde_json::json!([1, 2]);
        let mut other = ViewerUi::default();
        other.apply_view_settings(&bad, &mut warnings);
        assert_eq!(other.status_style.opacity, StatusStyle::default().opacity);
        assert_eq!(other.status_style.color, StatusStyle::default().color);
        assert!(!warnings.is_empty());
    }
    /// Owner 2026-12-09: «авто-Compare» is off by default; its button next to
    /// the mode buttons switches it.
    #[test]
    fn the_auto_compare_button_switches_and_starts_off() {
        let mut ui = ViewerUi::default();
        assert!(!ui.auto_compare);
        let size = (1600., 900.);
        warm(&mut ui, None, size);
        let button = ui.auto_compare_rect;
        let compare = ui
            .mode_rects
            .iter()
            .find(|m| m.0 == Mode::Compare)
            .unwrap()
            .1;
        assert!(button.is_positive() && button.left() >= compare.right());
        let actions = click(&mut ui, None, button, size);
        assert!(ui.auto_compare && actions.auto_compare_changed);
        let actions = click(&mut ui, None, button, size);
        assert!(!ui.auto_compare && actions.auto_compare_changed);
    }
    #[test]
    fn work_tree_strip_opens_the_left_block_and_the_eye_hides_a_node() {
        let asset = fixture("Twin_Cubes.glb");
        let mut ui = ViewerUi::default();
        ui.tree.replace(asset.document());
        let size = (1600., 900.);
        warm(&mut ui, Some(&asset), size);
        let (out, closed, _) = ui.layout(raw(size.0, size.1), Some(&asset), false);
        out.drop_without_applying_deltas();
        let button = ui.tree_rect;
        assert!(button.top() >= 48. && button.left() < 20., "{button:?}");
        click(&mut ui, Some(&asset), button, size);
        assert!(ui.show_tree);
        warm(&mut ui, Some(&asset), size);
        let (out, open, _) = ui.layout(raw(size.0, size.1), Some(&asset), false);
        out.drop_without_applying_deltas();
        // The left block mirrors the right one: about 390 points wide.
        assert!(open.left() - closed.left() > 300., "{closed:?} {open:?}");
        assert!(ui.tree.hidden.is_empty());
    }
    #[test]
    fn right_click_menu_offers_object_gizmo_delete_and_view_submenus() {
        let asset = fixture("Twin_Cubes.glb");
        let mut ui = ViewerUi::default();
        ui.tree.replace(asset.document());
        let size = (1400., 900.);
        warm(&mut ui, Some(&asset), size);
        ui.open_context_menu(500., 400., Some(ad_document::NodeId(1)));
        warm(&mut ui, Some(&asset), size);
        let area = ui
            .context
            .memory(|m| m.area_rect(egui::Id::new("viewport_context_menu")))
            .unwrap();
        assert!(
            area.contains(egui::pos2(510., 410.)) && area.height() > 150.,
            "{area:?}"
        );
        // «Gizmo» is the first button under the name.
        let gizmo = egui::Rect::from_center_size(
            egui::pos2(area.left() + 60., area.top() + 40.),
            egui::vec2(2., 2.),
        );
        click(&mut ui, Some(&asset), gizmo, size);
        assert_eq!(ui.object_gizmo, Some(ad_document::NodeId(1)));
        assert!(ui.context_menu.is_none(), "a choice closes the menu");
        // A press outside closes it; Esc too.
        ui.open_context_menu(500., 400., None);
        warm(&mut ui, Some(&asset), size);
        let outside = egui::Rect::from_center_size(egui::pos2(900., 700.), egui::vec2(2., 2.));
        click(&mut ui, Some(&asset), outside, size);
        assert!(ui.context_menu.is_none());
    }
    /// Each menu shows all its items at once, also after switching menus.
    #[test]
    fn every_menu_unfolds_to_its_full_height_without_scrolling() {
        let asset = fixture("Pbr_Factors.glb");
        let mut ui = ViewerUi::default();
        let size = (1900., 1000.);
        warm(&mut ui, Some(&asset), size);
        let mut rounds = [Vec::new(), Vec::new()];
        for heights in &mut rounds {
            for menu in [
                TopMenu::Settings,
                TopMenu::View,
                TopMenu::Grid,
                TopMenu::Exposure,
                TopMenu::Scene,
                TopMenu::Sky,
                TopMenu::Model,
            ] {
                ui.menu = Some(menu);
                warm(&mut ui, Some(&asset), size);
                let area = ui
                    .context
                    .memory(|m| m.area_rect(egui::Id::new(("top_menu", menu))))
                    .unwrap();
                assert!(area.height() > 30., "{menu:?}: {area:?}");
                heights.push((menu, area.height()));
            }
        }
        // Same height the second time round: no size left from another menu.
        assert_eq!(rounds[0], rounds[1]);
        // «Сцена» shows the whole floor list (about 18 points per radio).
        let scene = rounds[0]
            .iter()
            .find(|(m, _)| *m == TopMenu::Scene)
            .unwrap()
            .1;
        let floors = ad_render_vulkan::grid::FloorTheme::ALL.len() + 1;
        assert!(scene > floors as f32 * 16., "{scene}");
    }
    #[test]
    fn lamp_switch_toggles_the_lamp_and_tree_unfolds_from_its_button() {
        let mut ui = ViewerUi::default();
        assert!(ui.lighting.enabled && !ui.show_tree);
        let (out, _, _) = ui.layout(raw(1200., 900.), None, false);
        out.drop_without_applying_deltas();
        let lamp = ui.lamp_switch_rect;
        assert!(lamp.is_positive());
        click(&mut ui, None, lamp, (1200., 900.));
        assert!(!ui.lighting.enabled);
        click(&mut ui, None, lamp, (1200., 900.));
        assert!(ui.lighting.enabled);
        let tree = ui.tree_rect;
        assert!(
            tree.is_positive() && tree.top() >= 48. && tree.left() < 40.,
            "{tree:?}"
        );
        click(&mut ui, None, tree, (1200., 900.));
        assert!(ui.show_tree);
        // Undo/Redo sit in the viewport's bottom-right corner.
        let (out, rect, _) = ui.layout(raw(1200., 900.), None, false);
        out.drop_without_applying_deltas();
        assert!(ui.redo_rect.right() <= rect.right() && ui.redo_rect.right() > rect.right() - 40.);
        assert!(
            ui.undo_rect.bottom() <= rect.bottom() && ui.undo_rect.bottom() > rect.bottom() - 40.
        );
        assert!(ui.undo_rect.right() <= ui.redo_rect.left());
    }
    #[test]
    fn shading_has_its_own_menu_on_wide_windows_and_sits_in_view_when_narrow() {
        use ad_render_vulkan::lighting::SurfaceShading;
        let mut wide = ViewerUi::default();
        warm(&mut wide, None, (1900., 900.));
        assert!(wide.menu_rects.iter().any(|(m, _)| *m == TopMenu::Shading));
        wide.menu = Some(TopMenu::Shading);
        // A new popup is measured invisibly in its first frame.
        warm(&mut wide, None, (1900., 900.));
        let (out, _, _) = wide.layout(raw(1900., 900.), None, false);
        let text = format!("{:?}", out.shapes);
        out.drop_without_applying_deltas();
        assert!(text.contains("Flat") && text.contains("Hybrid") && text.contains("Каркас"));
        assert!(text.contains("· W"), "the wireframe key is shown");
        // Narrow: no separate button; «Вид» starts with the same choices.
        let mut narrow = ViewerUi::default();
        warm(&mut narrow, None, (1200., 760.));
        assert!(
            !narrow
                .menu_rects
                .iter()
                .any(|(m, _)| *m == TopMenu::Shading)
        );
        narrow.menu = Some(TopMenu::View);
        // A new popup is measured invisibly in its first frame.
        warm(&mut narrow, None, (1200., 760.));
        let (out, _, _) = narrow.layout(raw(1200., 760.), None, false);
        let text = format!("{:?}", out.shapes);
        out.drop_without_applying_deltas();
        assert!(text.contains("Smooth") && text.contains("Flat"));
        assert_eq!(narrow.surface, SurfaceShading::Smooth, "smooth by default");
    }
    #[test]
    fn open_button_emits_one_action_on_release() {
        let mut ui = ViewerUi::default();
        let (out, _, _) = ui.layout(raw(1200., 760.), None, false);
        out.drop_without_applying_deltas();
        let position = ui.open_rect.center();
        for pressed in [true, false] {
            let mut input = raw(1200., 760.);
            input.events = vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                },
            ];
            let (out, _, actions) = ui.layout(input, None, false);
            out.drop_without_applying_deltas();
            assert_eq!(actions.open, !pressed);
            assert!(!actions.fit && !actions.cancel);
        }
    }
    /// Clicks the centre of a rect across two frames; returns release actions.
    fn click(
        ui: &mut ViewerUi,
        asset: Option<&PreparedAsset>,
        rect: egui::Rect,
        size: (f32, f32),
    ) -> Actions {
        let mut last = Actions::default();
        for pressed in [true, false] {
            let mut input = raw(size.0, size.1);
            input.events = vec![
                egui::Event::PointerMoved(rect.center()),
                egui::Event::PointerButton {
                    pos: rect.center(),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                },
            ];
            let (out, _, actions) = ui.layout(input, asset, false);
            out.drop_without_applying_deltas();
            last = actions;
        }
        last
    }
    /// Presses at `from`, moves by `by` in two steps and releases.
    fn drag(
        ui: &mut ViewerUi,
        asset: Option<&PreparedAsset>,
        from: egui::Pos2,
        by: egui::Vec2,
        size: (f32, f32),
    ) -> Vec<Actions> {
        let to = from + by;
        let steps = [
            vec![egui::Event::PointerMoved(from)],
            vec![egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }],
            vec![egui::Event::PointerMoved(from + by * 0.5)],
            vec![egui::Event::PointerMoved(to)],
            vec![egui::Event::PointerButton {
                pos: to,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        ];
        steps
            .into_iter()
            .map(|events| {
                let mut input = raw(size.0, size.1);
                input.events = events;
                let (out, _, actions) = ui.layout(input, asset, false);
                out.drop_without_applying_deltas();
                actions
            })
            .collect()
    }
    /// ADR-0083: the cards main gives the UI (Fast from the report).
    fn with_scan(ui: &mut ViewerUi, asset: &PreparedAsset) {
        let report = asset.diagnostics().as_ref().unwrap();
        ui.scan = Some(std::sync::Arc::new(crate::scan::fast(
            asset.document(),
            report,
        )));
    }
    fn warm(ui: &mut ViewerUi, asset: Option<&PreparedAsset>, size: (f32, f32)) {
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(size.0, size.1), asset, false);
            out.drop_without_applying_deltas();
        }
    }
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
    #[test]
    fn finding_cards_turn_with_arrows_keys_and_swipes() {
        let asset = fixture("Geometry_Findings.glb");
        let count = asset.diagnostics().as_ref().unwrap().findings.len();
        assert!(count >= 3, "{count}");
        let mut ui = ViewerUi::default();
        with_scan(&mut ui, &asset);
        let size = (1300., 1000.);
        warm(&mut ui, Some(&asset), size);
        assert_eq!(ui.carousels[1].index, 0);
        let next = ui.carousels[1].next_rect;
        click(&mut ui, Some(&asset), next, size);
        assert_eq!(ui.carousels[1].index, 1);
        let prev = ui.carousels[1].prev_rect;
        // egui hit-tests with the last frame: hover once over the button that
        // has just become enabled, as a real pointer does.
        warm(&mut ui, Some(&asset), size);
        click(&mut ui, Some(&asset), prev, size);
        assert_eq!(ui.carousels[1].index, 0);
        // Right arrow with the pointer over the panel.
        let card = ui.carousels[1].card_rect;
        assert!(card.is_positive());
        for key in [
            egui::Key::ArrowRight,
            egui::Key::ArrowRight,
            egui::Key::ArrowLeft,
        ] {
            let mut input = raw(size.0, size.1);
            input.events = vec![
                egui::Event::PointerMoved(card.center()),
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Default::default(),
                },
            ];
            let (out, _, _) = ui.layout(input, Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        assert_eq!(ui.carousels[1].index, 1);
        // Swipe left on the card: next card; swipe right: back.
        let card = ui.carousels[1].card_rect;
        drag(
            &mut ui,
            Some(&asset),
            card.center(),
            egui::vec2(-120., 0.),
            size,
        );
        assert_eq!(ui.carousels[1].index, 2);
        let card = ui.carousels[1].card_rect;
        drag(
            &mut ui,
            Some(&asset),
            card.center(),
            egui::vec2(120., 0.),
            size,
        );
        assert_eq!(ui.carousels[1].index, 1);
    }
    /// Owner 2026-12-16: the selection freeze sits right of the lamp and
    /// toggles; the gizmo size presets land in the range.
    #[test]
    fn the_freeze_button_sits_beside_the_lamp_and_toggles() {
        let asset = fixture("Pbr_Factors.glb");
        let mut ui = ViewerUi::default();
        let size = (1600., 1000.);
        warm(&mut ui, Some(&asset), size);
        let lamp = ui.lamp_button_rect;
        let freeze = ui.freeze_button_rect;
        assert!(freeze.is_positive());
        assert!(freeze.left() >= lamp.right() && freeze.left() - lamp.right() < 20.);
        assert!((freeze.center().y - lamp.center().y).abs() < 4.);
        assert!(!ui.selection_frozen);
        click(&mut ui, Some(&asset), freeze, size);
        assert!(ui.selection_frozen);
        warm(&mut ui, Some(&asset), size);
        click(&mut ui, Some(&asset), freeze, size);
        assert!(!ui.selection_frozen);
        assert_eq!(ui.gizmo_size, 1.);
    }
    /// Owner 13.12: the lamp button in the Basic bar shows or hides the
    /// lamp's icon; a right click opens every lamp setting.
    #[test]
    fn the_lamp_button_toggles_the_icon_and_opens_its_settings() {
        let asset = fixture("Pbr_Factors.glb");
        let mut ui = ViewerUi::default();
        let size = (1600., 1000.);
        warm(&mut ui, Some(&asset), size);
        let button = ui.lamp_button_rect;
        assert!(button.is_positive());
        // Owner 14.12: beside «Compare», at the bottom-left.
        let compare = ui.compare_button_rect;
        assert!(button.left() >= compare.right() && button.left() - compare.right() < 20.);
        assert!((button.center().y - compare.center().y).abs() < 4.);
        let shown = ui.lamp_icon;
        click(&mut ui, Some(&asset), button, size);
        assert_eq!(ui.lamp_icon, !shown);
        warm(&mut ui, Some(&asset), size);
        click(&mut ui, Some(&asset), button, size);
        assert_eq!(ui.lamp_icon, shown);
        // Right click: the settings menu (its first line is the lamp switch).
        for pressed in [true, false] {
            let mut input = raw(size.0, size.1);
            input.events = vec![
                egui::Event::PointerMoved(button.center()),
                egui::Event::PointerButton {
                    pos: button.center(),
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: Default::default(),
                },
            ];
            let (out, _, _) = ui.layout(input, Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let (out, _, _) = ui.layout(raw(size.0, size.1), Some(&asset), false);
        let text = format!("{:?}", out.shapes);
        out.drop_without_applying_deltas();
        assert!(
            text.contains("Лампа включена"),
            "the lamp settings are open"
        );
    }
    /// Owner 14.12: the repair button at the top-right opens «Здоровье» →
    /// «Ремонт», where the queue is.
    #[test]
    fn the_top_repair_button_opens_the_repair_page() {
        let asset = fixture("Geometry_Findings.glb");
        let mut ui = ViewerUi {
            tab: Tab::Info,
            ..Default::default()
        };
        let size = (1900., 1000.);
        warm(&mut ui, Some(&asset), size);
        let button = ui.queue_top_rect;
        assert!(button.is_positive());
        click(&mut ui, Some(&asset), button, size);
        warm(&mut ui, Some(&asset), size);
        assert_eq!((ui.tab, ui.health_page), (Tab::Health, HealthPage::Repair));
        assert!(ui.queue_start_rect.is_positive());
    }
    /// ADR-0078: «Экспорт карточек…» asks for the export when the analysis
    /// is of the current revision, and waits while one runs.
    #[test]
    fn the_card_export_button_asks_for_an_export() {
        let asset = fixture("Geometry_Findings.glb");
        let mut ui = ViewerUi::default();
        let size = (1900., 1000.);
        warm(&mut ui, Some(&asset), size);
        let button = ui.export_rect;
        assert!(button.is_positive());
        let actions = click(&mut ui, Some(&asset), button, size);
        assert!(actions.export_cards);
        ui.exporting = true;
        warm(&mut ui, Some(&asset), size);
        let again = ui.export_rect;
        let actions = click(&mut ui, Some(&asset), again, size);
        assert!(!actions.export_cards, "no second export while one runs");
    }
    /// Owner 14.12: Rig and Animation have «Параметры» too — a button in
    /// their right block's header opens and closes them.
    #[test]
    fn rig_and_animation_open_their_parameters() {
        let asset = fixture("Geometry_Findings.glb");
        for mode in [Mode::Rig, Mode::Animation] {
            let mut ui = ViewerUi {
                work: mode,
                ..Default::default()
            };
            let size = (1900., 1000.);
            warm(&mut ui, Some(&asset), size);
            let button = ui.mode_params_rect;
            assert!(button.is_positive(), "{mode:?}");
            click(&mut ui, Some(&asset), button, size);
            warm(&mut ui, Some(&asset), size);
            assert!(ui.mode_params, "{mode:?}");
            let again = ui.mode_params_rect;
            click(&mut ui, Some(&asset), again, size);
            warm(&mut ui, Some(&asset), size);
            assert!(!ui.mode_params, "{mode:?}");
        }
    }
    /// Owner 14.12: the right panel stays its own width with the scan
    /// buttons and a Full scan's cards — nothing reaches past the window or
    /// over the viewport.
    #[test]
    fn the_right_panel_keeps_its_width_with_a_full_scan() {
        let asset = fixture("Edge_Topology.glb");
        let mut ui = ViewerUi::default();
        let scan = crate::scan::run(
            asset.document(),
            asset.snapshot(),
            crate::scan::Level::Full,
            &ad_document::Cancellation::default(),
        )
        .unwrap();
        ui.scan = Some(std::sync::Arc::new(scan));
        let size = (1600., 1000.);
        warm(&mut ui, Some(&asset), size);
        let (out, _, _) = ui.layout(raw(size.0, size.1), Some(&asset), false);
        let mut widest: f32 = 0.;
        for shape in &out.shapes {
            let rect = shape.shape.visual_bounding_rect();
            if rect.is_finite() {
                widest = widest.max(rect.right().min(shape.clip_rect.right()));
            }
        }
        out.drop_without_applying_deltas();
        assert!(widest <= size.0 + 0.5, "drawn to x = {widest}");
        // The panel keeps its default width (390): the viewport ends there.
        assert!(
            (ui.scene.right() - (size.0 - 390.)).abs() < 1.,
            "the panel widened: scene {:?}",
            ui.scene
        );
    }
    /// Owner 13.12: a typed card number goes straight to that card (Enter
    /// or «»»); a number past the end goes to the last card.
    #[test]
    fn a_typed_card_number_goes_straight_to_that_card() {
        let asset = fixture("Geometry_Findings.glb");
        let count = asset.diagnostics().as_ref().unwrap().findings.len();
        assert!(count >= 3, "{count}");
        let mut ui = ViewerUi::default();
        with_scan(&mut ui, &asset);
        let size = (1300., 1000.);
        warm(&mut ui, Some(&asset), size);
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let type_number = |ui: &mut ViewerUi, text: &str, enter: bool| {
            let field = ui.carousels[1].jump_rect;
            click(ui, Some(&asset), field, size);
            let mut input = raw(size.0, size.1);
            input.events = vec![key(egui::Key::End)];
            input
                .events
                .extend(std::iter::repeat_n(key(egui::Key::Backspace), 8));
            input.events.push(egui::Event::Text(text.into()));
            if enter {
                input.events.push(key(egui::Key::Enter));
            }
            let (out, _, _) = ui.layout(input, Some(&asset), false);
            out.drop_without_applying_deltas();
            warm(ui, Some(&asset), size);
        };
        type_number(&mut ui, "3", true);
        assert_eq!(ui.carousels[1].index, 2);
        type_number(&mut ui, "9999", true);
        assert_eq!(ui.carousels[1].index, count - 1);
        // Typed without Enter, then «»».
        type_number(&mut ui, "2", false);
        assert_eq!(ui.carousels[1].index, count - 1);
        let go = ui.carousels[1].go_rect;
        click(&mut ui, Some(&asset), go, size);
        assert_eq!(ui.carousels[1].index, 1);
    }
    /// Plan step 4 (owner 30.11): «Параметры» in Basic tells about the open
    /// model — the conclusion right there, the PBR materials and the
    /// model's history beside the panel.
    #[test]
    fn the_parameters_tell_about_the_model() {
        let asset = fixture("Geometry_Findings.glb");
        let mut ui = ViewerUi {
            tab: Tab::Params,
            model_history: Ok(vec!["14.12.2026 06:00 · ремонт G002 · владелец".into()]),
            ..Default::default()
        };
        let size = (1300., 1000.);
        warm(&mut ui, Some(&asset), size);
        assert!(ui.verdict.starts_with("Замечаний "), "{}", ui.verdict);
        assert_eq!(ui.about.len(), 2, "materials and history");
        let count = ui.materials.as_ref().unwrap().1.len();
        assert!(count > 0);
        for k in 0..2 {
            let header = ui.about[k].0;
            assert!(header.is_positive() && ui.about[k].1.is_none());
            click(&mut ui, Some(&asset), header, size);
            warm(&mut ui, Some(&asset), size);
            let section = ui.about[k].1.expect("opens beside the panel");
            assert!(section.right() <= ui.side_edge.unwrap(), "{section:?}");
            click(&mut ui, Some(&asset), header, size);
            warm(&mut ui, Some(&asset), size);
        }
    }
    /// Plan step 4: an open card back asks for its finding's picture; once
    /// drawn it shows there with «Сохранить снимок…».
    #[test]
    fn an_open_card_back_shows_its_picture() {
        let asset = fixture("Geometry_Findings.glb");
        let mut ui = ViewerUi::default();
        with_scan(&mut ui, &asset);
        let size = (1300., 1000.);
        warm(&mut ui, Some(&asset), size);
        assert!(
            ui.picture.want.is_none(),
            "nothing asked while the back is closed"
        );
        let turn = ui.carousels[1].back_rect;
        let mut hover = raw(size.0, size.1);
        hover.events = vec![egui::Event::PointerMoved(turn.center())];
        let (out, _, _) = ui.layout(hover, Some(&asset), false);
        out.drop_without_applying_deltas();
        click(&mut ui, Some(&asset), turn, size);
        warm(&mut ui, Some(&asset), size);
        let report = asset.diagnostics().as_ref().unwrap();
        let first = crate::scan::ribbons(ui.scan.as_ref().unwrap())[1][0]
            .finding
            .unwrap();
        assert_eq!(ui.picture.want, Some(first));
        assert!(ui.picture.save_rect.is_none(), "no picture yet");
        // The picture the worker draws.
        let finding = first.find(report).unwrap().1;
        let focus = crate::finding_focus::build(&asset, finding, &Default::default()).unwrap();
        let shot = crate::snapshot::render(
            asset.snapshot(),
            &focus,
            ui.focus_color,
            crate::snapshot::WIDTH,
            crate::snapshot::HEIGHT,
            &Default::default(),
        )
        .unwrap();
        let texture = ui.context.load_texture(
            "card_picture",
            egui::ColorImage::from_rgba_unmultiplied(
                [shot.width as usize, shot.height as usize],
                &shot.rgba,
            ),
            egui::TextureOptions::LINEAR,
        );
        ui.picture.shown = Some((first, asset.document().revision(), texture));
        warm(&mut ui, Some(&asset), size);
        let save = ui.picture.save_rect.expect("the picture and its button");
        let back = ui.carousels[1].back_section.unwrap();
        assert!(back.contains_rect(save), "{save:?} {back:?}");
        let mut hover = raw(size.0, size.1);
        hover.events = vec![egui::Event::PointerMoved(save.center())];
        let (out, _, _) = ui.layout(hover, Some(&asset), false);
        out.drop_without_applying_deltas();
        assert!(click(&mut ui, Some(&asset), save, size).save_picture);
    }
    /// Owner 14.12: with a part selected, «Выбранная деталь» keeps only
    /// its findings in the ribbons; «Все детали» brings the rest back. With
    /// nothing selected the switch is off.
    #[test]
    fn the_cards_can_be_limited_to_the_selected_part() {
        let asset = fixture("Geometry_Findings.glb");
        let report = asset.diagnostics().as_ref().unwrap();
        let meshes: std::collections::BTreeSet<usize> =
            report.findings.iter().map(|f| f.mesh.0).collect();
        assert!(meshes.len() >= 2, "findings on several parts: {meshes:?}");
        let mesh = *meshes.first().unwrap();
        let node = asset
            .document()
            .nodes()
            .iter()
            .position(|n| n.meshes.iter().any(|m| m.0 == mesh))
            .expect("a node draws the part");
        let mut ui = ViewerUi::default();
        with_scan(&mut ui, &asset);
        let size = (1300., 1000.);
        warm(&mut ui, Some(&asset), size);
        let shown = |ui: &ViewerUi| -> Vec<usize> {
            crate::scan::ribbons(ui.scan.as_ref().unwrap())[1]
                .iter()
                .filter_map(|c| c.finding)
                .filter(|k| ui.parts.active().is_none_or(|set| set.contains(&k.mesh.0)))
                .map(|k| k.mesh.0)
                .collect()
        };
        assert!(ui.parts.selected.is_none());
        let rect = ui.parts.selected_rect;
        click(&mut ui, Some(&asset), rect, size);
        assert!(ui.parts.active().is_none(), "nothing selected: no filter");
        ui.tree.select_only(Some(ad_document::NodeId(node)));
        warm(&mut ui, Some(&asset), size);
        let rect = ui.parts.selected_rect;
        click(&mut ui, Some(&asset), rect, size);
        warm(&mut ui, Some(&asset), size);
        let only = shown(&ui);
        assert!(
            !only.is_empty() && only.iter().all(|m| *m == mesh),
            "{only:?}"
        );
        assert!(only.len() < report.findings.len());
        let on_part = report.findings.iter().filter(|f| f.mesh.0 == mesh).count();
        assert_eq!(
            ui.carousels[1].count, on_part,
            "the ribbon shows the part's cards"
        );
        // The ribbon turns through the part's cards only.
        let card = ui
            .scan
            .as_ref()
            .unwrap()
            .cards
            .iter()
            .position(|c| c.finding.is_some_and(|k| k.mesh.0 == mesh));
        assert!(card.is_some());
        assert_eq!(ui.carousels[1].index, 0);
        let rect = ui.parts.all_rect;
        click(&mut ui, Some(&asset), rect, size);
        warm(&mut ui, Some(&asset), size);
        assert!(ui.parts.active().is_none());
        assert_eq!(shown(&ui).len(), report.findings.len());
        assert_eq!(ui.carousels[1].count, report.findings.len());
    }
    /// Owner 14.12: «i» at the bottom left of a card turns it over — the
    /// back slides out left of the panel at the card's height; another click
    /// folds it. A repair preview asked from a card comes out at the same
    /// height, beside the panel, instead of the back.
    #[test]
    fn a_card_turns_over_and_its_repair_preview_slides_out_beside_it() {
        let asset = fixture("Geometry_Findings.glb");
        let mut ui = ViewerUi::default();
        with_scan(&mut ui, &asset);
        let size = (1300., 1000.);
        warm(&mut ui, Some(&asset), size);
        let hover = |ui: &mut ViewerUi, at: egui::Pos2| {
            let mut input = raw(size.0, size.1);
            input.events = vec![egui::Event::PointerMoved(at)];
            let (out, _, _) = ui.layout(input, Some(&asset), false);
            out.drop_without_applying_deltas();
        };
        let turn = ui.carousels[1].back_rect;
        assert!(turn.is_positive());
        let card = ui.carousels[1].card_rect;
        assert!(
            turn.left() - card.left() < 20.,
            "bottom left: {turn:?} {card:?}"
        );
        assert!(
            card.bottom() - turn.bottom() < 20.,
            "bottom left: {turn:?} {card:?}"
        );
        assert!(ui.carousels[1].back_section.is_none());
        hover(&mut ui, turn.center());
        click(&mut ui, Some(&asset), turn, size);
        warm(&mut ui, Some(&asset), size);
        let edge = ui.side_edge.expect("the right panel is shown");
        let back = ui.carousels[1].back_section.expect("the back is out");
        assert!(back.right() <= edge, "{back:?} {edge}");
        assert!(
            (back.top() - (card.top() - 6.)).abs() < 12.,
            "{back:?} {card:?}"
        );
        hover(&mut ui, turn.center());
        click(&mut ui, Some(&asset), turn, size);
        warm(&mut ui, Some(&asset), size);
        assert!(ui.carousels[1].back_section.is_none(), "folded back");
        // A preview asked from the card: its height and colour.
        let (_, button) = *ui.preview_rects.first().expect("a card with a repair");
        hover(&mut ui, button.center());
        let actions = click(&mut ui, Some(&asset), button, size);
        assert!(actions.preview.is_some());
        let anchor = ui.preview_anchor.expect("asked from a card");
        let [r, g, b] = ui.scan.as_ref().unwrap().cards[0].level.color();
        assert_eq!(anchor.accent, Some(Color32::from_rgb(r, g, b)));
        ui.edit.preview = Some(preview_info());
        warm(&mut ui, Some(&asset), size);
        let section = ui.preview_section.expect("the preview is out");
        assert!(section.right() <= ui.side_edge.unwrap(), "{section:?}");
        assert!(
            (section.top() - anchor.top).abs() < 1.,
            "{section:?} {anchor:?}"
        );
        // Apply and Cancel are inside it; «×» closes it like Cancel.
        assert!(section.contains_rect(ui.apply_rect) && section.contains_rect(ui.discard_rect));
        ui.edit.preview = None;
        warm(&mut ui, Some(&asset), size);
        assert!(ui.preview_section.is_none() && ui.preview_anchor.is_none());
    }
    /// ADR-0082 (owner 13.12): a click on the middle of «Показать на модели»
    /// (and on its corners) shows the finding; the card's swipe area must not
    /// take it.
    #[test]
    fn the_show_on_model_button_takes_clicks_on_itself() {
        let asset = fixture("Geometry_Findings.glb");
        let mut ui = ViewerUi::default();
        with_scan(&mut ui, &asset);
        let size = (1300., 1000.);
        warm(&mut ui, Some(&asset), size);
        let button = ui.carousels[1].show_rect;
        assert!(button.is_positive());
        for at in [
            button.right_bottom() - egui::vec2(3., 3.),
            button.center(),
            button.left_top() + egui::vec2(3., 3.),
            button.right_top() + egui::vec2(-3., 3.),
            button.left_bottom() + egui::vec2(3., -3.),
        ] {
            // The pointer comes to the spot first, then presses (a jump
            // while pressed would be a swipe).
            let mut hover = raw(size.0, size.1);
            hover.events = vec![egui::Event::PointerMoved(at)];
            let (out, _, _) = ui.layout(hover, Some(&asset), false);
            out.drop_without_applying_deltas();
            let at = egui::Rect::from_center_size(at, egui::vec2(1., 1.));
            let actions = click(&mut ui, Some(&asset), at, size);
            let first =
                crate::scan::FindingKey::of(&asset.diagnostics().as_ref().unwrap().findings[0]);
            assert_eq!(
                actions.show_finding,
                Some(first),
                "click at {:?}",
                at.center()
            );
            assert_eq!(ui.carousels[1].index, 0);
            warm(&mut ui, Some(&asset), size);
        }
    }
    #[test]
    fn lamp_handles_turn_only_azimuth_or_only_elevation() {
        let asset = fixture("Pbr_Factors.glb");
        let mut ui = ViewerUi {
            model_gizmo_on: false,
            ..Default::default()
        };
        ui.lamp_gizmo = Some(LampGizmo {
            lamp: [0.5, 0.45],
            center: [0.5, 0.6],
            guides: Some(std::sync::Arc::new(crate::lamp::Guides {
                orbit: [None; crate::lamp::ORBIT_POINTS],
                arc: [None; crate::lamp::ARC_POINTS],
                azimuth: Some([0.01, 0.]),
                elevation: Some([0., -0.01]),
                distance: None,
            })),
        });
        let size = (1400., 1000.);
        warm(&mut ui, Some(&asset), size);
        let parts: Vec<_> = ui.lamp_handle_rects.iter().map(|(p, _)| *p).collect();
        assert_eq!(parts, [LampPart::Azimuth, LampPart::Elevation]);
        for (part, by) in [
            (LampPart::Azimuth, egui::vec2(40., 0.)),
            (LampPart::Elevation, egui::vec2(0., -30.)),
        ] {
            let rect = ui
                .lamp_handle_rects
                .iter()
                .find(|(p, _)| *p == part)
                .unwrap()
                .1;
            let actions = drag(&mut ui, Some(&asset), rect.center(), by, size);
            let total = actions
                .iter()
                .filter_map(|a| a.lamp_turn)
                .fold([0., 0.], |t, d| [t[0] + d[0], t[1] + d[1]]);
            assert!(
                actions.iter().all(|a| a.lamp_drag.is_none()),
                "{part:?}: free drag"
            );
            match part {
                LampPart::Azimuth => assert!(total[0] > 1. && total[1] == 0., "{total:?}"),
                _ => assert!(total[1] > 1. && total[0] == 0., "{total:?}"),
            }
        }
    }
    #[test]
    fn rotation_knobs_report_ring_drags() {
        use crate::model_gizmo::Handle;
        let asset = fixture("Pbr_Factors.glb");
        let mut ui = ViewerUi {
            lamp_icon: false,
            ..Default::default()
        };
        ui.model_gizmo = Some(ModelGizmo {
            pivot: [0.5, 0.6],
            ends: [Some([0.65, 0.6]), Some([0.5, 0.4]), None],
            knobs: [Some([0.4, 0.75]), Some([0.6, 0.75]), Some([0.5, 0.8])],
            ..Default::default()
        });
        let size = (1400., 1000.);
        warm(&mut ui, Some(&asset), size);
        let handles: Vec<_> = ui.model_gizmo_rects.iter().map(|(h, _)| *h).collect();
        assert!(
            handles.ends_with(&[
                Handle::Rotate(0),
                Handle::Rotate(1),
                Handle::Rotate(2),
                Handle::Scale
            ]),
            "{handles:?}"
        );
        let rect = ui
            .model_gizmo_rects
            .iter()
            .find(|(h, _)| *h == Handle::Rotate(1))
            .unwrap()
            .1;
        ui.model_gizmo_rects.clear();
        let actions = drag(
            &mut ui,
            Some(&asset),
            rect.center(),
            egui::vec2(30., 0.),
            size,
        );
        // A knob turns by the pointer's angle around the centre (ADR-0063).
        let swept: f32 = actions
            .iter()
            .filter_map(|a| a.model_ring_drag)
            .map(|(axis, step)| {
                assert_eq!(axis, 1);
                step
            })
            .sum();
        assert!(swept.abs() > 0.05, "{swept}");
        assert!(actions.iter().all(|a| a.model_drag.is_none()));
        assert!(actions.iter().any(|a| a.model_drag_end));
        assert!(ui.model_turn.is_none(), "release ends the turn");
    }
    #[test]
    fn a_plane_square_moves_in_two_axes_and_wins_over_a_ring_behind_it() {
        use crate::model_gizmo::Handle;
        let asset = fixture("Pbr_Factors.glb");
        let mut ui = ViewerUi {
            lamp_icon: false,
            ..Default::default()
        };
        let mut gizmo = ModelGizmo {
            pivot: [0.5, 0.6],
            ends: [Some([0.65, 0.6]), Some([0.5, 0.4]), Some([0.42, 0.68])],
            ..Default::default()
        };
        // The floor square (XZ) and a Y ring running through it.
        gizmo.planes[2] = [
            Some([0.52, 0.61]),
            Some([0.56, 0.61]),
            Some([0.55, 0.65]),
            Some([0.51, 0.65]),
        ];
        for (i, p) in gizmo.rings[1].iter_mut().enumerate() {
            let t = i as f32 / crate::model_gizmo::RING_POINTS as f32 * std::f32::consts::TAU;
            *p = Some([0.535 + 0.05 * t.cos(), 0.63 + 0.02 * t.sin()]);
        }
        ui.model_gizmo = Some(gizmo);
        let size = (1400., 1000.);
        warm(&mut ui, Some(&asset), size);
        let scene = ui.scene;
        let at = egui::pos2(
            scene.min.x + 0.535 * scene.width(),
            scene.min.y + 0.63 * scene.height(),
        );
        let actions = drag(&mut ui, Some(&asset), at, egui::vec2(25., 10.), size);
        let moved: Vec<_> = actions.iter().filter_map(|a| a.model_drag).collect();
        assert!(!moved.is_empty());
        assert!(
            moved.iter().all(|(h, _)| *h == Handle::Plane(2)),
            "{moved:?}"
        );
        assert!(actions.iter().all(|a| a.model_ring_drag.is_none()));
        assert!(actions.iter().any(|a| a.model_drag_end));
    }
    #[test]
    fn the_work_tree_strip_lies_under_windows_and_is_not_camera_input() {
        let mut ui = ViewerUi::default();
        let size = (1400., 900.);
        warm(&mut ui, None, size);
        let strip = ui.strip_rect;
        assert!(strip.is_positive() && strip.top() >= super::panels::TOP_BAR);
        // The strip is part of the background layer.
        let empty = egui::pos2(strip.right() - 8., strip.center().y);
        let layer = ui.context.layer_id_at(empty);
        assert!(
            layer.is_none_or(|l| l.order == egui::Order::Background),
            "{layer:?}"
        );
        assert!(!ui.camera_at(empty.x as f64, empty.y as f64));
        // No area of its own any more: every window (Middle) and menu
        // (Foreground) is drawn over it.
        assert!(
            ui.context
                .memory(|m| m.area_rect(egui::Id::new("work_tree_strip")))
                .is_none()
        );
        // Below the strip the viewport is the camera's again.
        let below = egui::pos2(strip.right() - 8., strip.bottom() + 20.);
        assert!(ui.camera_at(below.x as f64, below.y as f64));
    }
    fn preview_info() -> PreviewInfo {
        PreviewInfo {
            kind: ad_heal::RepairKind::DuplicateTriangles,
            mesh: ad_document::MeshId(0),
            before: 992,
            after: 960,
            vertices_before: 600,
            vertices_after: 600,
            appended_bytes: 11_520,
            boundary_edges: None,
            changed_normals: 0,
            references: 1,
            complete: true,
            target_left: Some(0),
            geometry_bytes: 261_504,
        }
    }
    #[test]
    fn apply_and_discard_are_offered_only_for_a_ready_preview() {
        let mut ui = ViewerUi::default();
        ui.edit.preview = Some(preview_info());
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1200., 900.), None, false);
            out.drop_without_applying_deltas();
        }
        let (out, _, _) = ui.layout(raw(1200., 900.), None, false);
        out.drop_without_applying_deltas();
        assert!(ui.apply_rect.is_positive() && ui.discard_rect.is_positive());
        let actions = {
            let rect = ui.apply_rect;
            click(&mut ui, None, rect, (1200., 900.))
        };
        assert!(actions.apply && !actions.discard_preview);
        let actions = {
            let rect = ui.discard_rect;
            click(&mut ui, None, rect, (1200., 900.))
        };
        assert!(actions.discard_preview && !actions.apply);
        // While another edit runs, the stale-prone Apply is disabled.
        ui.edit.busy = Some("Подготовка".into());
        let (out, _, _) = ui.layout(raw(1200., 900.), None, false);
        out.drop_without_applying_deltas();
        let actions = {
            let rect = ui.apply_rect;
            click(&mut ui, None, rect, (1200., 900.))
        };
        assert!(!actions.apply);
    }
    #[test]
    fn undo_and_redo_buttons_follow_history_state() {
        let mut ui = ViewerUi::default();
        ui.edit.can_undo = true;
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1200., 760.), None, false);
            out.drop_without_applying_deltas();
        }
        let actions = {
            let rect = ui.undo_rect;
            click(&mut ui, None, rect, (1200., 760.))
        };
        assert!(actions.undo && !actions.redo);
        let actions = {
            let rect = ui.redo_rect;
            click(&mut ui, None, rect, (1200., 760.))
        };
        assert!(!actions.redo, "redo disabled without a redo entry");
        ui.edit.can_redo = true;
        ui.edit.busy = Some("Отмена правки".into());
        let actions = {
            let rect = ui.redo_rect;
            click(&mut ui, None, rect, (1200., 760.))
        };
        assert!(
            !actions.redo && !actions.undo,
            "history disabled while busy"
        );
    }
    #[test]
    fn g002_finding_offers_a_read_only_repair_preview() {
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Duplicate_Heal.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        let mut ui = ViewerUi {
            health_page: HealthPage::Repair,
            ..Default::default()
        };
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
        out.drop_without_applying_deltas();
        assert!(ui.preview_rect.is_positive());
        let actions = {
            let rect = ui.preview_rect;
            click(&mut ui, Some(&asset), rect, (1400., 1000.))
        };
        assert_eq!(
            actions.preview,
            Some((
                ad_document::MeshId(0),
                ad_heal::RepairKind::DuplicateTriangles
            ))
        );
        assert_eq!(
            asset.document().revision(),
            0,
            "preview request changes nothing"
        );
    }
    /// Owner 2026-12-01: «Очистить сцену» asks first; only «Очистить»
    /// clears, «Отмена» and Esc do not; with nothing to clear it is off.
    #[test]
    fn clearing_the_scene_asks_first() {
        let mut ui = ViewerUi::default();
        let size = (1400., 900.);
        warm(&mut ui, None, size);
        let button = ui.clear_rect;
        assert!(button.is_positive());
        click(&mut ui, None, button, size);
        assert!(!ui.confirm_clear, "nothing to clear: the button is off");
        ui.can_clear = true;
        warm(&mut ui, None, size);
        let actions = click(&mut ui, None, button, size);
        assert!(
            ui.confirm_clear && !actions.clear_scene,
            "asks, clears nothing yet"
        );
        ui.dismiss_help();
        assert!(!ui.confirm_clear, "Esc closes the question");
        ui.confirm_clear = true;
        warm(&mut ui, None, size);
        let confirm = ui.clear_confirm_rect;
        assert!(confirm.is_positive());
        let actions = click(&mut ui, None, confirm, size);
        assert!(actions.clear_scene && !ui.confirm_clear);
    }
    /// ADR-0070 §3a: on a model with a skin, clips and a morph target the
    /// triangle repairs open their preview; the normals repair stays off.
    #[test]
    fn a_deforming_model_offers_the_repairs_its_rule_allows() {
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Deforming_Heal.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        assert!(asset.document().is_read_only());
        let mut ui = ViewerUi {
            health_page: HealthPage::Repair,
            ..Default::default()
        };
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
        out.drop_without_applying_deltas();
        let rects = ui.preview_rects.clone();
        let kinds: Vec<_> = rects.iter().map(|(kind, _)| *kind).collect();
        assert!(kinds.contains(&ad_heal::RepairKind::DuplicateTriangles));
        assert!(kinds.contains(&ad_heal::RepairKind::DegenerateTriangles));
        assert!(kinds.contains(&ad_heal::RepairKind::MissingNormals));
        for (kind, rect) in rects {
            let actions = click(&mut ui, Some(&asset), rect, (1400., 1000.));
            let offered = actions.preview.map(|(_, k)| k);
            if kind.allowed_on(asset.document()) {
                assert_eq!(offered, Some(kind), "{kind:?} opens its preview");
            } else {
                assert_eq!(offered, None, "{kind:?} stays off");
            }
        }
    }
    #[test]
    fn refusal_status_is_marked_as_warning_until_the_next_status() {
        let mut ui = ViewerUi::default();
        assert!(!ui.status_warning);
        ui.set_status("Правка не подготовлена, модель прежняя: отказ", true);
        assert!(ui.status_warning);
        let (out, _, _) = ui.layout(raw(1200., 760.), None, false);
        out.drop_without_applying_deltas();
        ui.set_status("Правка применена; ревизия 1", false);
        assert!(!ui.status_warning);
        assert_eq!(ui.status, "Правка применена; ревизия 1");
    }
    #[test]
    fn save_copy_is_offered_when_idle_and_dirty_state_is_visible() {
        let mut ui = ViewerUi::default();
        ui.edit.can_save = true;
        ui.edit.dirty = true;
        let (out, _, _) = ui.layout(raw(1200., 760.), None, false);
        out.drop_without_applying_deltas();
        assert!(ui.save_rect.is_positive());
        let actions = {
            let rect = ui.save_rect;
            click(&mut ui, None, rect, (1200., 760.))
        };
        assert!(actions.save_copy);
        ui.edit.busy = Some("Сохранение копии".into());
        let actions = {
            let rect = ui.save_rect;
            click(&mut ui, None, rect, (1200., 760.))
        };
        assert!(!actions.save_copy, "no second save or edit while busy");
        ui.edit.busy = None;
        ui.edit.can_save = false;
        let actions = {
            let rect = ui.save_rect;
            click(&mut ui, None, rect, (1200., 760.))
        };
        assert!(!actions.save_copy);
    }
    #[test]
    fn side_and_right_buttons_do_not_drag_the_gizmo() {
        let mut ui = ViewerUi::default();
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Pbr_Factors.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        ui.lamp_icon = false;
        ui.model_gizmo = Some(ModelGizmo {
            pivot: [0.5, 0.6],
            ends: [Some([0.65, 0.6]), Some([0.5, 0.4]), None],
            ..Default::default()
        });
        for _ in 0..2 {
            ui.model_gizmo_rects.clear();
            let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let at = ui.model_gizmo_rects[0].1.center();
        for button in [
            egui::PointerButton::Extra1,
            egui::PointerButton::Extra2,
            egui::PointerButton::Secondary,
        ] {
            let press = |pressed, pos| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Default::default(),
            };
            let end = at + egui::vec2(40., 5.);
            for events in [
                vec![egui::Event::PointerMoved(at)],
                vec![press(true, at)],
                vec![egui::Event::PointerMoved(at + egui::vec2(20., 0.))],
                vec![egui::Event::PointerMoved(end)],
                vec![press(false, end)],
            ] {
                let mut input = raw(1400., 1000.);
                input.events = events;
                let (out, _, actions) = ui.layout(input, Some(&asset), false);
                assert!(actions.model_drag.is_none(), "{button:?} moved the model");
                assert!(!actions.model_drag_end, "{button:?} ended a drag");
                out.drop_without_applying_deltas();
            }
            ui.context_menu = None;
        }
    }
    #[test]
    fn model_gizmo_arrow_drag_reports_handle_delta_and_release() {
        use crate::model_gizmo::Handle;
        let mut ui = ViewerUi::default();
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Pbr_Factors.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        ui.lamp_icon = false;
        ui.model_gizmo = Some(ModelGizmo {
            pivot: [0.5, 0.6],
            ends: [Some([0.65, 0.6]), Some([0.5, 0.4]), None],
            ..Default::default()
        });
        for _ in 0..2 {
            ui.model_gizmo_rects.clear();
            let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let handles: Vec<_> = ui.model_gizmo_rects.iter().map(|(h, _)| *h).collect();
        assert_eq!(handles, [Handle::Axis(0), Handle::Axis(1), Handle::Scale]);
        let at = ui.model_gizmo_rects[0].1.center();
        let end = at + egui::vec2(40., 5.);
        let steps = [
            vec![egui::Event::PointerMoved(at)],
            vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }],
            vec![egui::Event::PointerMoved(at + egui::vec2(20., 0.))],
            vec![egui::Event::PointerMoved(end)],
            vec![egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        ];
        let (mut total, mut released) = ([0f32; 2], false);
        for events in steps {
            let mut input = raw(1400., 1000.);
            input.events = events;
            ui.model_gizmo_rects.clear();
            let (out, _, actions) = ui.layout(input, Some(&asset), false);
            if let Some((handle, d)) = actions.model_drag {
                assert_eq!(handle, Handle::Axis(0));
                total = [total[0] + d[0], total[1] + d[1]];
            }
            released |= actions.model_drag_end;
            out.drop_without_applying_deltas();
        }
        assert!(released, "release ends the drag");
        assert!((total[0] * ui.scene.width() - 40.).abs() < 1.5, "{total:?}");
        // Hidden gizmo leaves the viewport to the camera.
        ui.model_gizmo_on = false;
        ui.model_gizmo_rects.clear();
        let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
        out.drop_without_applying_deltas();
        assert!(ui.model_gizmo_rects.is_empty());
    }
    #[test]
    fn skeleton_joints_are_picked_in_the_viewport_and_shown_in_the_rigging_tree() {
        use ad_document::NodeId;
        use skeleton_ui::{OverlayJoint, SkeletonOverlay, joint_id};
        let mut ui = ViewerUi::default();
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Skin_Checker.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        let document = asset.document();
        let joints = &document.rig().unwrap().skins[0].joints;
        assert!(joints.len() >= 2, "fixture has a joint chain");
        let (first, second) = (joints[0], joints[1]);
        ui.work = Mode::Rig;
        ui.skeleton = Some(SkeletonOverlay {
            document: document.id().0,
            joints: vec![
                OverlayJoint {
                    node: first,
                    name: "first".into(),
                    at: Some([0.4, 0.5]),
                    parent: None,
                    animatable: true,
                },
                OverlayJoint {
                    node: second,
                    name: "second".into(),
                    at: Some([0.6, 0.5]),
                    parent: Some(0),
                    animatable: false,
                },
            ],
        });
        for _ in 0..2 {
            let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let id = joint_id(document.id().0);
        let at = ui.scene.min + egui::vec2(0.6 * ui.scene.width(), 0.5 * ui.scene.height());
        let mut preview = None;
        for (i, events) in [
            vec![egui::Event::PointerMoved(at)],
            vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }],
            vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        ]
        .into_iter()
        .enumerate()
        {
            let mut input = raw(1400., 1000.);
            input.events = events;
            let (out, _, actions) = ui.layout(input, Some(&asset), false);
            if i == 0 {
                assert!(
                    ui.context.egui_wants_pointer_input(),
                    "a joint click is not an object pick"
                );
            }
            preview = preview.or(actions.animation_preview);
            out.drop_without_applying_deltas();
        }
        assert_eq!(ui.context.data(|d| d.get_temp::<NodeId>(id)), Some(second));
        // Not keyable: the key editor keeps its node.
        assert!(preview.is_none());
        assert_eq!(
            ui.context
                .data(|d| d.get_temp::<NodeId>(skeleton_ui::animation_node_id(document.id().0))),
            None
        );
        // The Rigging tree lists the joints by their node names.
        let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
        let text = format!("{:?}", out.shapes);
        out.drop_without_applying_deltas();
        assert!(
            text.contains(&document.nodes()[first.0].name),
            "tree shows the root joint"
        );
        // Switched off: nothing is drawn and the click is the viewport's.
        ui.skeleton_on = false;
        for _ in 0..2 {
            let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let mut input = raw(1400., 1000.);
        input.events = vec![egui::Event::PointerMoved(at)];
        let (out, _, _) = ui.layout(input, Some(&asset), false);
        assert!(!ui.context.egui_wants_pointer_input());
        out.drop_without_applying_deltas();
    }
    /// ADR-0075: each mode draws only its own blocks and viewport tools —
    /// Basic: tabs, the Work-Tree strip and the model gizmo, no timeline;
    /// Rig: no tabs, no tree strip, no gizmo, no timeline; Animation: the
    /// timeline, none of Basic's tools.
    #[test]
    fn each_mode_draws_only_its_blocks_and_tools() {
        let asset = fixture("Animation_Checker.glb");
        let size = (1600., 1000.);
        for mode in [Mode::Basic, Mode::Rig, Mode::Animation] {
            let mut ui = ViewerUi {
                work: mode,
                model_gizmo_on: true,
                ..Default::default()
            };
            ui.model_gizmo = Some(ModelGizmo {
                pivot: [0.5, 0.6],
                ends: [Some([0.65, 0.6]), Some([0.5, 0.4]), None],
                knobs: [Some([0.4, 0.75]), Some([0.6, 0.75]), Some([0.5, 0.8])],
                ..Default::default()
            });
            ui.tree.replace(asset.document());
            warm(&mut ui, Some(&asset), size);
            let basic = mode == Mode::Basic;
            assert_eq!(!ui.tab_rects.is_empty(), basic, "{mode:?}: tabs");
            assert_eq!(ui.strip_rect.is_positive(), basic, "{mode:?}: tree strip");
            assert_eq!(!ui.model_gizmo_rects.is_empty(), basic, "{mode:?}: gizmo");
            assert_eq!(
                ui.bar_rect.is_positive(),
                mode == Mode::Animation,
                "{mode:?}: timeline"
            );
            assert_eq!(ui.mode(), mode);
        }
    }
    /// ADR-0075: the four mode buttons ask for their mode; Esc-like end of
    /// drags on a change clears every held handle.
    #[test]
    fn mode_buttons_ask_for_a_mode_and_a_change_ends_drags() {
        let mut ui = ViewerUi::default();
        let size = (1600., 900.);
        warm(&mut ui, None, size);
        let modes: Vec<_> = ui.mode_rects.iter().map(|(m, _)| *m).collect();
        assert_eq!(modes, Mode::ALL);
        for (mode, rect) in ui.mode_rects.clone() {
            let actions = click(&mut ui, None, rect, size);
            let expected = (mode != Mode::Basic).then_some(mode);
            assert_eq!(actions.mode, expected, "{mode:?}");
        }
        ui.model_free_drag = Some(crate::model_gizmo::Handle::Rotate(0));
        ui.marquee = Some(([0.1, 0.1], [0.2, 0.2], false));
        ui.end_mode_drags();
        assert!(ui.model_free_drag.is_none() && ui.marquee.is_none());
    }
    #[test]
    fn the_playback_bar_sits_at_the_bottom_and_plays_the_clip() {
        // ADR-0075: the timeline is the Animation mode's bottom block.
        let mut ui = ViewerUi {
            work: Mode::Animation,
            ..Default::default()
        };
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Animation_Checker.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        assert!(!asset.document().animation_clips().is_empty());
        for (w, h) in [(1600., 1000.), (1100., 800.), (900., 700.)] {
            ui.corner_rect = egui::Rect::NOTHING;
            for _ in 0..3 {
                let (out, _, _) = ui.layout(raw(w, h), Some(&asset), false);
                out.drop_without_applying_deltas();
            }
            let (bar, corner, scene) = (ui.bar_rect, ui.corner_rect, ui.scene);
            assert!(bar.is_positive() && corner.is_positive(), "{w}: {bar:?}");
            assert!(scene.contains_rect(bar), "{w}: inside the viewport");
            assert!(!bar.intersects(corner), "{w}: {bar:?} clear of {corner:?}");
            assert!(bar.bottom() > scene.bottom() - 140., "{w}: at the bottom");
            assert!(bar.contains_rect(ui.play_rect), "{w}: play inside the bar");
        }
        // Play: the first clip starts.
        let at = ui.play_rect.center();
        let mut started = None;
        for pressed in [true, false] {
            let mut input = raw(900., 700.);
            input.events = vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ];
            let (out, _, actions) = ui.layout(input, Some(&asset), false);
            started = started.or(actions.playback);
            out.drop_without_applying_deltas();
        }
        let started = started.expect("the play button changes playback");
        assert_eq!((started.clip, started.playing), (Some(0), true));
        // Without clips there is no bar.
        let still = crate::imports::prepare(&crate::worker::Request {
            ticket: 2,
            input: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Skin_Checker.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        if still.document().animation_clips().is_empty() {
            let (out, _, _) = ui.layout(raw(900., 700.), Some(&still), false);
            out.drop_without_applying_deltas();
            assert_eq!(ui.bar_rect, egui::Rect::NOTHING);
        }
    }
    #[test]
    fn a_right_click_on_the_timeline_offers_keys_of_the_edited_joint() {
        // ADR-0075: the timeline is the Animation mode's bottom block.
        let mut ui = ViewerUi {
            work: Mode::Animation,
            ..Default::default()
        };
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Animation_Checker.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        let document = asset.document();
        let track = &document.animation_clips()[0].tracks()[0];
        let (node, kind) = (track.node(), track.kind());
        let first = track.times()[0];
        // The key helpers: a key exists at the track's first time.
        let key = rig_ui::key_at(document, 0, node, kind, first, false).unwrap();
        assert_eq!((key.clip, key.time, key.channel.node), (0, first, node));
        assert!(
            !rig_ui::key_at(document, 0, node, kind, first, true)
                .unwrap()
                .channel
                .value
                .iter()
                .any(|v| v.is_nan())
        );
        ui.playback = crate::rig_playback::Controls {
            clip: Some(0),
            ..Default::default()
        };
        ui.context.data_mut(|d| {
            d.insert_temp(skeleton_ui::animation_node_id(document.id().0), node);
            d.insert_temp(rig_ui::key_kind_id(document), kind);
        });
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1600., 1000.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let bar = ui.bar_rect;
        let at = egui::pos2(bar.center().x, bar.bottom() - 8. - 17.);
        let mut moved = None;
        for pressed in [true, false] {
            let mut input = raw(1600., 1000.);
            input.events = vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: Default::default(),
                },
            ];
            let (out, _, actions) = ui.layout(input, Some(&asset), false);
            moved = moved.or(actions.playback);
            out.drop_without_applying_deltas();
        }
        let moved = moved.expect("a right click moves the playhead there");
        assert!(moved.time > 0. && !moved.playing);
        ui.playback = moved;
        let (out, _, _) = ui.layout(raw(1600., 1000.), Some(&asset), false);
        let text = format!("{:?}", out.shapes);
        out.drop_without_applying_deltas();
        assert!(text.contains("Ключ «"), "the menu offers a key");
        assert!(text.contains("В начало"));
    }
    #[test]
    fn the_animation_mode_lists_morph_targets_and_a_weight_clip_poses_the_mesh() {
        let asset = fixture("Morph_Checker.glb");
        let document = asset.document();
        assert!(document.morphs().is_some() && document.is_read_only());
        let mut ui = ViewerUi {
            work: Mode::Animation,
            ..Default::default()
        };
        warm(&mut ui, Some(&asset), (1600., 1000.));
        let (out, _, _) = ui.layout(raw(1600., 1000.), Some(&asset), false);
        let text = format!("{:?}", out.shapes);
        out.drop_without_applying_deltas();
        assert!(
            text.contains("Морф-цели") && text.contains("Lift"),
            "the card lists the target"
        );
        // The clip has only a weight channel; its pose lifts the vertex.
        let scene = document
            .animated_snapshot(
                0,
                1.,
                ad_document::ImportLimits::default(),
                &Default::default(),
            )
            .unwrap();
        assert_eq!(scene.positions[2][1], 2.);
        // ADR-0070: a moved slider is marked and can be released.
        assert!(!text.contains("Сбросить"), "nothing moved yet");
        let mut preview = ad_document::MorphPreview::default();
        preview.set(0, 0, Some(0.7));
        ui.morph_preview = Some(std::sync::Arc::new(preview));
        let (out, _, _) = ui.layout(raw(1600., 1000.), Some(&asset), false);
        let text = format!("{:?}", out.shapes);
        out.drop_without_applying_deltas();
        assert!(text.contains("Сдвинуто ползунков: 1") && text.contains("Сбросить"));
    }
    #[test]
    fn the_rigging_tab_measures_the_root_motion_of_the_clip() {
        let mut ui = ViewerUi::default();
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Animation_Checker.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        let document = asset.document();
        ui.work = Mode::Animation;
        ui.playback = crate::rig_playback::Controls {
            clip: Some(0),
            ..Default::default()
        };
        let (out, _, _) = ui.layout(raw(1600., 1000.), Some(&asset), false);
        out.drop_without_applying_deltas();
        let motion = ui.root_path.motion.clone().expect("measured");
        let root = crate::root_motion::root_joint(document, 0).unwrap();
        assert_eq!((motion.clip, motion.node), (0, root));
        assert_eq!(document.nodes()[root.0].name, "Root");
        assert_eq!(motion.times.len(), motion.points.len());
        assert_eq!(
            *motion.times.last().unwrap(),
            document.animation_clips()[0].duration
        );
        let s = motion.summary;
        assert!(s.length.is_finite() && s.length >= s.horizontal - 1e-5);
        assert!(s.min_y <= s.max_y);
        // Selected-joint mode without a selection measures nothing.
        ui.root_path.selected_joint = true;
        let (out, _, _) = ui.layout(raw(1600., 1000.), Some(&asset), false);
        out.drop_without_applying_deltas();
        assert!(ui.root_path.motion.is_none());
    }
    #[test]
    fn joint_gizmo_rings_and_arrows_preview_and_write_one_key() {
        use ad_document::TrackKind;
        // ADR-0075: the key gizmo belongs to the Animation mode.
        let mut ui = ViewerUi {
            work: Mode::Animation,
            ..Default::default()
        };
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Skin_Checker.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        let size = (1400., 1000.);
        warm(&mut ui, Some(&asset), size);
        let scene = ui.scene;
        let to_uv = |p: glam::Vec3| Some([0.5 + p.x * 0.05, 0.5 - p.y * 0.05]);
        let gizmo = crate::joint_gizmo::build(
            asset.document().id().0,
            ad_document::NodeId(1),
            0,
            0.25,
            glam::Mat4::IDENTITY,
            glam::Mat4::IDENTITY,
            glam::Quat::IDENTITY.to_array(),
            [0., 0., 0.],
            false,
            crate::joint_gizmo::RADIUS_PX,
            Some(glam::Vec3::Z),
            glam::Vec3::NEG_Z,
            glam::Vec2::new(scene.width(), scene.height()),
            to_uv,
        )
        .unwrap();
        let at = |p: [f32; 2]| scene.min + egui::vec2(p[0] * scene.width(), p[1] * scene.height());
        ui.joint_gizmo = Some(gizmo.clone());
        warm(&mut ui, Some(&asset), size);
        // Arrow X: drag to the right moves the joint along +X.
        let tip = at(gizmo.arrows[0].unwrap());
        let steps = drag(&mut ui, Some(&asset), tip, egui::vec2(60., 0.), size);
        let preview = steps
            .iter()
            .rev()
            .find_map(|a| a.animation_preview.flatten());
        assert!(preview.is_some_and(|c| c.kind == TrackKind::Translation && c.value[0] > 0.));
        let key = steps
            .iter()
            .find_map(|a| a.animation_key)
            .expect("a key on release");
        assert_eq!((key.clip, key.time, key.remove), (0, 0.25, false));
        assert_eq!(key.channel.kind, TrackKind::Translation);
        assert!(key.channel.value[0] > 0. && key.channel.value[1].abs() < 1e-4);
        // Z ring (facing the camera): hover first, then drag along it.
        let ring = &gizmo.rings[2];
        let from = at(ring[0].unwrap());
        let to = at(ring[6].unwrap());
        for _ in 0..2 {
            let mut input = raw(size.0, size.1);
            input.events = vec![egui::Event::PointerMoved(from)];
            let (out, _, _) = ui.layout(input, Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        assert!(ui.pointer_on_gizmo, "the ring owns the left button");
        let steps = drag(&mut ui, Some(&asset), from, to - from, size);
        let key = steps
            .iter()
            .find_map(|a| a.animation_key)
            .expect("a key on release");
        assert_eq!(key.channel.kind, TrackKind::Rotation);
        let q = glam::Quat::from_array(key.channel.value);
        let (axis, angle) = q.to_axis_angle();
        assert!(angle > 0.3 && axis.z.abs() > 0.99, "{axis} {angle}");
        // RIG-02 twist: the inner yellow ring turns about the bone (+Z here,
        // towards the camera), inside the Z ring and apart from it.
        let (bone, twist, _) = gizmo.twist.clone().expect("a bone");
        assert_eq!(bone, [0., 0., 1.]);
        let from = at(twist[0].unwrap());
        let to = at(twist[6].unwrap());
        for _ in 0..2 {
            let mut input = raw(size.0, size.1);
            input.events = vec![egui::Event::PointerMoved(from)];
            let (out, _, _) = ui.layout(input, Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let steps = drag(&mut ui, Some(&asset), from, to - from, size);
        let key = steps
            .iter()
            .find_map(|a| a.animation_key)
            .expect("a twist key on release");
        assert_eq!(key.channel.kind, TrackKind::Rotation);
        let (axis, angle) = glam::Quat::from_array(key.channel.value).to_axis_angle();
        assert!(angle > 0.3 && axis.z.abs() > 0.99, "{axis} {angle}");
    }
    /// ADR-0075 step 2: the Rig mode's gizmo moves the joint at rest —
    /// arrows only (no rings, no twist), no key preview, one rest edit on
    /// release with the bar's «Дочерние остаются».
    #[test]
    fn the_rig_gizmo_moves_a_joint_at_rest_with_one_edit() {
        let mut ui = ViewerUi {
            work: Mode::Rig,
            ..Default::default()
        };
        let asset = fixture("Skin_Checker.glb");
        let size = (1400., 1000.);
        warm(&mut ui, Some(&asset), size);
        let scene = ui.scene;
        let mut gizmo = crate::joint_gizmo::build(
            asset.document().id().0,
            ad_document::NodeId(1),
            0,
            0.,
            glam::Mat4::IDENTITY,
            glam::Mat4::IDENTITY,
            glam::Quat::IDENTITY.to_array(),
            [0.5, 0., 0.],
            false,
            crate::joint_gizmo::RADIUS_PX,
            Some(glam::Vec3::Z),
            glam::Vec3::NEG_Z,
            glam::Vec2::new(scene.width(), scene.height()),
            |p: glam::Vec3| Some([0.5 + p.x * 0.05, 0.5 - p.y * 0.05]),
        )
        .unwrap();
        gizmo.rest = true;
        let at = |p: [f32; 2]| scene.min + egui::vec2(p[0] * scene.width(), p[1] * scene.height());
        ui.context.data_mut(|d| {
            d.insert_temp(skeleton_ui::rest_hold_id(asset.document().id().0), true);
        });
        ui.joint_gizmo = Some(gizmo.clone());
        warm(&mut ui, Some(&asset), size);
        // A ring point is not a handle at rest.
        let ring = at(gizmo.rings[2][0].unwrap());
        for _ in 0..2 {
            let mut input = raw(size.0, size.1);
            input.events = vec![egui::Event::PointerMoved(ring)];
            let (out, _, _) = ui.layout(input, Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        assert!(!ui.pointer_on_gizmo, "no rings at rest");
        let tip = at(gizmo.arrows[1].unwrap());
        let steps = drag(&mut ui, Some(&asset), tip, egui::vec2(0., -60.), size);
        assert!(
            steps
                .iter()
                .all(|a| a.animation_preview.is_none() && a.animation_key.is_none())
        );
        let edit = steps
            .iter()
            .find_map(|a| a.joint_edit.clone())
            .expect("a rest edit");
        let ad_document::JointEdit::Rest {
            node,
            translation,
            hold,
        } = edit
        else {
            panic!("{edit:?}");
        };
        assert_eq!(node, ad_document::NodeId(1));
        assert!(hold, "the bar's choice");
        assert!(
            translation[1] > 0. && (translation[0] - 0.5).abs() < 1e-4,
            "{translation:?}"
        );
    }
    /// ADR-0075 step 2: Rig has the skeleton on the left and its bar at the
    /// bottom; the other modes have neither.
    #[test]
    fn the_rig_mode_has_the_skeleton_left_and_its_bar_below() {
        let asset = fixture("Skin_Checker.glb");
        for mode in [Mode::Basic, Mode::Rig, Mode::Animation] {
            let mut ui = ViewerUi {
                work: mode,
                ..Default::default()
            };
            warm(&mut ui, Some(&asset), (1600., 1000.));
            let (out, _, _) = ui.layout(raw(1600., 1000.), Some(&asset), false);
            let text = format!("{:?}", out.shapes);
            out.drop_without_applying_deltas();
            let rig = mode == Mode::Rig;
            assert_eq!(ui.rig_bar_rect.is_positive(), rig, "{mode:?}: bar");
            assert_eq!(text.contains("Дочерние остаются"), rig, "{mode:?}");
            assert_eq!(ui.skeleton_rect.is_positive(), rig, "{mode:?}: left block");
            if rig {
                assert!(
                    ui.rig_bar_rect.left() > ui.scene.left(),
                    "inside the viewport"
                );
                assert!(
                    ui.skeleton_rect.right() <= ui.scene.left() + 1.,
                    "left of the viewport"
                );
            }
        }
    }
    /// ADR-0075 step 3: Animation has the clips and the chosen clip's
    /// nodes on the left (not on a narrow window) and the morph sliders on
    /// the right; Rig and Basic have neither.
    #[test]
    fn the_animation_mode_has_clips_left_and_morphs_right() {
        let animated = fixture("Animation_Checker.glb");
        let morph = fixture("Morph_Checker.glb");
        let name = animated.document().animation_clips()[0].name.clone();
        for mode in [Mode::Basic, Mode::Rig, Mode::Animation] {
            let mut ui = ViewerUi {
                work: mode,
                show_summary: true,
                playback: crate::rig_playback::Controls {
                    clip: Some(0),
                    ..Default::default()
                },
                ..Default::default()
            };
            warm(&mut ui, Some(&animated), (1600., 1000.));
            let (out, _, _) = ui.layout(raw(1600., 1000.), Some(&animated), false);
            let text = format!("{:?}", out.shapes);
            out.drop_without_applying_deltas();
            let animation = mode == Mode::Animation;
            assert_eq!(
                ui.clips_rect.is_positive(),
                animation,
                "{mode:?}: left block"
            );
            assert_eq!(text.contains("Узлы клипа"), animation, "{mode:?}");
            if animation {
                assert!(text.contains(&name), "the clip is listed");
                assert!(ui.clips_rect.right() <= ui.scene.left() + 1.);
                // A narrow window keeps the viewport for the timeline.
                warm(&mut ui, Some(&animated), (1100., 800.));
                assert!(!ui.clips_rect.is_positive());
                assert!(ui.bar_rect.is_positive());
            }
            warm(&mut ui, Some(&morph), (1600., 1000.));
            let (out, _, _) = ui.layout(raw(1600., 1000.), Some(&morph), false);
            let text = format!("{:?}", out.shapes);
            out.drop_without_applying_deltas();
            assert_eq!(
                text.contains("Морф-цели"),
                animation,
                "{mode:?}: morph sliders"
            );
        }
    }
    /// ADR-0075 step 4: Basic's bottom block switches the model and the
    /// object gizmo and asks for «На пол» / «В центр»; the other modes do
    /// not have it.
    #[test]
    fn the_basic_bar_switches_gizmos_and_places_the_model() {
        let asset = fixture("Twin_Cubes.glb");
        let size = (1600., 1000.);
        for mode in [Mode::Rig, Mode::Animation] {
            let mut ui = ViewerUi {
                work: mode,
                ..Default::default()
            };
            warm(&mut ui, Some(&asset), size);
            assert!(!ui.basic_bar_rect.is_positive(), "{mode:?}");
        }
        let mut ui = ViewerUi {
            model_gizmo_on: false,
            ..Default::default()
        };
        ui.tree.replace(asset.document());
        warm(&mut ui, Some(&asset), size);
        for (w, h) in [(1100., 800.), (900., 700.), (1600., 1000.)] {
            warm(&mut ui, Some(&asset), (w, h));
            let (bar, corner) = (ui.basic_bar_rect, ui.corner_rect);
            assert!(bar.is_positive(), "{w}");
            assert!(
                ui.scene.contains_rect(bar),
                "{w}: {bar:?} in {:?}",
                ui.scene
            );
            assert!(!bar.intersects(corner), "{w}: {bar:?} clear of {corner:?}");
            // Owner 14.12: and clear of «Compare» and the lamp switch.
            let left = ui.bottom_left_rect;
            assert!(left.is_positive(), "{w}");
            assert!(!bar.intersects(left), "{w}: {bar:?} clear of {left:?}");
        }
        // The model gizmo on, then off.
        let [model, object] = ui.basic_gizmo_rects;
        click(&mut ui, Some(&asset), model, size);
        assert!(ui.model_gizmo_on && ui.object_gizmo.is_none());
        click(&mut ui, Some(&asset), model, size);
        assert!(!ui.model_gizmo_on);
        // Without a selection the object gizmo is off; with one it takes it.
        click(&mut ui, Some(&asset), object, size);
        assert!(ui.object_gizmo.is_none());
        let node = asset.document().roots()[0];
        ui.tree.select_only(Some(node));
        warm(&mut ui, Some(&asset), size);
        let object = ui.basic_gizmo_rects[1];
        click(&mut ui, Some(&asset), object, size);
        assert_eq!(ui.object_gizmo, Some(node));
        assert!(ui.model_gizmo_on);
        // «На пол» and «В центр» ask for a placement.
        let [floor, centre] = ui.basic_place_rects;
        assert!(click(&mut ui, Some(&asset), floor, size).place.is_some());
        assert!(click(&mut ui, Some(&asset), centre, size).place.is_some());
    }
    /// ADR-0076 P9.1: «Сбросить настройки вида?» asks first; «Сбросить»
    /// sends the reset and closes the question.
    #[test]
    fn resetting_the_view_settings_asks_first() {
        let mut ui = ViewerUi {
            confirm_reset_view: true,
            ..Default::default()
        };
        let size = (1400., 900.);
        warm(&mut ui, None, size);
        let rect = ui.reset_view_rect;
        assert!(rect.is_positive());
        let actions = click(&mut ui, None, rect, size);
        assert!(actions.reset_view_settings && !ui.confirm_reset_view);
    }
    /// ADR-0076 P9.3: the start window offers the unsaved edits:
    /// «Восстановить» and «Удалить» ask for them.
    #[test]
    fn the_unsaved_edits_are_offered_with_restore_and_remove() {
        let offer = RecoveryOffer {
            name: "Робот.glb".into(),
            source: Some("D:/models/Робот.glb".into()),
            saved: "2026-12-11 10:00:00 UTC".into(),
            revision: 3,
        };
        let mut ui = ViewerUi {
            recovery: Some(offer),
            ..Default::default()
        };
        let size = (1400., 900.);
        warm(&mut ui, None, size);
        let (out, _, _) = ui.layout(raw(size.0, size.1), None, false);
        let text = format!("{:?}", out.shapes);
        out.drop_without_applying_deltas();
        assert!(text.contains("Несохранённые правки") && text.contains("Робот.glb"));
        let recover = ui.recover_rect;
        assert!(click(&mut ui, None, recover, size).recover);
        let discard = ui.discard_recovery_rect;
        assert!(click(&mut ui, None, discard, size).discard_recovery);
    }
    /// ADR-0076 P9.2: the start notice about a crashed run closes.
    #[test]
    fn the_previous_crash_notice_shows_and_closes() {
        let mut ui = ViewerUi {
            previous_crash: Some(Some(std::path::PathBuf::from("crash-x-1.txt"))),
            ..Default::default()
        };
        let size = (1400., 900.);
        warm(&mut ui, None, size);
        let (out, _, _) = ui.layout(raw(size.0, size.1), None, false);
        let text = format!("{:?}", out.shapes);
        out.drop_without_applying_deltas();
        assert!(text.contains("Открыть отчёт") && text.contains("crash-x-1.txt"));
        let rect = ui.crash_close_rect;
        click(&mut ui, None, rect, size);
        assert!(ui.previous_crash.is_none());
    }
    /// ADR-0076 P9.5: a skeleton of 2000 joints in one chain, its deepest
    /// joint selected (the Rig tree opens the path to it) — drawn on a
    /// test thread's ordinary stack without running out of it.
    #[test]
    fn a_very_deep_skeleton_draws_without_running_out_of_stack() {
        use serde_json::json;
        let joints = 2000usize;
        let mut bin = Vec::new();
        for v in [0f32, 0., 0., 1., 0., 0., 0., 1., 0.] {
            bin.extend(v.to_le_bytes());
        }
        for i in [0u16, 1, 2] {
            bin.extend(i.to_le_bytes());
        }
        bin.extend([0, 0]);
        let joints_at = bin.len();
        for _ in 0..3 {
            bin.extend([0u8, 0, 0, 0]);
        }
        let weights_at = bin.len();
        for _ in 0..3 {
            for w in [1f32, 0., 0., 0.] {
                bin.extend(w.to_le_bytes());
            }
        }
        let binds_at = bin.len();
        for _ in 0..joints {
            for v in [
                1f32, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
            ] {
                bin.extend(v.to_le_bytes());
            }
        }
        // Node 0 holds the mesh; nodes 1..=joints are a chain of joints.
        let mut nodes = vec![json!({"mesh": 0, "skin": 0})];
        for j in 0..joints {
            let mut node = json!({"name": format!("J{j}"), "translation": [0, 0.01, 0]});
            if j + 1 < joints {
                node["children"] = json!([j + 2]);
            }
            nodes.push(node);
        }
        let doc = json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 36},
                {"buffer": 0, "byteOffset": 36, "byteLength": 6},
                {"buffer": 0, "byteOffset": joints_at, "byteLength": 12},
                {"buffer": 0, "byteOffset": weights_at, "byteLength": 48},
                {"buffer": 0, "byteOffset": binds_at, "byteLength": joints * 64}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]},
                {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"},
                {"bufferView": 2, "componentType": 5121, "count": 3, "type": "VEC4"},
                {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC4"},
                {"bufferView": 4, "componentType": 5126, "count": joints, "type": "MAT4"}
            ],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "JOINTS_0": 2, "WEIGHTS_0": 3}, "indices": 1}]}],
            "skins": [{"joints": (1..=joints).collect::<Vec<_>>(), "inverseBindMatrices": 4}],
            "nodes": nodes,
            "scenes": [{"nodes": [0, 1]}],
            "scene": 0
        });
        let mut text = serde_json::to_vec(&doc).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let mut glb = Vec::new();
        for word in [
            0x46546c67u32,
            2,
            (28 + text.len() + bin.len()) as u32,
            text.len() as u32,
            0x4e4f534a,
        ] {
            glb.extend(word.to_le_bytes());
        }
        glb.extend(text);
        glb.extend((bin.len() as u32).to_le_bytes());
        glb.extend(0x004e4942u32.to_le_bytes());
        glb.extend(bin);
        let path =
            std::env::temp_dir().join(format!("ad-deep-skeleton-{}.glb", std::process::id()));
        std::fs::write(&path, &glb).unwrap();
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: path.clone(),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        let _ = std::fs::remove_file(&path);
        let document = asset.document();
        assert_eq!(document.rig().unwrap().skins[0].joints.len(), joints);
        let mut ui = ViewerUi {
            work: Mode::Rig,
            show_skeleton: true,
            ..Default::default()
        };
        let deepest = ad_document::NodeId(joints);
        ui.context.data_mut(|d| {
            d.insert_temp(skeleton_ui::joint_id(document.id().0), deepest);
        });
        warm(&mut ui, Some(&asset), (1600., 1000.));
        let (out, _, _) = ui.layout(raw(1600., 1000.), Some(&asset), false);
        let text = format!("{:?}", out.shapes);
        out.drop_without_applying_deltas();
        assert!(
            text.contains(&format!("J{}", joints - 1)),
            "the deepest joint is listed"
        );
    }
    #[test]
    fn lamp_gizmo_captures_the_pointer_and_reports_drags() {
        let mut ui = ViewerUi::default();
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Pbr_Factors.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        ui.lamp_gizmo = Some(LampGizmo {
            lamp: [0.7, 0.3],
            center: [0.5, 0.5],
            ..Default::default()
        });
        // A new egui area is measured invisibly on its first frame.
        for _ in 0..2 {
            let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let at = ui.lamp_gizmo_rect.center();
        assert!(ui.scene.contains(at), "gizmo inside the viewport");
        let mut drags = Vec::new();
        let steps = [
            vec![egui::Event::PointerMoved(at)],
            vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }],
            vec![egui::Event::PointerMoved(at + egui::vec2(15., 0.))],
            vec![egui::Event::PointerMoved(at + egui::vec2(30., -10.))],
            vec![egui::Event::PointerButton {
                pos: at + egui::vec2(30., -10.),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        ];
        for (i, events) in steps.into_iter().enumerate() {
            let mut input = raw(1400., 1000.);
            input.events = events;
            let (out, _, actions) = ui.layout(input, Some(&asset), false);
            if i == 0 {
                assert!(
                    ui.context.egui_wants_pointer_input(),
                    "camera must not orbit"
                );
            }
            drags.extend(actions.lamp_drag);
            out.drop_without_applying_deltas();
        }
        let total = drags
            .iter()
            .fold([0., 0.], |a, d| [a[0] + d[0], a[1] + d[1]]);
        assert!(total[0] > 0. && total[1] < 0., "{drags:?}");
        // Hidden icon or off-screen lamp: the viewport pointer is the camera's.
        for (icon, lamp) in [(false, [0.7, 0.3]), (true, [1.5, 0.3])] {
            ui.lamp_icon = icon;
            ui.lamp_gizmo = Some(LampGizmo {
                lamp,
                center: [0.5, 0.5],
                ..Default::default()
            });
            let mut input = raw(1400., 1000.);
            input.events.push(egui::Event::PointerMoved(at));
            let (out, _, _) = ui.layout(input, Some(&asset), false);
            out.drop_without_applying_deltas();
            let mut input = raw(1400., 1000.);
            input.events.push(egui::Event::PointerMoved(at));
            let (out, _, _) = ui.layout(input, Some(&asset), false);
            assert!(!ui.context.egui_wants_pointer_input());
            out.drop_without_applying_deltas();
        }
    }
    #[test]
    fn environment_never_changes_lighting() {
        use ad_render_vulkan::sky::Environment;
        let mut ui = ViewerUi::default();
        assert_eq!(ui.environment, Environment::DarkStudio);
        assert!(!ui.environment_light, "environment light is off by default");
        let before = format!("{:?}", ui.lighting);
        for preset in Environment::ALL {
            ui.environment = preset;
            for on in [true, false] {
                ui.environment_light = on;
                ui.environment_strength = if on { 2. } else { 0.5 };
                assert_eq!(format!("{:?}", ui.lighting), before);
            }
        }
    }
    #[test]
    fn g_key_hides_the_floor_and_restores_the_last_theme() {
        use ad_render_vulkan::grid::FloorTheme;
        let mut ui = ViewerUi::default();
        assert_eq!(
            ui.floor,
            Some(FloorTheme::StudioGrid),
            "studio grid by default"
        );
        ui.floor = Some(FloorTheme::Checker);
        assert!(!ui.toggle_floor());
        assert_eq!(ui.floor, None);
        assert!(ui.toggle_floor());
        assert_eq!(ui.floor, Some(FloorTheme::Checker));
        // Cycling through every theme twice keeps exactly one floor choice.
        for _ in 0..2 {
            for theme in FloorTheme::ALL {
                ui.floor = Some(theme);
                assert_eq!(ui.floor, Some(theme));
            }
        }
    }
    #[test]
    fn history_lines_read_as_past_records_with_counts() {
        let record = crate::history::Record {
            time: 0,
            session: 1,
            model: "m.glb".into(),
            source_bytes: 10,
            action: "remove".into(),
            rule: "G012".into(),
            mesh: Some(0),
            triangles: (3, 3),
            vertices: (9, 7),
            normals: 0,
            left: Some(0),
            complete: true,
            revision: 1,
            actor: crate::history::Actor::Owner,
        };
        assert_eq!(
            history_line(&record),
            "1970-01-01 00:00 UTC · m.glb · Ремонт G012 · примитив #0 · треугольники 3 -> 3 · вершины 9 -> 7 · осталось G012 0 · анализ полный · ревизия 1"
        );
        let save = crate::history::Record {
            action: "save".into(),
            rule: "-".into(),
            mesh: None,
            ..record
        };
        assert!(history_line(&save).contains("Сохранить · ревизия 1"));
        // ADR-0080 (А3): an agent's step names the agent; the owner's do not.
        let by_agent = crate::history::Record {
            actor: crate::history::Actor::agent("surgeon").unwrap(),
            ..save.clone()
        };
        assert!(history_line(&by_agent).ends_with("ревизия 1 · агент surgeon"));
        assert!(!history_line(&save).contains("агент"));
    }
    #[test]
    fn repair_queue_window_lists_planned_steps_and_starts() {
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Geometry_Findings.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        let mut ui = ViewerUi {
            health_page: HealthPage::Repair,
            ..Default::default()
        };
        ui.edit.can_save = true;
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1300., 900.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        // Owner 14.12: the queue is part of «Ремонт», no window to open.
        assert!(ui.queue_start_rect.is_positive());
        let rect = ui.queue_start_rect;
        assert!(click(&mut ui, Some(&asset), rect, (1300., 900.)).queue_start);
        // While running, the window offers Stop instead of Start.
        ui.edit.queue = Some(QueueUi {
            running: true,
            ..Default::default()
        });
        ui.edit.busy = Some("Расчёт".into());
        let actions = click(&mut ui, Some(&asset), rect, (1300., 900.));
        assert!(!actions.queue_start);
    }
    #[test]
    fn repair_queue_opens_on_a_deforming_model() {
        // ADR-0070 §9: the queue is open on a model with a skin, a clip and
        // a morph target; each step asks its own repair rule.
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Deforming_Heal.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        assert!(asset.document().is_read_only());
        let mut ui = ViewerUi {
            health_page: HealthPage::Repair,
            ..Default::default()
        };
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1300., 900.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        assert!(
            ui.queue_start_rect.is_positive(),
            "the queue is in «Ремонт»"
        );
        let rect = ui.queue_start_rect;
        assert!(click(&mut ui, Some(&asset), rect, (1300., 900.)).queue_start);
    }
    #[test]
    fn save_over_working_file_needs_a_working_path_and_unsaved_edits() {
        let mut ui = ViewerUi::default();
        ui.edit.can_save = true;
        ui.edit.can_overwrite = true;
        ui.edit.dirty = true;
        let (out, _, _) = ui.layout(raw(1200., 760.), None, false);
        out.drop_without_applying_deltas();
        assert!(ui.overwrite_rect.is_positive());
        let rect = ui.overwrite_rect;
        let actions = click(&mut ui, None, rect, (1200., 760.));
        assert!(actions.save && !actions.save_copy);
        for (overwrite, dirty) in [(false, true), (true, false)] {
            ui.edit.can_overwrite = overwrite;
            ui.edit.dirty = dirty;
            let actions = click(&mut ui, None, rect, (1200., 760.));
            assert!(!actions.save);
        }
    }
    /// Every non-ASCII character inside UI string literals must exist in the
    /// bundled egui fonts; otherwise it renders as an empty box (found in the
    /// manual G002 check: "992 → 960").
    #[test]
    fn ui_string_literals_use_only_glyphs_present_in_bundled_fonts() {
        let mut ui = ViewerUi::default();
        let (out, _, _) = ui.layout(raw(800., 600.), None, false);
        out.drop_without_applying_deltas();
        let sources = [
            include_str!("viewer_ui.rs"),
            include_str!("diagnostic_ui.rs"),
            include_str!("main.rs"),
        ];
        let mut missing = std::collections::BTreeSet::new();
        for source in sources {
            for line in source.lines() {
                let code = line.split("//").next().unwrap_or("");
                for (i, literal) in code.split('"').enumerate() {
                    if i % 2 == 0 {
                        continue;
                    }
                    for c in literal.chars().filter(|c| !c.is_ascii()) {
                        let present = ui
                            .context
                            .fonts_mut(|f| f.has_glyph(&egui::FontId::proportional(14.), c));
                        if !present {
                            missing.insert(c);
                        }
                    }
                }
            }
        }
        assert!(
            missing.is_empty(),
            "glyphs missing from bundled fonts: {missing:?}"
        );
    }
    #[test]
    fn g001_finding_offers_a_degenerate_repair_preview() {
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Geometry_Findings.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        let mut ui = ViewerUi {
            health_page: HealthPage::Repair,
            ..Default::default()
        };
        for _ in 0..3 {
            let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let actions = {
            let rect = ui.preview_rect;
            click(&mut ui, Some(&asset), rect, (1400., 1000.))
        };
        assert_eq!(
            actions.preview,
            Some((
                ad_document::MeshId(0),
                ad_heal::RepairKind::DegenerateTriangles
            )),
            "the first repairable row is G001"
        );
    }
    #[test]
    fn g003_finding_offers_an_unused_vertex_preview_and_its_window_applies() {
        let asset = crate::imports::prepare(&crate::worker::Request {
            ticket: 1,
            input: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/Geometry_Findings.glb"),
            cancel: ad_document::Cancellation::default(),
        })
        .unwrap();
        let mut ui = ViewerUi {
            health_page: HealthPage::Repair,
            ..Default::default()
        };
        for _ in 0..4 {
            let (out, _, _) = ui.layout(raw(1400., 1000.), Some(&asset), false);
            out.drop_without_applying_deltas();
        }
        let rect = ui
            .preview_rects
            .iter()
            .find(|(kind, _)| *kind == ad_heal::RepairKind::UnusedVertices)
            .expect("a visible G003 row with a preview button")
            .1;
        let actions = click(&mut ui, Some(&asset), rect, (1400., 1000.));
        assert_eq!(
            actions.preview,
            Some((ad_document::MeshId(0), ad_heal::RepairKind::UnusedVertices))
        );
        assert_eq!(asset.document().revision(), 0);
        // The G003 preview window offers Apply like the triangle repairs.
        let mut ui = ViewerUi::default();
        ui.edit.preview = Some(PreviewInfo {
            kind: ad_heal::RepairKind::UnusedVertices,
            before: 5,
            after: 5,
            vertices_before: 5,
            vertices_after: 4,
            appended_bytes: 64,
            references: 2,
            ..preview_info()
        });
        for _ in 0..4 {
            let (out, _, _) = ui.layout(raw(1200., 900.), None, false);
            out.drop_without_applying_deltas();
        }
        assert!(ui.apply_rect.is_positive());
        let rect = ui.apply_rect;
        assert!(click(&mut ui, None, rect, (1200., 900.)).apply);
    }
}
