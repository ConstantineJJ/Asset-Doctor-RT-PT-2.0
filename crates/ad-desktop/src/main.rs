#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// The view-settings JSON is one large json! literal.
#![recursion_limit = "256"]

/// Every diagnostic line also goes to the program log (crate::log).
macro_rules! eprintln {
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        std::eprintln!("{line}");
        crate::log::push(line);
    }};
}

mod accent;
mod agent;
mod agent_edits;
mod agent_pipe;
mod bone_map_ui;
mod camera;
mod card_export;
mod compare;
mod crash;
mod data_dir;
mod diagnostic_ui;
mod edits;
mod finding_focus;
mod flyout;
mod gizmo_paint;
mod handoff;
mod helpers;
mod hint;
mod history;
mod icons;
mod imports;
mod input;
mod joint_fit;
mod joint_gizmo;
mod lamp;
mod log;
mod measure;
mod model_gizmo;
mod model_info;
mod motion_ui;
mod native;
mod picking;
mod queue;
mod recovery;
mod rig_playback;
mod root_motion;
mod saving;
mod scan;
mod skybox;
mod skybox_library;
mod snapshot;
mod ui_model;
mod updates;
mod viewer_ui;
mod window_fit;
mod worker;

use ad_document::{Cancellation, DocumentId, ErrorCode, MeshId};
use ad_render_vulkan::{
    SurfaceSize,
    context::GpuResult,
    renderer::{FrameResult, Renderer, SceneFault},
};
use camera::Camera;
use edits::{
    EditCandidate, EditInput, EditKind, EditOutcome, Edits, PublishError, new_edits, publish_edit,
};
use imports::{Imports, PreparedAsset, new_imports};
use saving::{AfterSave, Confirmed, Guard, SaveInput, SaveTarget, Saves, guard, new_saves};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::{
    io::Cursor,
    sync::Arc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Icon, Window, WindowId},
};
use winit::{
    event::{ElementState, MouseButton, MouseScrollDelta},
    keyboard::{KeyCode, ModifiersState, PhysicalKey},
};

fn icon() -> GpuResult<Icon> {
    let decoder = png::Decoder::new(Cursor::new(include_bytes!(
        "../../../assets/window-icon.png"
    )));
    let mut reader = decoder.read_info()?;
    let mut bytes = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or("Icon output size overflow")?
    ];
    let info = reader.next_frame(&mut bytes)?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err("Bundled icon must be 8-bit RGBA PNG".into());
    }
    bytes.truncate(info.buffer_size());
    Ok(Icon::from_rgba(bytes, info.width, info.height)?)
}

#[derive(Debug)]
enum SmokeStage {
    Initial,
    Resizing(u64),
    /// ADR-0076 P9.6: the window was sent to another place (`--smoke-move-to`).
    Moving(u64, Instant),
    Minimizing(Instant),
    Restoring(u64),
    Closing,
}

struct App {
    renderer: Option<Renderer>,
    window: Option<Arc<Window>>,
    error: Option<String>,
    validation: bool,
    smoke: Option<SmokeStage>,
    started: Instant,
    resize_events: u32,
    saw_resize: bool,
    saw_minimized: bool,
    saw_restore: bool,
    /// ADR-0066: the smoke compared one GPU-skinned frame with the CPU.
    gpu_skin_checked: bool,
    /// --smoke-cycles: extra minimize/restore rounds before closing, and the
    /// smoke time budget that grows with them.
    restore_cycles: u32,
    smoke_budget: Duration,
    minimized_frame_baseline: Option<u64>,
    close_requested: bool,
    suspended: bool,
    closed: bool,
    imports: Imports,
    importing: bool,
    current: Option<PreparedAsset>,
    playback: rig_playback::Playback,
    /// RIG-05: background search for joint fits.
    fit_worker: joint_fit::FitWorker,
    camera: Camera,
    mouse: Option<MouseButton>,
    /// ADR-0043: drag action of the held mouse button.
    mouse_drag: Option<input::Action>,
    /// Bindings file (None in smoke runs without --bindings: never written).
    bindings_path: Option<PathBuf>,
    /// View settings file (None in smoke runs without --view-settings), the
    /// settings last read or written, and a change waiting to settle.
    view_settings_path: Option<PathBuf>,
    view_saved: serde_json::Value,
    view_pending: Option<(serde_json::Value, Instant)>,
    /// A skybox restored from the settings keeps its saved «on» flag.
    skybox_restore_on: Option<bool>,
    smoke_view_change: bool,
    /// Work-Tree overrides were built for this (revision, document, tree rev).
    overrides_key: Option<(u64, ad_document::DocumentId, u64)>,
    /// Smoke: hide the first child node and mark the second.
    smoke_work_tree: bool,
    /// ADR-0048 left-button object drag (active once the pointer moved).
    object_drag: Option<ObjectDrag>,
    /// Where the right button went down (a click opens the context menu).
    press_right: Option<(f64, f64)>,
    /// Picking: draw boxes and node parents of the shown snapshot; where the
    /// left button went down (a click selects).
    pick_cache: Option<PickCache>,
    /// The window mode and frameless switch last given to the OS window.
    applied_window_mode: (viewer_ui::WindowMode, bool),
    /// ADR-0049 updates: background check/download, the start marker the
    /// updater waits for, and the exit for an update.
    updates: updates::Updates,
    update_ok_file: Option<PathBuf>,
    exit_after_start: bool,
    exit_for_update: bool,
    /// Pointer position (pixels) waiting for the hover pick of the next
    /// frame: one pick per frame however many moves arrive.
    hover_request: Option<(f64, f64)>,
    press: Option<(f64, f64)>,
    /// Modifiers held when the left button went down (Shift adds, Ctrl
    /// removes) and the selection box started on empty space.
    press_mods: input::Mods,
    marquee: Option<Marquee>,
    /// Owner 2026-12-16: the model the selection was frozen on; another
    /// model shown (a new file, another Compare model) lifts the freeze.
    frozen_on: Option<ad_document::DocumentId>,
    /// --smoke-freeze: checks the selection freeze once a model is shown.
    smoke_freeze: bool,
    /// ADR-0085: the agent channel (only while «Канал агентов» is on).
    agent: Option<agent_pipe::Channel>,
    agent_registry: std::sync::Arc<ad_agent::tools::Registry>,
    /// The endpoint file this run wrote (removed when the channel closes).
    agent_endpoint: Option<PathBuf>,
    /// The connected agent: connection number and name.
    agent_conn: Option<(u64, String)>,
    /// Scans an agent started: connection, task id, level.
    agent_tasks: Vec<(u64, String, scan::Level)>,
    agent_task_seq: u64,
    /// --smoke-agent: a client in this process talks to the channel.
    smoke_agent: Option<std::thread::JoinHandle<Result<String, String>>>,
    smoke_agent_wanted: bool,
    /// ADR-0085 edits: who the next published step is written for in the
    /// history (the owner unless an agent asked for it).
    edit_actor: history::Actor,
    /// Why the last requested edit ended without a preview or publication.
    edit_note: Option<String>,
    /// The last publication: the new revision, or why it was refused.
    last_publish: Option<Result<u64, String>>,
    /// The agent's edit waiting for its result (answered when it ends).
    agent_edit: Option<agent_edits::Pending>,
    /// The repair preview an agent prepared (and may apply).
    agent_preview: Option<agent_edits::Preview>,
    /// Answers of keyed agent edits: the same key applies once.
    agent_keys: std::collections::VecDeque<(String, serde_json::Value)>,
    /// The agent's queue run: connection, task id and the agent (its
    /// steps are written for it in the history).
    agent_queue: Option<(u64, String, history::Actor)>,
    /// The last (document, revision) announced as `document/changed`.
    agent_seen: Option<(u64, u64)>,
    agent_preview_seq: u64,
    /// The Surgeon handoff being written for an agent.
    agent_handoff: Option<agent_edits::HandoffJob>,
    /// ADR-0087: the (document, revision) the bone map was computed for.
    bone_map_key: Option<(ad_document::DocumentId, u64)>,
    /// ADR-0087 (7.2): the motion check in the background, its latest
    /// result, an agent waiting for it, and the smoke step.
    motions: motion_ui::Motions,
    motion: Option<std::sync::Arc<ad_analysis::motion::MotionReport>>,
    motion_running: bool,
    agent_motion: Option<(u64, String)>,
    smoke_motion: u8,
    smoke_select: bool,
    /// --camera-view: applied once a model is shown.
    initial_view: Option<camera::View>,
    smoke_input: bool,
    input_smoke_done: bool,
    cursor: Option<(f64, f64)>,
    modifiers: ModifiersState,
    initial_path: Option<PathBuf>,
    smoke_import: bool,
    smoke_bad: Option<PathBuf>,
    expected_tag: Option<(DocumentId, u64)>,
    failed_replacement_preserved: bool,
    /// ADR-0031 B3 smoke: re-import the good model with an injected GPU stage
    /// failure and prove the published scene/document stay current.
    smoke_gpu_fault: Option<SceneFault>,
    smoke_good: Option<PathBuf>,
    gpu_fault_armed: bool,
    gpu_fault_preserved: bool,
    edits: Edits,
    editing: bool,
    edit_busy: String,
    edit_started: Instant,
    /// Close/open/drop requested; resolved with the unsaved guard in tick.
    /// Modal dialogs shown from inside a winit window-event handler stay
    /// invisible while the owner window is disabled (observed as a hang).
    pending_guard: Option<AfterSave>,
    /// Save Copy requested; the native dialog opens from tick, not an event.
    pending_save: bool,
    /// «Сохранить» requested (Ctrl+S or button); runs from tick.
    pending_overwrite: bool,
    /// ADR-0040 skybox: dialog requested, background decode, decoded image
    /// waiting for upload.
    pending_skybox_choose: bool,
    pending_skybox_folder: bool,
    /// Viewport size of the last frame (lamp gizmo projection).
    last_view: (u32, u32),
    /// ADR-0041 gizmo drag preview, kept until its placement edit finishes.
    model_preview: Option<model_gizmo::Delta>,
    /// ADR-0082 (review A): the finding shown on the model.
    focus: Option<finding_focus::Focus>,
    /// ADR-0082 smoke: 0 off, 1 show the first finding, 2 shown, 3 logged.
    smoke_focus: u8,
    model_pending: bool,
    /// Ring being turned (its knob follows the preview).
    model_turning: Option<usize>,
    /// Smoke: place, Undo, Redo, then a verified export of the placement.
    /// ADR-0048 smoke: object move, Undo, Redo, delete, verified export.
    smoke_object: bool,
    smoke_place: bool,
    place_smoke_done: bool,
    skybox_job: Option<std::sync::mpsc::Receiver<Result<skybox::Loaded, String>>>,
    pending_skybox: Option<skybox::Loaded>,
    /// File the current model was opened from (or last saved and reopened).
    working_path: Option<PathBuf>,
    /// Path of the import in flight; becomes the working path when published.
    pending_path: Option<PathBuf>,
    /// Working file whose overwrite the user already confirmed once.
    overwrite_confirmed: Option<PathBuf>,
    /// Safe repair queue (HEAL-02, ADR-0038); None when not started.
    queue: Option<queue::Queue>,
    pending_queue_start: bool,
    pending_queue_stop: bool,
    smoke_queue: bool,
    queue_smoke_done: bool,
    /// Repair report history (HEAL-03, ADR-0039); None when disabled.
    history: Option<history::History>,
    /// Prepared, verified but unpublished G002 repair shown in Preview.
    pending_preview: Option<EditCandidate>,
    /// ADR-0031 B4 smoke without UI controls: queued edits on the G002 mesh,
    /// the first optionally with an injected GPU failure.
    smoke_edit: bool,
    edit_fault: Option<SceneFault>,
    edit_queue: VecDeque<EditKind>,
    edit_mesh: Option<MeshId>,
    edit_fault_expected: bool,
    edit_smoke_done: bool,
    saves: Saves,
    saving: bool,
    /// Last state known to exist on disk for the current model (decision 2).
    confirmed: Option<Confirmed>,
    after_save: Option<AfterSave>,
    /// Smoke-only Save Copy sequence: refused existing target, new copy, reopen.
    save_smoke: Option<(PathBuf, u8)>,
    /// ADR-0035 smoke: 0 outside edit + refused Save, 1 waiting, 2 Save,
    /// 3 waiting, 4 reopening, 5 done.
    overwrite_smoke: Option<u8>,
    /// Smoke-only close guard: 1 = answer Cancel, 2 = answer No, 3 = done.
    smoke_guard: u8,
    /// Repair kind exercised by --smoke-edit (default G002).
    smoke_repair: ad_heal::RepairKind,
    ui: viewer_ui::ViewerUi,
    /// ADR-0068 Multi Compare: its models and import queue (kept across
    /// mode switches) and, while Compare is open, the parked Basic state.
    compare: compare::Compare,
    parked: Option<Parked>,
    /// Requests resolved in tick (GPU uploads, native dialogs).
    compare_toggle: bool,
    compare_show: Option<usize>,
    compare_remove: Option<usize>,
    pending_drops: Vec<PathBuf>,
    pending_add_dialog: bool,
    /// «В линейку» requests and a camera fit to all models when they change.
    compare_arrangement: Option<compare::Arrangement>,
    compare_same_height: Option<bool>,
    compare_fit: bool,
    /// ADR-0068 «Вьюпорты»: a camera per slot, requests from the interface,
    /// the slot a camera drag started in and the cells of the last frame
    /// (window pixels).
    compare_cameras: Vec<Camera>,
    compare_submode: Option<compare::SubMode>,
    compare_sync: Option<bool>,
    compare_drag_slot: Option<usize>,
    compare_cells: Vec<(usize, [f32; 4])>,
    /// «Свободный»: the gizmo drag of the chosen model (view only) and the
    /// ring being turned; a reset back to a line.
    free_preview: Option<model_gizmo::Delta>,
    free_turning: Option<usize>,
    compare_free_reset: bool,
    /// ADR-0068: picking data of the Compare models (a click chooses one).
    compare_picks: std::collections::HashMap<u64, picking::PickData>,
    /// ADR-0068 step 5: each slot's clip, requests from the slots and the
    /// block, and whether the Basic scene was posed in Compare (its rest
    /// pose comes back on leaving).
    compare_clips: Vec<CompareClip>,
    compare_clip: Option<(usize, i8)>,
    compare_play_all: Option<bool>,
    /// ADR-0068 step 6 requests: hide / show, solo, show all, open in Basic,
    /// floor highlight.
    compare_hide: Option<(usize, bool)>,
    compare_solo: Option<usize>,
    compare_show_all: bool,
    compare_open_basic: Option<usize>,
    compare_highlight: Option<bool>,
    basic_posed: bool,
    /// The last pose shown per slot (clip, time); None: the rest pose.
    /// ADR-0071 (R11): clicks and the curtain's posed size use it too.
    compare_shown_pose: Vec<Option<(usize, f32)>>,
    /// R11: per slot, the shown pose's triangles for picking, with the
    /// pose they belong to (document, revision, clip, time bits).
    compare_pose_picks: std::collections::HashMap<usize, PosePick>,
    /// ADR-0068 step 8: the Compare measurement (models, stage, timings).
    measure: Option<measure::Measure>,
    /// Owner 2026-12-01: the last click that hit a Compare model; a second
    /// hit on the same model, soon and near it, opens it in Basic (R11).
    compare_last_click: Option<CompareClick>,
    /// Owner 2026-12-16: the last click on empty space in Rig or Animation
    /// (time, pointer); a second one soon after clears the joint selection.
    pose_empty_click: Option<(Instant, f64, f64)>,
    /// When a wheel sizing over the gizmo's centre is published.
    scale_wheel_until: Option<Instant>,
    /// R5: the curtain table's statistics, kept per model state.
    stats_cache: std::cell::RefCell<compare::StatsCache>,
    /// R3: the measurement's result once it ended (None: no measurement).
    measure_status: Option<measure::Status>,
    /// Smoke: files added to Compare after the Basic import, and its stage.
    smoke_compare: Vec<PathBuf>,
    compare_smoke: Option<u8>,
    /// Owner 2026-12-01 smoke (--smoke-clear, after the Compare smoke): back
    /// to Compare, «Очистить сцену», every model gone (Some(3): done).
    smoke_clear: Option<u8>,
    /// ADR-0071 (R10) smoke (--smoke-clear-fault, with --smoke-clear): one
    /// injected GPU failure while leaving Compare and one while clearing.
    smoke_clear_fault: bool,
    /// ADR-0070 smoke (--smoke-morph): the morph slider step (Some(2): done).
    smoke_morph: bool,
    morph_smoke: Option<u8>,
    /// ADR-0075 smoke: Animation plays, Rig and Basic show the rest pose
    /// and keep the clip, Animation plays again.
    smoke_modes: bool,
    /// ADR-0076 P9.6 smoke: move the window here (outer position, physical
    /// pixels) after the resize step — onto a monitor of another scale.
    smoke_move: Option<(i32, i32)>,
    /// ADR-0076 P9.6: scale changes seen (a monitor of another scale).
    scale_changes: u32,
    modes_smoke: Option<u8>,
    /// --smoke-pose (owner 2026-12-16): picking in Animation, also after
    /// Basic and back; the double click that clears it; the gizmo key.
    smoke_pose: bool,
    pose_smoke: Option<(u8, u64)>,
    /// ADR-0076 P9.2 smoke: a main-thread panic after the first frames.
    smoke_crash: bool,
    /// ADR-0076 P9.2: this run's marker; ended on a normal exit.
    session: Option<crash::Session>,
    /// ADR-0076 P9.3: the automatic copy of unsaved edits — this run's
    /// folder (None: not kept, e.g. smoke runs), the state last written,
    /// when the current unsaved state was first seen and the last attempt.
    autosaves: recovery::Autosaves,
    /// ADR-0083: the scan shown in «Здоровье» (Fast from the report until a
    /// deeper one is run), and the worker running a deeper one.
    scan: Option<std::sync::Arc<scan::Scan>>,
    scans: scan::Scans,
    scan_running: Option<scan::Level>,
    /// ADR-0083 smoke: 0 off, 1 start a Full scan, 2 waiting, 3 done.
    smoke_scan: u8,
    /// ADR-0078: the card export worker and whether it is running.
    exports: card_export::Exports,
    exporting: bool,
    /// ADR-0078 smoke: 0 off, 1 export when the report is ready, 2 waiting,
    /// 3 the first finding's picture is being drawn, 4 done.
    smoke_cards: u8,
    /// Plan step 4: pictures of findings drawn without a window, and the
    /// one asked last (finding, revision, colour).
    pictures: snapshot::Pictures,
    picture_asked: Option<(scan::FindingKey, u64, [u8; 3])>,
    /// The picture shown on the card back (kept for «Сохранить снимок…»).
    picture_last: Option<snapshot::Picture>,
    /// Plan step 4: records appended this run, and the model revision and
    /// count the model's history in «Параметры» was read for.
    history_appended: u64,
    model_history_for: Option<(ad_document::DocumentTag, u64)>,
    autosave_folder: Option<PathBuf>,
    autosaved: Option<ad_document::DocumentStamp>,
    autosave_seen: Option<(ad_document::DocumentTag, Instant)>,
    autosave_last: Option<Instant>,
    /// Copies left by runs that did not exit (newest first), the one being
    /// restored, and its folder until this run's own copy replaces it.
    recovery_found: Vec<recovery::Found>,
    recovering: Option<recovery::Found>,
    restored_from: Option<PathBuf>,
    /// ADR-0076 P9.3 smoke: «Восстановить» at start.
    smoke_recover: bool,
}

/// ADR-0068 step 5: a Compare model's clip: controls, the moment playback
/// started (and from which time) and its GPU skinning layout (outer None:
/// not built yet; inner None: CPU pose, e.g. morph targets).
#[derive(Default)]
struct CompareClip {
    controls: rig_playback::Controls,
    anchor: Option<(Instant, f32)>,
    layout: Option<Option<std::sync::Arc<ad_document::SkinLayout>>>,
}

/// Files dropped or chosen together: true when they open in Basic (a single
/// file with nothing open, or — «авто-Compare» off, owner 2026-12-09 —
/// replacing the open model); false when Multi Compare takes them (Compare
/// open, several files, or «авто-Compare» on with a model open).
fn opens_in_basic(
    compare_open: bool,
    model_open: bool,
    files: usize,
    importing: bool,
    auto_compare: bool,
) -> bool {
    !compare_open && files == 1 && !importing && (!model_open || !auto_compare)
}

/// Owner 2026-12-01: two clicks on the same Compare model within this time
/// open it in Basic (the usual Windows double-click time).
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
/// Owner 2026-12-16: the gizmo's wheel sizing is one edit once the wheel
/// has rested this long.
const SCALE_WHEEL_REST: Duration = Duration::from_millis(450);
/// ADR-0071 (R11): the second click of a double click lands this near the
/// first (logical points; scaled by the window's DPI).
const DOUBLE_CLICK_DISTANCE: f64 = 8.;

/// A scene ray in a Compare model's own frame (its place: offset, scale and
/// turn about Y); the ray parameter t stays the scene's.
fn local_ray(
    place: ad_render_vulkan::renderer::ScenePlace,
    origin: glam::Vec3,
    direction: glam::Vec3,
) -> (glam::Vec3, glam::Vec3) {
    let (s, c) = place.yaw.sin_cos();
    let back = |v: glam::Vec3| glam::Vec3::new(c * v.x - s * v.z, v.y, s * v.x + c * v.z);
    (
        back((origin - glam::Vec3::from_array(place.offset)) / place.scale),
        back(direction / place.scale),
    )
}

/// R11: a slot's posed triangles for picking, keyed by the pose they belong
/// to (document, revision, clip, time bits).
type PosePick = (
    (ad_document::DocumentId, u64, usize, u32),
    std::sync::Arc<ad_document::GeometrySnapshot>,
    picking::PickData,
);

/// ADR-0071 (R11): a click in Compare that hit a model's shown triangles.
#[derive(Clone, Copy)]
struct CompareClick {
    slot: usize,
    document: ad_document::DocumentId,
    at: Instant,
    x: f64,
    y: f64,
}

/// ADR-0068: the Basic state put aside while Compare is open. The Basic
/// model, its history and unsaved edits are not changed; Compare may show
/// the model read-only (then it is `App.current` and `current` here is None).
struct Parked {
    current: Option<PreparedAsset>,
    confirmed: Option<Confirmed>,
    working_path: Option<PathBuf>,
    overwrite_confirmed: Option<PathBuf>,
    tree: ui_model::SceneTree,
    camera: Camera,
    /// The Basic clip controls (a playing clip plays on after Compare).
    playback: rig_playback::Controls,
}

impl App {
    fn finish(&mut self, event_loop: &ActiveEventLoop) {
        if self.closed {
            return;
        }
        // R13: closing before the measurement ended is Incomplete (one
        // result line, a non-zero exit).
        if let Some(m) = self.measure.as_mut() {
            self.measure_status = Some(m.abort("closed before the measurement ended"));
        }
        self.save_view_settings(true);
        self.close_agent_channel("AD закрывается");
        // ADR-0076 P9.2: a normal exit — the marker goes; P9.3: the copy of
        // unsaved edits too (closing passed the unsaved question), but not
        // when the program stops on an error.
        if self.error.is_none()
            && let Some(folder) = self.autosave_folder.as_ref()
        {
            recovery::discard(folder);
        }
        if let Some(session) = self.session.take() {
            session.end();
        }
        self.closed = true;
        self.imports.cancel();
        if let Some(renderer) = self.renderer.take() {
            let context = renderer.context();
            let frames = renderer.frames;
            let mesh_frames = renderer.mesh_frames;
            let pbr_frames = renderer.pbr_frames;
            let grid_frames = renderer.grid_frames();
            let sky_frames = renderer.sky_frames();
            let environment_light_frames = renderer.environment_light_frames();
            let ibl_frames = renderer.ibl_frames();
            let panorama_frames = renderer.panorama_frames();
            let wire_frames = renderer.wire_frames();
            let outline_frames = renderer.outline_frames();
            let blend_frames = renderer.blend_frames();
            let shadow_frames = renderer.shadow_frames();
            let wire_supported = renderer.wireframe_supported();
            let mr_frames = renderer.mr_frames;
            let normal_frames = renderer.normal_frames;
            let ao_frames = renderer.occlusion_frames;
            let emission_frames = renderer.emission_frames;
            drop(renderer); // Retire ALL Vulkan objects while native window is alive.
            let errors = context.validation_errors();
            eprintln!(
                "native_shutdown frames={frames} resize_events={} minimized={} restored={} validation_errors={errors}",
                self.resize_events, self.saw_minimized, self.saw_restore
            );
            if errors > 0 {
                self.error
                    .get_or_insert(format!("{errors} Vulkan validation errors"));
            }
            let pbr_required =
                self.ui.lighting.mode == ad_render_vulkan::lighting::ShadingMode::DirectPbr;
            let mr_required = pbr_required
                && self.ui.mr_maps
                && self.current.as_ref().is_some_and(|asset| {
                    asset
                        .snapshot()
                        .draws
                        .iter()
                        .any(|d| d.metallic_roughness_texture.is_some())
                });
            let normal_required = pbr_required
                && self.ui.normal_maps
                && self.current.as_ref().is_some_and(|asset| {
                    asset
                        .snapshot()
                        .draws
                        .iter()
                        .any(|d| d.normal_texture.is_some())
                });
            let ao_required = pbr_required
                && self.ui.ao_maps
                && self.current.as_ref().is_some_and(|asset| {
                    asset
                        .snapshot()
                        .draws
                        .iter()
                        .any(|d| d.occlusion_texture.is_some())
                });
            let emission_required = pbr_required
                && self.ui.emission
                && self.current.as_ref().is_some_and(|asset| {
                    asset
                        .snapshot()
                        .draws
                        .iter()
                        .any(|d| d.emissive_factor.iter().any(|&v| v > 0.))
                });
            if self.smoke.is_some()
                && self.error.is_none()
                && self.smoke_import
                && ((self.current.is_none() && self.smoke_clear != Some(3))
                    || self.smoke_clear.is_some_and(|s| s < 3)
                    || !self.failed_replacement_preserved
                    || (self.smoke_gpu_fault.is_some() && !self.gpu_fault_preserved)
                    || (self.smoke_edit && !self.edit_smoke_done)
                    || (self.smoke_queue && !self.queue_smoke_done)
                    || matches!(self.smoke_scan, 1 | 2)
                    || matches!(self.smoke_cards, 1..=3)
                    || !matches!(self.smoke_guard, 0 | 3)
                    || mesh_frames < 15
                    || (pbr_required && pbr_frames < 15)
                    || (mr_required && mr_frames < 15)
                    || (normal_required && normal_frames < 15)
                    || (ao_required && ao_frames < 15)
                    || (emission_required && emission_frames < 15))
            {
                self.error = Some("Import/rejected-replacement smoke did not complete".into());
            }
            if self.smoke_morph && self.error.is_none() && self.morph_smoke != Some(2) {
                self.error = Some("Morph slider smoke did not complete".into());
            }
            if self.smoke_modes && self.error.is_none() && self.modes_smoke != Some(4) {
                self.error = Some("Mode smoke did not complete".into());
            }
            if self.smoke_pose && self.error.is_none() && self.pose_smoke.is_none_or(|s| s.0 != 4) {
                self.error = Some("Pose pick smoke did not complete".into());
            }
            if self.smoke.is_some() && self.error.is_none() {
                if !self.saw_resize
                    || !self.saw_minimized
                    || !self.saw_restore
                    || !self.close_requested
                    || frames < 15
                {
                    self.error = Some(
                        "Native smoke did not observe every required lifecycle transition".into(),
                    );
                } else {
                    eprintln!(
                        "asset_smoke imported={} mesh_frames={mesh_frames} rejected_replacement_preserved={}",
                        self.current.is_some(),
                        self.failed_replacement_preserved
                    );
                    eprintln!(
                        "lighting_smoke mode={:?} pbr_frames={pbr_frames} mr_frames={mr_frames} normal_frames={normal_frames} ao_frames={ao_frames} emission_frames={emission_frames}",
                        self.ui.lighting.mode
                    );
                    eprintln!("grid_smoke grid_frames={}", grid_frames);
                    eprintln!("blend_smoke blend_frames={blend_frames}");
                    eprintln!(
                        "outline_smoke on={} color={:?} outline_frames={outline_frames}",
                        self.ui.outline_on, self.ui.outline_color
                    );
                    eprintln!(
                        "view_smoke channel={:?} wireframe={} wire_supported={wire_supported} wire_frames={wire_frames} axes={} bounds={} helper_lines={}",
                        self.ui.channel,
                        self.ui.wireframe,
                        self.ui.show_axes,
                        self.ui.show_bounds,
                        self.ui.helper_overlay.as_ref().map_or(0, |o| o.lines.len())
                    );
                    eprintln!(
                        "shadow_smoke shadows={} lamp={} shadow_frames={shadow_frames}",
                        self.ui.shadows, self.ui.lighting.enabled
                    );
                    let (azimuth, elevation) = lamp::angles(self.ui.lighting.direction);
                    eprintln!(
                        "lamp_smoke azimuth={azimuth:.1} elevation={elevation:.1} color={:?} icon={} enabled={}",
                        self.ui.lighting.color, self.ui.lamp_icon, self.ui.lighting.enabled
                    );
                    eprintln!(
                        "environment_smoke environment={} sky_frames={sky_frames} panorama_frames={panorama_frames} light={} light_frames={environment_light_frames} ibl_frames={ibl_frames}",
                        self.ui.environment.label(),
                        self.ui.environment_light
                    );
                    eprintln!(
                        "SMOKE_PASS frames={frames} resize=true minimize=true restore=true close_requested=true validation_enabled={} validation_errors=0",
                        context.validation
                    );
                }
            }
        }
        event_loop.exit();
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: impl std::fmt::Display) {
        self.error = Some(error.to_string());
        self.finish(event_loop);
    }

    fn create(&mut self, event_loop: &ActiveEventLoop) -> GpuResult<()> {
        // ADR-0076 P9.1/P9.6: the window comes back where it was closed, on a
        // monitor that is still there, at that monitor's scale and inside it;
        // the first window is 1200 × 760 logical pixels.
        let monitors: Vec<_> = event_loop.available_monitors().collect();
        let screens: Vec<window_fit::Screen> = monitors
            .iter()
            .map(|monitor| {
                let (at, size) = (monitor.position(), monitor.size());
                window_fit::Screen {
                    x: at.x,
                    y: at.y,
                    width: size.width,
                    height: size.height,
                    scale: monitor.scale_factor(),
                }
            })
            .collect();
        let primary = event_loop
            .primary_monitor()
            .and_then(|p| monitors.iter().position(|m| *m == p));
        let place = self.ui.window_place.filter(viewer_ui::WindowPlace::valid);
        let fitted = window_fit::fit(place, &screens, primary);
        let mut attributes = Window::default_attributes()
            .with_title(format!("{APP_TITLE} | GLB viewer prototype"))
            .with_inner_size(PhysicalSize::new(fitted.width, fitted.height))
            .with_min_inner_size(winit::dpi::LogicalSize::new(
                window_fit::MIN_LOGICAL.0,
                window_fit::MIN_LOGICAL.1,
            ))
            .with_maximized(fitted.maximized)
            .with_window_icon(Some(icon()?));
        if let Some((x, y)) = fitted.position {
            attributes = attributes.with_position(winit::dpi::PhysicalPosition::new(x, y));
        }
        eprintln!(
            "monitors count={} primary={primary:?} screens={}",
            screens.len(),
            screens
                .iter()
                .map(|s| format!("{}x{}@{},{}x{}", s.width, s.height, s.x, s.y, s.scale))
                .collect::<Vec<_>>()
                .join(";")
        );
        if let Some(place) = place {
            eprintln!(
                "window_place restored={}x{} at={},{} on_monitor={} maximized={} rescaled={} clamped={} placed={:?}",
                fitted.width,
                fitted.height,
                place.x,
                place.y,
                fitted.position.is_some(),
                place.maximized,
                fitted.rescaled,
                fitted.clamped,
                fitted.position
            );
        }
        let window = Arc::new(event_loop.create_window(attributes)?);
        let size = window.inner_size();
        let renderer = Renderer::new(
            window.clone(),
            SurfaceSize {
                width: size.width,
                height: size.height,
            },
            self.validation,
            &self.ui.card,
            self.ui.vsync,
        )?;
        // ADR-0076 P9.1: the cards for «Графика» and the one opened.
        self.ui.cards = renderer.cards().to_vec();
        self.ui.card_in_use = renderer.card().to_owned();
        eprintln!(
            "graphics card={} cards={} vsync={}",
            renderer.card(),
            renderer.cards().len(),
            renderer.vsync()
        );
        eprintln!(
            "native_window_ready size={}x{} icon=owner_asset",
            size.width, size.height
        );
        eprintln!("ui_icons loaded={}", self.ui.icons.loaded());
        self.window = Some(window);
        self.ui
            .attach(self.window.as_ref().expect("Window created"));
        self.renderer = Some(renderer);
        Ok(())
    }

    /// ADR-0068: the Basic model, wherever Compare keeps it.
    fn basic_asset(&self) -> Option<&PreparedAsset> {
        match self.parked.as_ref() {
            Some(parked) => parked.current.as_ref().or_else(|| {
                (self.compare.shown.is_some() && self.compare.shown == self.compare.basic_slot())
                    .then_some(self.current.as_ref())
                    .flatten()
            }),
            None => self.current.as_ref(),
        }
    }
    /// «Открыть…» / Ctrl+O. With a model open (or in Compare) the chosen
    /// files are added to Compare (owner 2026-11-28); otherwise one file
    /// opens in Basic, several start Compare.
    fn open_requested(&mut self) {
        if self.current.is_some() || self.parked.is_some() {
            self.pending_add_dialog = true;
        } else {
            self.pending_guard = Some(AfterSave::Choose);
        }
    }
    /// Files chosen or dropped together.
    fn route_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        // A single file opens in Basic when nothing is open, and — owner
        // 2026-12-09, «авто-Compare» off (the default) — replaces the open
        // model (after the unsaved-edits question). With it on, or with
        // several files, Multi Compare takes them.
        if opens_in_basic(
            self.parked.is_some(),
            self.current.is_some(),
            paths.len(),
            self.importing,
            self.ui.auto_compare,
        ) {
            let path = paths.into_iter().next().expect("One path");
            eprintln!(
                "route_single replace={} auto_compare={}",
                self.current.is_some(),
                self.ui.auto_compare
            );
            self.pending_guard = Some(AfterSave::Open(path));
            return;
        }
        if self.parked.is_none() && !self.enter_compare() {
            return;
        }
        let refused = self.compare.enqueue(paths);
        if !refused.is_empty() {
            self.ui.set_status(
                format!("Все 10 мест заняты; не добавлено: {}", refused.join(", ")),
                true,
            );
        }
        self.title();
    }
    /// Opens Compare: parks the Basic state; the Basic model stays shown in
    /// its slot (read-only) until another slot is chosen.
    fn enter_compare(&mut self) -> bool {
        if self.parked.is_some() {
            return true;
        }
        if self.importing
            || self.editing
            || self.saving
            || self.queue.as_ref().is_some_and(queue::Queue::running)
        {
            self.ui.set_status(
                "Compare: дождитесь окончания загрузки, правки или сохранения",
                true,
            );
            return false;
        }
        let basic_playback = self.playback.controls;
        self.playback.reset();
        self.ui.playback = self.playback.controls;
        self.fit_worker.cancel();
        self.ui.fit = joint_fit::FitState::default();
        self.ui.root_path.motion = None;
        self.reset_gizmo_state();
        self.pending_preview = None;
        self.object_drag = None;
        self.ui.hover_node = None;
        // ADR-0068 §2: the Compare scenes share 75 % of the device memory.
        if let Some(renderer) = self.renderer.as_ref() {
            let device = renderer.device_local_bytes();
            if device > 0 {
                self.compare.gpu_budget = device / 4 * 3;
            }
        }
        self.parked = Some(Parked {
            current: None,
            confirmed: self.confirmed.take(),
            working_path: self.working_path.take(),
            overwrite_confirmed: self.overwrite_confirmed.take(),
            tree: std::mem::take(&mut self.ui.tree),
            camera: self.camera.clone(),
            playback: basic_playback,
        });
        self.compare.shown = None;
        if let Some(asset) = self.current.as_ref() {
            self.compare.shown = self.compare.place_basic(asset.document().name());
            self.ui.tree.replace(asset.document());
        }
        self.pick_cache = None;
        self.overrides_key = None;
        self.compare_fit = true;
        eprintln!(
            "compare_entered models={} basic_slot={:?} gpu_budget={}",
            self.compare.count(),
            self.compare.basic_slot(),
            self.compare.gpu_budget
        );
        self.ui
            .set_status("Multi Compare · Enter — вернуться в Basic", false);
        self.title();
        true
    }
    /// Gives the shown model back to its slot (or to the parked Basic).
    fn put_back_shown(&mut self) {
        let Some(asset) = self.current.take() else {
            return;
        };
        match self.compare.shown {
            Some(slot) if Some(slot) == self.compare.basic_slot() => {
                if let Some(parked) = self.parked.as_mut() {
                    parked.current = Some(asset);
                }
            }
            Some(slot) => self.compare.give_back(slot, asset),
            None => {
                if let Some(parked) = self.parked.as_mut() {
                    parked.current = Some(asset);
                }
            }
        }
        self.compare.shown = None;
    }
    /// Makes a slot the chosen model (title, camera focus). Every Compare
    /// model is drawn; choosing one moves no GPU data.
    fn show_slot(&mut self, slot: usize) -> GpuResult<()> {
        self.choose_slot(slot, true)
    }
    /// Makes a slot the chosen model; `focus` turns the camera to it (a
    /// slot click), a click in the scene leaves the camera where it is.
    fn choose_slot(&mut self, slot: usize, focus: bool) -> GpuResult<()> {
        if self.parked.is_none() || self.compare.shown == Some(slot) {
            return Ok(());
        }
        let basic = self.compare.basic_slot() == Some(slot);
        let next = if basic {
            self.parked.as_mut().and_then(|p| p.current.take())
        } else {
            self.compare.take(slot)
        };
        let Some(next) = next else {
            return Ok(());
        };
        self.put_back_shown();
        self.ui.tree.replace(next.document());
        eprintln!(
            "compare_shown slot={slot} document={} basic={basic}",
            next.document().id().0
        );
        self.current = Some(next);
        self.compare.shown = Some(slot);
        // The camera turns to the chosen model where it stands.
        if let Some((_, _, bounds, _, _)) = self
            .compare_layout()
            .into_iter()
            .find(|entry| entry.0 == slot && focus)
        {
            self.camera.fit(bounds);
        }
        self.pick_cache = None;
        self.overrides_key = None;
        self.title();
        Ok(())
    }
    /// The first occupied slot, the Basic one first.
    fn first_slot(&self) -> Option<usize> {
        self.compare
            .basic_slot()
            .or_else(|| self.compare.slots.iter().position(Option::is_some))
    }
    /// Every Compare model: slot, document, placed bounds, place and
    /// whether it is the Basic model (slot order).
    fn compare_layout(
        &self,
    ) -> Vec<(
        usize,
        ad_document::DocumentId,
        ad_document::Bounds,
        ad_render_vulkan::renderer::ScenePlace,
        bool,
    )> {
        self.compare_layout_with(true)
    }
    /// The layout; `preview`: the chosen model follows its gizmo drag.
    fn compare_layout_with(
        &self,
        preview: bool,
    ) -> Vec<(
        usize,
        ad_document::DocumentId,
        ad_document::Bounds,
        ad_render_vulkan::renderer::ScenePlace,
        bool,
    )> {
        let mut models = Vec::new();
        for (slot, entry) in self.compare.slots.iter().enumerate() {
            let Some(entry) = entry.as_ref().filter(|e| !e.hidden) else {
                continue;
            };
            let (asset, basic) = match &entry.holder {
                compare::Holder::Basic => (self.basic_asset(), true),
                compare::Holder::Loaded(Some(asset)) => (Some(asset.as_ref()), false),
                compare::Holder::Loaded(None) => (self.current.as_ref(), false),
            };
            if let Some(asset) = asset {
                models.push((slot, asset.document().id(), asset.snapshot().bounds, basic));
            }
        }
        let bounds: Vec<ad_document::Bounds> = models.iter().map(|m| m.2).collect();
        let places = match self.compare.submode {
            compare::SubMode::Viewports => {
                compare::arrange_apart(&bounds, self.compare.same_height)
            }
            compare::SubMode::Lineup => {
                compare::arrange(&bounds, self.compare.arrangement, self.compare.same_height)
            }
            // Owner 2026-11-28: placed by hand; a model without a place yet
            // starts where a line would put it.
            compare::SubMode::Free => {
                let seeds = compare::arrange(&bounds, compare::Arrangement::Line, false);
                models
                    .iter()
                    .zip(seeds)
                    .map(|(model, seed)| {
                        let base = self.compare.free[model.0].unwrap_or(seed);
                        match self.free_preview.filter(|_| preview) {
                            Some(d) if self.compare.shown == Some(model.0) => {
                                compare::compose(base, d.pivot, d.factor, d.turned, d.offset)
                            }
                            _ => base,
                        }
                    })
                    .collect()
            }
        };
        models
            .into_iter()
            .zip(places)
            .map(|((slot, id, bounds, basic), place)| {
                (
                    slot,
                    id,
                    compare::placed_bounds(&bounds, &place),
                    place,
                    basic,
                )
            })
            .collect()
    }
    /// The model of a slot, wherever it is kept.
    fn slot_asset(&self, slot: usize) -> Option<&PreparedAsset> {
        match &self.compare.slots.get(slot)?.as_ref()?.holder {
            compare::Holder::Basic => self.basic_asset(),
            compare::Holder::Loaded(Some(asset)) => Some(asset.as_ref()),
            compare::Holder::Loaded(None) => self.current.as_ref(),
        }
    }
    /// The interface view of Compare with each model's clips.
    fn compare_view(&self) -> compare::View {
        let mut view = self.compare.view();
        if view.submode == compare::SubMode::Lineup
            && let Some(shown) = view.shown
            && let Some((_, _, placed, _, _)) = self
                .compare_layout_with(false)
                .into_iter()
                .find(|m| m.0 == shown)
        {
            let (w, h) = self.last_view;
            view.chosen_ring = compare::floor_ring(placed)
                .into_iter()
                .map(|p| self.camera.project(p, w, h))
                .collect();
        }
        // ADR-0068 step 7: the table only when its curtain is open.
        if self.ui.curtain_open() {
            let mut cache = self.stats_cache.borrow_mut();
            // Owner 2026-12-08: sizes at rest or in the pose each model shows.
            let posed = self.ui.compare_size_mode == compare::SizeMode::Pose;
            view.stats = (0..compare::SLOTS)
                .filter_map(|slot| {
                    let pose = self.compare_shown_pose[slot].filter(|_| posed);
                    self.slot_asset(slot)
                        .map(|a| cache.get_posed(slot, a, pose))
                })
                .collect();
        }
        for (slot, entry) in view.slots.iter_mut().enumerate() {
            let (Some(entry), Some(asset)) = (entry.as_mut(), self.slot_asset(slot)) else {
                continue;
            };
            let clips = asset.document().animation_clips();
            let controls = self.compare_clips[slot].controls;
            entry.clips = clips.len();
            entry.playing = controls.playing;
            entry.clip = controls
                .clip
                .and_then(|c| clips.get(c))
                .map(|c| c.name.clone());
        }
        view
    }
    /// A slot's clip button: -1 previous, 0 play / pause, +1 next.
    fn compare_clip_command(&mut self, slot: usize, step: i8) {
        let Some(asset) = self.slot_asset(slot) else {
            return;
        };
        let durations: Vec<f32> = asset
            .document()
            .animation_clips()
            .iter()
            .map(|clip| clip.duration)
            .collect();
        let state = &mut self.compare_clips[slot];
        let next = if step == 0 {
            state.controls.toggled(&durations)
        } else {
            state.controls.switched(durations.len(), isize::from(step))
        };
        let Some(next) = next else {
            return;
        };
        state.controls = next;
        state.anchor = next.playing.then(|| (Instant::now(), next.time));
        eprintln!(
            "compare_clip slot={slot} clip={:?} playing={}",
            next.clip, next.playing
        );
    }
    /// ADR-0068 step 5: every playing Compare model gets this moment's pose
    /// — on the GPU (skinning matrices) or, without a GPU layout (morph
    /// targets), as a CPU pose.
    fn advance_compare_clips(&mut self) -> GpuResult<()> {
        if self.parked.is_none() || self.suspended {
            return Ok(());
        }
        let gpu = self.renderer.as_ref().is_some_and(Renderer::gpu_skinning);
        let limits = ad_document::ImportLimits::default();
        let cancel = ad_document::Cancellation::default();
        let basic = self.basic_asset().map(|a| a.document().id());
        for slot in 0..compare::SLOTS {
            if !self.compare_clips[slot].controls.playing {
                continue;
            }
            let Some(asset) = self.slot_asset(slot) else {
                continue;
            };
            let document = asset.document();
            let state = &self.compare_clips[slot];
            let Some(clip) = state
                .controls
                .clip
                .filter(|&c| c < document.animation_clips().len())
            else {
                continue;
            };
            let duration = document.animation_clips()[clip].duration;
            let time = match state.anchor {
                Some((start, from)) if duration > 0. => {
                    (from + start.elapsed().as_secs_f32()) % duration
                }
                _ => state.controls.time,
            };
            let layout = match &state.layout {
                Some(layout) => layout.clone(),
                None if gpu => document
                    .view()
                    .skin_layout(limits, &cancel)
                    .ok()
                    .flatten()
                    .map(std::sync::Arc::new),
                None => None,
            };
            enum Pose {
                Gpu(std::sync::Arc<ad_document::SkinLayout>, Vec<[[f32; 4]; 4]>),
                Cpu(Box<ad_document::GeometrySnapshot>),
            }
            let pose = match &layout {
                Some(layout) => document
                    .view()
                    .pose_matrices(layout, Some((clip, time, None)), &cancel)
                    .map(|m| Pose::Gpu(layout.clone(), m)),
                None => document
                    .view()
                    .animated_snapshot(clip, time, None, limits, &cancel)
                    .map(|snapshot| Pose::Cpu(Box::new(snapshot))),
            };
            let (id, revision) = (document.id(), document.revision());
            let state = &mut self.compare_clips[slot];
            state.layout = Some(layout);
            state.controls.time = time;
            let pose = match pose {
                Ok(pose) => pose,
                Err(error) => {
                    state.controls.playing = false;
                    state.anchor = None;
                    self.ui.set_status(format!("Анимация: {error}"), true);
                    continue;
                }
            };
            let Some(renderer) = self.renderer.as_mut() else {
                continue;
            };
            match pose {
                Pose::Gpu(layout, matrices) => {
                    renderer.set_scene_skin(&layout)?;
                    renderer.set_skin_pose(id, revision, &matrices)?;
                }
                Pose::Cpu(snapshot) => renderer.set_scene_pose(&snapshot)?,
            }
            self.compare_shown_pose[slot] = Some((clip, time));
            if Some(id) == basic {
                self.basic_posed = true;
            }
        }
        Ok(())
    }
    /// ADR-0068 step 8: one step of the measurement; true when it is done.
    fn advance_measure(&mut self) -> bool {
        let Some(mut m) = self.measure.take() else {
            return false;
        };
        let done = self.measure_step(&mut m);
        if done {
            self.measure_status = Some(m.status);
        }
        self.measure = Some(m);
        done
    }
    fn measure_memory(&self, label: &str) {
        let process = native::process_memory();
        let (device, host) = Renderer::buffer_memory_bytes();
        eprintln!(
            "measure_memory at={label} working_set_mb={} private_mb={} compare_cpu_mb={} compare_gpu_mb={} gpu_geometry_mb={} buffers_device_mb={} buffers_host_mb={} models={}",
            measure::megabytes(process.map(|(ws, _)| ws)),
            measure::megabytes(process.map(|(_, private)| private)),
            self.compare.total_bytes() >> 20,
            self.compare.total_gpu_bytes() >> 20,
            measure::megabytes(
                self.renderer
                    .as_ref()
                    .map(|r| r.extra_geometry_bytes() as u64)
            ),
            device >> 20,
            host >> 20,
            self.compare.count()
        );
    }
    /// R3: the files of the models Compare holds now.
    fn compare_paths(&self) -> Vec<PathBuf> {
        self.compare
            .slots
            .iter()
            .flatten()
            .filter_map(|e| e.path.clone())
            .collect()
    }
    fn measure_step(&mut self, m: &mut measure::Measure) -> bool {
        let frames = self.renderer.as_ref().map_or(0, |r| r.frames);
        // Time between frames shown (vsync caps it at the refresh rate).
        let now = Instant::now();
        if let Some((last, at)) = m.last_frame
            && frames > last
        {
            m.durations
                .push(now.duration_since(at).as_secs_f32() * 1000. / (frames - last) as f32);
        }
        if m.last_frame.is_none_or(|(last, _)| frames > last) {
            m.last_frame = Some((frames, now));
        }
        if m.has_failed() {
            m.finish(false);
            return true;
        }
        if m.check_timeout(now) {
            return true;
        }
        let phases = measure::PHASES.len();
        match m.stage {
            0 => {
                self.measure_memory("start");
                eprintln!("measure_start models={}", m.paths.len());
                self.pending_drops = m.paths.clone();
                m.phase_started = now;
                m.stage = 1;
            }
            1 if self.parked.is_some() && !self.compare.is_loading() => {
                eprintln!(
                    "measure_loaded models={} seconds={:.1}",
                    self.compare.count(),
                    m.phase_started.elapsed().as_secs_f32()
                );
                m.check_models("load", &self.compare_paths());
                let started = Instant::now();
                for slot in 0..compare::SLOTS {
                    if let Some(asset) = self.slot_asset(slot) {
                        std::hint::black_box(compare::stats(slot, asset));
                    }
                }
                let uncached = started.elapsed().as_secs_f32() * 1000.;
                for slot in 0..compare::SLOTS {
                    if let Some(asset) = self.slot_asset(slot) {
                        let s = compare::stats(slot, asset);
                        eprintln!(
                            "measure_model slot={slot} file_mb={:.1} vertices={} triangles={} draws={} textures={} texture_mb={:.1} joints={} clips={} name={}",
                            s.file_bytes as f64 / 1048576.,
                            s.vertices,
                            s.triangles,
                            s.draw_calls,
                            s.textures,
                            s.texture_bytes as f64 / 1048576.,
                            s.joints,
                            s.clips,
                            s.name
                        );
                    }
                }
                // R5: what the curtain table cost each frame before the
                // cache (all statistics) and costs with it (a filled cache).
                {
                    let mut cache = self.stats_cache.borrow_mut();
                    for slot in 0..compare::SLOTS {
                        if let Some(asset) = self.slot_asset(slot) {
                            cache.get(slot, asset);
                        }
                    }
                    let started = Instant::now();
                    for slot in 0..compare::SLOTS {
                        if let Some(asset) = self.slot_asset(slot) {
                            cache.get(slot, asset);
                        }
                    }
                    eprintln!(
                        "measure_stats uncached_ms={uncached:.3} cached_ms={:.3}",
                        started.elapsed().as_secs_f32() * 1000.
                    );
                }
                self.measure_memory("loaded");
                m.stage = 2;
            }
            // Each phase: set it up, warm up, then time the frames.
            stage @ 2.. if stage < 2 + phases * 2 => {
                let (name, submode, clips, curtain) = measure::PHASES[(stage - 2) / 2];
                if (stage - 2) % 2 == 0 {
                    self.compare_submode = Some(submode);
                    self.compare_play_all = Some(clips);
                    self.ui.set_curtain(if curtain { 600. } else { 0. });
                    self.compare_fit = true;
                    m.durations.clear();
                    m.pose_ms.clear();
                    m.redraw_ms.clear();
                    m.view_ms.clear();
                    // R13: the composition at the phase's start (a model
                    // dropped or removed meanwhile changes what is timed).
                    m.check_models(&format!("{name}_start"), &self.compare_paths());
                    m.stage += 1;
                } else if m.durations.len() >= measure::WARMUP + measure::FRAMES {
                    m.check_models(&format!("{name}_end"), &self.compare_paths());
                    let mut times: Vec<f32> = m.durations[measure::WARMUP..].to_vec();
                    let average = times.iter().sum::<f32>() / times.len() as f32;
                    times.sort_by(f32::total_cmp);
                    let p95 = times[times.len() * 95 / 100];
                    let max = *times.last().unwrap_or(&0.);
                    let playing = self
                        .compare_clips
                        .iter()
                        .filter(|c| c.controls.playing)
                        .count();
                    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
                    let cpu_poses = self
                        .compare_clips
                        .iter()
                        .filter(|c| c.controls.playing && matches!(c.layout, Some(None)))
                        .count();
                    eprintln!(
                        "measure_cost phase={name} pose_ms={:.2} redraw_ms={:.2} view_ms={:.3} ticks={} redraws={} cpu_poses={cpu_poses} curtain={curtain}",
                        mean(&m.pose_ms),
                        mean(&m.redraw_ms),
                        mean(&m.view_ms),
                        m.pose_ms.len(),
                        m.redraw_ms.len()
                    );
                    eprintln!(
                        "measure_frames phase={name} frames={} avg_ms={average:.2} p95_ms={p95:.2} max_ms={max:.2} fps={:.0} playing={playing}",
                        times.len(),
                        1000. / average.max(0.001)
                    );
                    m.stage += 1;
                }
            }
            // Remove five models and add them again, three times: memory
            // must come back, not grow, and every model must come back.
            stage if stage == 2 + phases * 2 => {
                self.compare_play_all = Some(false);
                self.compare_submode = Some(compare::SubMode::Lineup);
                self.ui.set_curtain(0.);
                self.measure_memory("after_frames");
                m.stage += 1;
            }
            stage if stage == 3 + phases * 2 => {
                if m.round >= measure::ROUNDS {
                    self.measure_memory("end");
                    m.finish(true);
                    return true;
                }
                let phase = format!("round{}", m.round + 1);
                let slots: Vec<usize> = (0..compare::SLOTS)
                    .filter(|&s| self.compare.slots[s].is_some())
                    .take(5)
                    .collect();
                m.removed = slots
                    .iter()
                    .filter_map(|&s| self.compare.slots[s].as_ref().and_then(|e| e.path.clone()))
                    .collect();
                for &slot in &slots {
                    if let Err(error) = self.remove_slot(slot) {
                        m.fail(&phase, format!("slot {slot} not removed: {error}"));
                    } else if self.compare.slots[slot].is_some() {
                        m.fail(&phase, format!("slot {slot} still taken after remove"));
                    }
                }
                self.measure_memory(&format!("{phase}_removed"));
                self.pending_drops = std::mem::take(&mut m.removed);
                m.stage += 1;
            }
            stage
                if stage == 4 + phases * 2
                    && !self.compare.is_loading()
                    && self.pending_drops.is_empty() =>
            {
                m.round += 1;
                let phase = format!("round{}", m.round);
                // R13: against the requested files, not the models
                // before the round.
                m.check_models(&phase, &self.compare_paths());
                self.measure_memory(&format!("{phase}_added"));
                m.stage -= 1;
            }
            _ => {}
        }
        false
    }
    /// ADR-0068: a click in Compare chooses the model under the pointer —
    /// its viewport in «Вьюпорты», otherwise the nearest triangle hit.
    fn compare_click(&mut self, x: f64, y: f64) {
        // ADR-0071 (R11): a click chooses a viewport by its cell, but only a
        // hit on a model's shown triangles counts toward a double click.
        let (slot, hit) = if self.in_viewports() {
            let slot = self.viewport_slot_at(x, y);
            (slot, slot.filter(|&s| self.viewport_pick(s, x, y)))
        } else {
            let hit = self.compare_pick(x, y);
            (hit, hit)
        };
        // Owner 2026-12-16: a frozen selection keeps the chosen model; a
        // click (or double click) on another one does nothing.
        if let Some(slot) = slot
            && self.compare.shown != Some(slot)
            && self.selection_frozen_notice()
        {
            eprintln!("compare_click_frozen slot={slot}");
            self.compare_last_click = None;
            return;
        }
        // Owner 2026-12-01: a double click on a model opens it in Basic:
        // the same model hit twice, soon, and near the first click.
        let now = Instant::now();
        let near = DOUBLE_CLICK_DISTANCE * f64::from(self.ui.context.pixels_per_point());
        let document = hit
            .and_then(|s| self.slot_asset(s))
            .map(|a| a.document().id());
        let double = match (hit, document, self.compare_last_click) {
            (Some(slot), Some(document), Some(last)) => {
                last.slot == slot
                    && last.document == document
                    && now - last.at <= DOUBLE_CLICK
                    && (last.x - x).hypot(last.y - y) <= near
            }
            _ => false,
        };
        self.compare_last_click = match (hit, document) {
            (Some(slot), Some(document)) if !double => Some(CompareClick {
                slot,
                document,
                at: now,
                x,
                y,
            }),
            _ => None,
        };
        if double && let Some(slot) = hit {
            eprintln!("compare_double_click slot={slot}");
            self.compare_open_basic = Some(slot);
            return;
        }
        if let Some(slot) = slot {
            eprintln!("compare_click slot={slot}");
            self.free_preview = None;
            if let Err(error) = self.choose_slot(slot, false) {
                self.ui.set_status(format!("Compare: {error}"), true);
            }
        }
    }
    /// The Compare model hit first by the pointer's ray (each model's own
    /// triangles, seen where it stands, in the pose it shows — R11).
    fn compare_pick(&mut self, x: f64, y: f64) -> Option<usize> {
        let uv = self.ui.viewport_uv(x, y)?;
        let (w, h) = self.last_view;
        let (origin, direction) = picking::ray(&self.camera, uv, w, h)?;
        let models: Vec<(usize, ad_render_vulkan::renderer::ScenePlace)> = self
            .compare_layout()
            .into_iter()
            .map(|(slot, _, _, place, _)| (slot, place))
            .collect();
        let mut best: Option<(usize, f32)> = None;
        for (slot, place) in models {
            let (o, d) = local_ray(place, origin, direction);
            if let Some(t) = self.compare_pick_hit(slot, o, d)
                && best.is_none_or(|b| t < b.1)
            {
                best = Some((slot, t));
            }
        }
        best.map(|b| b.0)
    }
    /// ADR-0071 (R11): whether the pointer in a viewport hits that
    /// viewport's model (its own camera and cell).
    fn viewport_pick(&mut self, slot: usize, x: f64, y: f64) -> bool {
        let Some(&(_, cell)) = self.compare_cells.iter().find(|(s, _)| *s == slot) else {
            return false;
        };
        let (w, h) = (
            cell[2].max(1.).round() as u32,
            cell[3].max(1.).round() as u32,
        );
        let uv = [
            (x as f32 - cell[0]) / cell[2].max(1.),
            (y as f32 - cell[1]) / cell[3].max(1.),
        ];
        let Some((origin, direction)) = picking::ray(&self.compare_cameras[slot], uv, w, h) else {
            return false;
        };
        let Some(place) = self
            .compare_layout()
            .into_iter()
            .find(|m| m.0 == slot)
            .map(|m| m.3)
        else {
            return false;
        };
        let (o, d) = local_ray(place, origin, direction);
        self.compare_pick_hit(slot, o, d).is_some()
    }
    /// ADR-0071 (R11): the ray parameter of a slot's hit, tested against the
    /// triangles on screen — the pose its clip shows (playing or paused), or
    /// the rest snapshot. The posed triangles are kept per slot until the
    /// pose changes.
    fn compare_pick_hit(
        &mut self,
        slot: usize,
        origin: glam::Vec3,
        direction: glam::Vec3,
    ) -> Option<f32> {
        let asset = self.slot_asset(slot)?;
        let document = asset.document();
        let id = document.id();
        if let Some((clip, time)) = self.compare_shown_pose.get(slot).copied().flatten() {
            let key = (id, document.revision(), clip, time.to_bits());
            let fresh = self
                .compare_pose_picks
                .get(&slot)
                .is_none_or(|(k, _, _)| *k != key);
            let posed = if fresh {
                Some(
                    document
                        .view()
                        .animated_snapshot(
                            clip,
                            time,
                            None,
                            ad_document::ImportLimits::default(),
                            &ad_document::Cancellation::default(),
                        )
                        .ok()?,
                )
            } else {
                None
            };
            if let Some(snapshot) = posed {
                let snapshot = std::sync::Arc::new(snapshot);
                let data = picking::PickData::new(&snapshot);
                self.compare_pose_picks.insert(slot, (key, snapshot, data));
            }
            let (_, snapshot, data) = self.compare_pose_picks.get(&slot)?;
            return picking::pick(snapshot, data, origin, direction, |_| false).map(|(_, t)| t);
        }
        let snapshot = asset.snapshot().clone();
        let data = self
            .compare_picks
            .entry(id.0)
            .or_insert_with(|| picking::PickData::new(&snapshot));
        picking::pick(&snapshot, data, origin, direction, |_| false).map(|(_, t)| t)
    }
    /// The snapshot of a slot's model, wherever it is kept.
    fn slot_snapshot(&self, slot: usize) -> Option<std::sync::Arc<ad_document::GeometrySnapshot>> {
        let asset = match &self.compare.slots.get(slot)?.as_ref()?.holder {
            compare::Holder::Basic => self.basic_asset(),
            compare::Holder::Loaded(Some(asset)) => Some(asset.as_ref()),
            compare::Holder::Loaded(None) => self.current.as_ref(),
        }?;
        Some(asset.snapshot().clone())
    }
    fn in_free(&self) -> bool {
        self.parked.is_some() && self.compare.submode == compare::SubMode::Free
    }
    /// «Свободный»: the chosen model's bounds where it stands (no drag) and
    /// its place.
    fn free_base(&self) -> Option<(ad_document::Bounds, ad_render_vulkan::renderer::ScenePlace)> {
        let shown = self.compare.shown?;
        self.compare_layout_with(false)
            .into_iter()
            .find(|m| m.0 == shown)
            .map(|m| (m.2, m.3))
    }
    /// «Свободный» gizmo: the Y ring turns the model about its own axis, the
    /// floor square moves it, the Y arrow and the centre size it (view only).
    fn free_gizmo_actions(&mut self, actions: &viewer_ui::Actions, width: u32, height: u32) {
        let Some((bounds, _)) = self.free_base() else {
            self.free_preview = None;
            return;
        };
        if let Some((handle, [nx, ny])) = actions.model_drag {
            let delta = self
                .free_preview
                .get_or_insert_with(|| model_gizmo::Delta::new(model_gizmo::pivot(bounds)));
            let drag = [nx * width as f32, ny * height as f32];
            match handle {
                model_gizmo::Handle::Plane(2) => {
                    if let Some(g) = model_gizmo::screen(
                        &self.camera,
                        bounds,
                        None,
                        None,
                        width,
                        height,
                        self.ui.gizmo_size,
                    ) {
                        let axis_px = |axis: usize| {
                            g.ends[axis].map(|end| {
                                [
                                    (end[0] - g.pivot[0]) * width as f32,
                                    (end[1] - g.pivot[1]) * height as f32,
                                ]
                            })
                        };
                        if let (Some(u_px), Some(v_px)) = (axis_px(0), axis_px(2)) {
                            let len = model_gizmo::handle_length(bounds, self.ui.gizmo_size);
                            model_gizmo::drag_plane(delta, 2, len, drag, u_px, v_px);
                        }
                    }
                }
                model_gizmo::Handle::Axis(1) | model_gizmo::Handle::Scale => {
                    model_gizmo::drag_scale(delta, ad_document::Placement::IDENTITY, drag[1]);
                }
                _ => {}
            }
        }
        if let Some((1, step)) = actions.model_ring_drag {
            self.free_turning = Some(1);
            let delta = self
                .free_preview
                .get_or_insert_with(|| model_gizmo::Delta::new(model_gizmo::pivot(bounds)));
            let origin = delta
                .matrix()
                .transform_point3(glam::Vec3::from_array(delta.pivot));
            let eye = glam::Vec3::from_array(self.camera.eye(width, height)) - origin;
            model_gizmo::drag_ring(delta, 1, step, glam::Vec3::Y.dot(eye.normalize_or_zero()));
        }
        let wheel_done = actions.scale_wheel.is_none()
            && self.scale_wheel_until.is_some_and(|t| Instant::now() >= t);
        if let Some(steps) = actions.scale_wheel {
            let delta = self
                .free_preview
                .get_or_insert_with(|| model_gizmo::Delta::new(model_gizmo::pivot(bounds)));
            model_gizmo::wheel_scale(delta, ad_document::Placement::IDENTITY, steps);
            self.scale_wheel_until = Some(Instant::now() + SCALE_WHEEL_REST);
        }
        if wheel_done {
            self.scale_wheel_until = None;
        }
        if actions.model_drag_end || wheel_done {
            self.finish_free_drag();
        }
    }
    /// The drag becomes the chosen model's new place (view only).
    fn finish_free_drag(&mut self) {
        self.free_turning = None;
        let Some(delta) = self.free_preview.take().filter(|d| !d.is_noop()) else {
            return;
        };
        if let (Some(shown), Some((_, place))) = (self.compare.shown, self.free_base()) {
            let placed =
                compare::compose(place, delta.pivot, delta.factor, delta.turned, delta.offset);
            self.compare.free[shown] = Some(placed);
            eprintln!(
                "compare_free_place slot={shown} offset={:?} scale={:.3} yaw={:.3}",
                placed.offset, placed.scale, placed.yaw
            );
        }
    }
    fn in_viewports(&self) -> bool {
        self.parked.is_some() && self.compare.submode == compare::SubMode::Viewports
    }
    /// The model whose viewport is under a window position (pixels).
    fn viewport_slot_at(&self, x: f64, y: f64) -> Option<usize> {
        let (x, y) = (x as f32, y as f32);
        self.compare_cells
            .iter()
            .find(|(_, r)| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3])
            .map(|(slot, _)| *slot)
    }
    /// A camera gesture in «Вьюпорты»: every camera when they are
    /// synchronous, otherwise the one of the viewport the gesture started in.
    fn move_viewport_cameras(&mut self, gesture: impl Fn(&mut Camera, f32)) {
        for (slot, cell) in &self.compare_cells {
            if self.compare.sync_cameras || self.compare_drag_slot == Some(*slot) {
                gesture(&mut self.compare_cameras[*slot], cell[3]);
            }
        }
    }
    /// «Вьюпорты»: a viewport per model for this frame (window pixels), with
    /// the model's placed bounds (its shadow is fitted later in the frame).
    fn compare_viewports(
        &mut self,
        scene: Option<ad_render_vulkan::ui::ViewportRect>,
    ) -> Vec<(
        ad_render_vulkan::renderer::CompareViewport,
        ad_document::Bounds,
    )> {
        self.compare_cells.clear();
        let Some(scene) = scene.filter(|_| self.in_viewports()) else {
            return Vec::new();
        };
        let layout = self.compare_layout();
        let cells = compare::viewport_grid(
            layout.len(),
            [
                scene.x as f32,
                scene.y as f32,
                scene.width as f32,
                scene.height as f32,
            ],
            compare::VIEWPORT_GAP * self.ui.context.pixels_per_point(),
        );
        let mut viewports = Vec::new();
        for ((slot, document, bounds, _, _), cell) in layout.into_iter().zip(cells) {
            self.compare_cells.push((slot, cell));
            let rect = ad_render_vulkan::ui::ViewportRect {
                x: cell[0].max(0.).round() as u32,
                y: cell[1].max(0.).round() as u32,
                width: cell[2].max(1.).round() as u32,
                height: cell[3].max(1.).round() as u32,
            };
            let camera = &self.compare_cameras[slot];
            let view_projection = camera.matrix(rect.width, rect.height);
            viewports.push((
                ad_render_vulkan::renderer::CompareViewport {
                    rect,
                    document,
                    view_projection,
                    inverse_view_projection: glam::Mat4::from_cols_array_2d(&view_projection)
                        .inverse()
                        .to_cols_array_2d(),
                    eye: camera.eye(rect.width, rect.height),
                    grid: self.ui.floor.and_then(|theme| {
                        ad_render_vulkan::grid::grid_for_bounds(bounds.min, bounds.max)
                            .map(|grid| ad_render_vulkan::grid::GridSettings { theme, ..grid })
                    }),
                    shadow: None,
                },
                bounds,
            ));
        }
        viewports
    }
    /// All Compare models where they stand.
    fn compare_bounds(&self) -> Option<ad_document::Bounds> {
        compare::union(self.compare_layout().into_iter().map(|m| m.2))
    }
    /// Uploads Compare models that are not on the GPU yet and places every
    /// scene; the Basic scene is drawn in its slot or hidden.
    fn sync_compare_scenes(&mut self) -> GpuResult<()> {
        if self.parked.is_none() {
            return Ok(());
        }
        let layout = self.compare_layout();
        let mut failed = Vec::new();
        for (slot, id, _, _, basic) in &layout {
            if *basic
                || self
                    .renderer
                    .as_ref()
                    .is_none_or(|r| r.has_extra_scene(*id))
            {
                continue;
            }
            let snapshot = match &self.compare.slots[*slot].as_ref().map(|e| &e.holder) {
                Some(compare::Holder::Loaded(Some(asset))) => asset.snapshot().clone(),
                _ => match self.current.as_ref() {
                    Some(asset) if asset.document().id() == *id => asset.snapshot().clone(),
                    _ => continue,
                },
            };
            let renderer = self.renderer.as_mut().expect("Renderer checked");
            if let Err(error) = renderer.add_extra_scene(&snapshot) {
                eprintln!("compare_upload_failed slot={slot}");
                self.ui.set_status(
                    format!("Compare: модель не загружена в видеопамять: {error}"),
                    true,
                );
                failed.push(*slot);
            }
        }
        for slot in failed {
            self.remove_slot(slot)?;
        }
        // «Свободный»: a model keeps the place it got (also when others come).
        if self.compare.submode == compare::SubMode::Free {
            for (slot, _, _, place, _) in self.compare_layout_with(false) {
                self.compare.free[slot].get_or_insert(place);
            }
        }
        let layout = self.compare_layout();
        let primary = layout.iter().find(|m| m.4).map(|m| m.3);
        let extras: Vec<_> = layout.iter().filter(|m| !m.4).map(|m| (m.1, m.3)).collect();
        // ADR-0068 step 6: the floor under each model in its slot colour.
        // Owner 2026-12-01: ` switches the highlight; holding Ctrl shows it.
        let glows: Vec<ad_render_vulkan::grid::FloorGlow> =
            if self.compare.highlight || self.modifiers.control_key() {
                layout
                    .iter()
                    .map(|(slot, document, b, _, _)| {
                        let [r, g, bl] = compare::SLOT_COLORS[*slot % compare::SLOTS];
                        let footprint = (b.max[0] - b.min[0]).max(b.max[2] - b.min[2]);
                        ad_render_vulkan::grid::FloorGlow {
                            document: *document,
                            center: [(b.min[0] + b.max[0]) / 2., (b.min[2] + b.max[2]) / 2.],
                            floor_y: b.min[1],
                            radius: (footprint * 0.75).max(1e-3),
                            color: [r, g, bl].map(|c| f32::from(c) / 255.),
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_floor_glows(glows);
            renderer.set_scene_places(primary, &extras);
            // Work-Tree marks belong to Basic.
            renderer.set_draw_overrides(Vec::new());
        }
        if std::mem::take(&mut self.compare_fit) {
            if let Some(bounds) = self.compare_bounds() {
                self.camera.fit(bounds);
            }
            for (slot, _, bounds, _, _) in self.compare_layout() {
                self.compare_cameras[slot].fit(bounds);
            }
            if self.compare.sync_cameras
                && let Some(first) = self.first_slot()
            {
                let lead = self.compare_cameras[first].clone();
                for camera in &mut self.compare_cameras {
                    camera.copy_orientation(&lead);
                }
            }
        }
        Ok(())
    }
    /// Removes a Compare model and its GPU scene.
    fn remove_slot(&mut self, slot: usize) -> GpuResult<()> {
        if self.compare.basic_slot() == Some(slot) {
            return Ok(());
        }
        if self.compare.shown == Some(slot) {
            self.put_back_shown();
        }
        let document = self
            .compare_layout()
            .into_iter()
            .find(|m| m.0 == slot)
            .map(|m| m.1);
        if self.compare.remove(slot) {
            if let Some(document) = document {
                self.compare_picks.remove(&document.0);
                self.compare_pose_picks.remove(&slot);
            }
            self.compare_clips[slot] = CompareClip::default();
            self.compare_shown_pose[slot] = None;
            if let (Some(document), Some(renderer)) = (document, self.renderer.as_mut()) {
                renderer.remove_extra_scene(document)?;
            }
            eprintln!(
                "compare_model_removed slot={slot} models={} total={} gpu_total={}",
                self.compare.count(),
                self.compare.total_bytes(),
                self.compare.total_gpu_bytes()
            );
            self.compare_fit = true;
        }
        if self.parked.is_some()
            && self.current.is_none()
            && let Some(next) = self.first_slot()
        {
            self.show_slot(next)?;
        }
        self.title();
        Ok(())
    }
    /// Back to Basic: the Basic model, its file state, tree and camera; the
    /// Compare scenes leave the GPU (the models stay in their slots).
    fn leave_compare(&mut self) -> GpuResult<()> {
        if self.parked.is_none() {
            return Ok(());
        }
        self.put_back_shown();
        for clip in &mut self.compare_clips {
            clip.controls.playing = false;
            clip.anchor = None;
        }
        let parked = self.parked.take().expect("Compare is open");
        // ADR-0071 (R10): the Basic file state comes back whole before any
        // GPU step can fail — model, save receipt, working path, tree,
        // camera, clip. A GPU error then leaves a consistent Basic: the
        // unsaved edits, their Undo, «Сохранить копию» and the next unsaved
        // question still work.
        self.current = parked.current;
        self.confirmed = parked.confirmed;
        self.working_path = parked.working_path;
        self.overwrite_confirmed = parked.overwrite_confirmed;
        self.ui.tree = parked.tree;
        self.camera = parked.camera;
        self.camera.reach_bounds(None);
        self.compare_picks.clear();
        self.compare_pose_picks.clear();
        self.playback.reset();
        if parked.playback.clip.is_some() {
            self.playback.apply(parked.playback);
        }
        self.ui.playback = self.playback.controls;
        self.pick_cache = None;
        self.overrides_key = None;
        let renderer = self.renderer.as_mut().ok_or("No renderer for Basic")?;
        renderer.set_scene_places(Some(Default::default()), &[]);
        renderer.set_floor_glows(Vec::new());
        renderer.clear_extra_scenes()?;
        match self.current.as_ref() {
            Some(asset) => {
                let tag = (asset.document().id(), asset.document().revision());
                if renderer.scene_tag() != Some(tag) {
                    renderer.set_scene(asset.snapshot())?;
                } else if std::mem::take(&mut self.basic_posed) {
                    // Its clip played in Compare: back to the rest pose.
                    renderer.set_scene_pose(asset.snapshot())?;
                }
            }
            None => renderer.clear_scene()?,
        }
        eprintln!(
            "compare_left basic_document={:?} revision={:?}",
            self.current.as_ref().map(|a| a.document().id().0),
            self.current.as_ref().map(|a| a.document().revision())
        );
        self.ui.set_status("Basic", false);
        self.title();
        Ok(())
    }
    /// Mode switches, slot requests, drops and the Compare import queue.
    fn process_compare(&mut self) -> GpuResult<()> {
        if std::mem::take(&mut self.compare_toggle) {
            if self.parked.is_some() {
                self.leave_compare()?;
            } else {
                self.enter_compare();
            }
        }
        let drops = std::mem::take(&mut self.pending_drops);
        self.route_paths(drops);
        if std::mem::take(&mut self.pending_add_dialog)
            && let Some(window) = self.window.as_ref()
        {
            match native::choose_models(window) {
                Ok(paths) => self.route_paths(paths),
                Err(error) => native::show_error(&error.to_string()),
            }
        }
        if let Some(slot) = self.compare_remove.take() {
            self.remove_slot(slot)?;
        }
        if let Some(slot) = self.compare_show.take() {
            self.show_slot(slot)?;
        }
        if let Some(arrangement) = self.compare_arrangement.take() {
            self.compare.arrangement = arrangement;
            self.compare_fit = true;
            eprintln!("compare_arrangement {arrangement:?}");
        }
        if let Some(submode) = self.compare_submode.take() {
            if submode == compare::SubMode::Free && self.compare.submode == compare::SubMode::Lineup
            {
                for (slot, _, _, place, _) in self.compare_layout() {
                    self.compare.free[slot].get_or_insert(place);
                }
            }
            self.free_preview = None;
            self.free_turning = None;
            self.compare.submode = submode;
            self.compare_last_click = None;
            self.compare_fit = true;
            eprintln!("compare_submode {submode:?}");
        }
        if let Some(sync) = self.compare_sync.take() {
            self.compare.sync_cameras = sync;
            // The cameras take the turn of the first model's camera.
            if sync && let Some(first) = self.first_slot() {
                let lead = self.compare_cameras[first].clone();
                for camera in &mut self.compare_cameras {
                    camera.copy_orientation(&lead);
                }
            }
            eprintln!("compare_sync_cameras {sync}");
        }
        if let Some((slot, hidden)) = self.compare_hide.take() {
            self.compare.set_hidden(slot, hidden);
            self.compare_fit = true;
            eprintln!("compare_hidden slot={slot} hidden={hidden}");
        }
        if let Some(slot) = self.compare_solo.take() {
            self.compare.solo(slot);
            self.compare_fit = true;
            eprintln!("compare_solo slot={slot}");
        }
        if std::mem::take(&mut self.compare_show_all) {
            self.compare.show_all();
            self.compare_fit = true;
            eprintln!("compare_show_all");
        }
        if let Some(on) = self.compare_highlight.take() {
            self.compare.highlight = on;
            eprintln!("compare_highlight {on}");
        }
        // A double click or «Открыть в Basic»: the Basic slot just goes back;
        // another model replaces the Basic one after the unsaved guard.
        if let Some(slot) = self.compare_open_basic.take()
            && self.parked.is_some()
        {
            if self.compare.basic_slot() == Some(slot) {
                self.leave_compare()?;
            } else if self.compare.slots.get(slot).is_some_and(Option::is_some) {
                self.pending_guard = Some(AfterSave::Promote(slot));
            }
        }
        if let Some((slot, step)) = self.compare_clip.take() {
            self.compare_clip_command(slot, step);
        }
        if let Some(play) = self.compare_play_all.take() {
            for slot in 0..compare::SLOTS {
                if self.compare_clips[slot].controls.playing != play {
                    self.compare_clip_command(slot, 0);
                }
            }
            eprintln!("compare_play_all {play}");
        }
        if std::mem::take(&mut self.compare_free_reset) {
            self.compare.free = vec![None; compare::SLOTS];
            self.free_preview = None;
            self.compare_fit = true;
            eprintln!("compare_free_reset");
        }
        if let Some(same) = self.compare_same_height.take() {
            self.compare.same_height = same;
            self.compare_fit = true;
            eprintln!("compare_same_height {same}");
        }
        match self.compare.poll() {
            Some(compare::Polled::Added(slot)) => {
                if self.parked.is_some() && self.current.is_none() {
                    self.show_slot(slot)?;
                }
                self.compare_fit = true;
                self.title();
            }
            Some(compare::Polled::Refused(reason)) => {
                eprintln!("compare_import_refused");
                if let Some(m) = self.measure.as_mut() {
                    m.refusals.push(reason.clone());
                }
                self.ui.set_status(reason, true);
            }
            None => {}
        }
        self.sync_compare_scenes()
    }
    /// ADR-0068 smoke: add the given files to Compare, draw them all in each
    /// arrangement, choose every slot, remove one, return to Basic and prove
    /// the Basic model, its scene and its file state are unchanged.
    fn advance_compare_smoke(&mut self) -> GpuResult<()> {
        if self.smoke_compare.is_empty()
            || !self.failed_replacement_preserved
            || self.importing
            || self.current.is_none() && self.parked.is_none()
        {
            return Ok(());
        }
        let frames = self.renderer.as_ref().map_or(0, |r| r.mesh_frames);
        match self.compare_smoke {
            None => {
                let basic = self.current.as_ref().expect("Basic model checked");
                self.expected_tag = Some((basic.document().id(), basic.document().revision()));
                self.compare_smoke = Some(0);
                self.pending_drops = self.smoke_compare.clone();
            }
            Some(0) if !self.compare.is_loading() && self.parked.is_some() => {
                let wanted = 1 + self.smoke_compare.len();
                let scenes = self.renderer.as_ref().map_or(0, Renderer::extra_scenes);
                if self.compare.count() != wanted || scenes != self.smoke_compare.len() {
                    return Err(format!(
                        "Compare smoke: {} models and {scenes} extra scenes, expected {wanted}",
                        self.compare.count()
                    )
                    .into());
                }
                self.compare_smoke = Some(1);
            }
            // Choose every slot in turn, a few frames each: the Basic scene
            // stays the main one and every model stays on the GPU.
            Some(step @ 1..=3) if frames.is_multiple_of(4) => {
                let slots: Vec<usize> = (0..compare::SLOTS)
                    .filter(|&s| self.compare.slots[s].is_some())
                    .collect();
                if let Some(&slot) = slots.get(usize::from(step - 1)) {
                    self.show_slot(slot)?;
                    let tag = self.renderer.as_ref().and_then(Renderer::scene_tag);
                    if tag != self.expected_tag {
                        return Err("Compare smoke: the Basic GPU scene changed".into());
                    }
                }
                // The arrangements in turn, the last with one height.
                self.compare_arrangement = Some(match step {
                    1 => compare::Arrangement::Square,
                    2 => compare::Arrangement::Circle,
                    _ => compare::Arrangement::Line,
                });
                if step == 3 {
                    self.compare_same_height = Some(true);
                }
                self.compare_smoke = Some(step + 1);
            }
            // «Вьюпорты» with synchronous cameras: a viewport per model.
            Some(4) if frames.is_multiple_of(4) => {
                self.compare_submode = Some(compare::SubMode::Viewports);
                self.compare_sync = Some(true);
                self.compare_smoke = Some(6);
            }
            Some(6) if frames.is_multiple_of(4) => {
                let viewports = self
                    .renderer
                    .as_ref()
                    .map_or(0, Renderer::compare_viewports);
                // ADR-0084: with a lit lamp every viewport casts its own shadow.
                let tiles = self.renderer.as_ref().map_or(0, Renderer::shadow_tiles);
                let lit = self.ui.shadows && self.ui.lighting.enabled;
                eprintln!(
                    "compare_smoke viewports={viewports} cells={} sync={} shadows={lit} shadow_tiles={tiles}",
                    self.compare_cells.len(),
                    self.compare.sync_cameras
                );
                if viewports != self.compare.count() {
                    return Err("Compare smoke: not one viewport per model".into());
                }
                if lit && tiles != viewports {
                    return Err("Compare smoke: a viewport has no shadow of its own".into());
                }
                self.compare_submode = Some(compare::SubMode::Free);
                self.compare_smoke = Some(10);
            }
            // «Свободный»: the chosen model doubled, turned and moved on the
            // floor through the same path as a gizmo drag.
            Some(10) if frames.is_multiple_of(4) => {
                let Some((bounds, _)) = self.free_base() else {
                    return Err("Compare smoke: no model chosen in «Свободный»".into());
                };
                let mut delta = model_gizmo::Delta::new(model_gizmo::pivot(bounds));
                delta.factor = 2.;
                delta.turned = 0.5;
                delta.offset = [1., 0., 0.5];
                self.free_preview = Some(delta);
                self.finish_free_drag();
                let (placed, place) = self.free_base().expect("Model still chosen");
                let height = (bounds.max[1] - bounds.min[1]) * 2.;
                let ok = placed.min[1].abs() < 1e-3
                    && ((placed.max[1] - placed.min[1]) - height).abs() < 1e-3 * height.max(1.)
                    && (place.yaw - 0.5).abs() < 1e-4;
                eprintln!(
                    "compare_smoke free ok={ok} floor={:.4} yaw={:.3}",
                    placed.min[1], place.yaw
                );
                if !ok {
                    return Err("Compare smoke: the free gizmo drag was not applied".into());
                }
                // A click on another model in the scene chooses it, the
                // camera stays where it is.
                let (w, h) = self.last_view;
                // Aimed at the middle of the model's first triangle (a box
                // centre can be empty space or the edge of a triangle).
                let target = self
                    .compare_layout()
                    .into_iter()
                    .find(|m| Some(m.0) != self.compare.shown)
                    .and_then(|(slot, _, _, place, _)| {
                        let snapshot = self.slot_snapshot(slot)?;
                        let corner = |k: usize| {
                            let i = *snapshot.indices.get(k)? as usize;
                            snapshot
                                .positions
                                .get(i)
                                .map(|p| glam::Vec3::from_array(*p))
                        };
                        let middle = (corner(0)? + corner(1)? + corner(2)?) / 3.;
                        let centre = place.apply(middle.to_array());
                        Some((slot, self.camera.project(centre, w, h)?))
                    });
                if let Some((slot, uv)) = target {
                    let (x, y) = self.ui.viewport_pixel(uv);
                    let picked = self.compare_pick(x, y);
                    self.compare_click(x, y);
                    eprintln!(
                        "compare_smoke click expected={slot} picked={picked:?} chosen={:?}",
                        self.compare.shown
                    );
                    if picked != Some(slot) || self.compare.shown != Some(slot) {
                        return Err("Compare smoke: a click did not choose the model".into());
                    }
                    // Owner 2026-12-01: a second click on the same model
                    // opens it in Basic (taken back here; step 32 does it).
                    self.compare_click(x, y);
                    let opened = self.compare_open_basic.take();
                    eprintln!("compare_smoke double_click slot={slot} opened={opened:?}");
                    if opened != Some(slot) {
                        return Err("Compare smoke: a double click did not open the model".into());
                    }
                    // ADR-0071 (R11): a second hit far from the first does not
                    // open; two clicks on the background do not either.
                    let document = self.slot_asset(slot).map(|a| a.document().id());
                    if let Some(document) = document {
                        let far = 100. * f64::from(self.ui.context.pixels_per_point());
                        self.compare_last_click = Some(CompareClick {
                            slot,
                            document,
                            at: Instant::now(),
                            x: x + far,
                            y,
                        });
                    }
                    self.compare_click(x, y);
                    let far_opened = self.compare_open_basic.take();
                    let (bx, by) = self.ui.viewport_pixel([0.01, 0.01]);
                    let background = self.compare_pick(bx, by);
                    self.compare_click(bx, by);
                    self.compare_click(bx, by);
                    let background_opened = self.compare_open_basic.take();
                    eprintln!(
                        "compare_smoke double_click far_opened={far_opened:?} background={background:?} background_opened={background_opened:?}"
                    );
                    if far_opened.is_some() || background.is_some() || background_opened.is_some() {
                        return Err(
                            "Compare smoke: a double click opened a model it did not hit twice"
                                .into(),
                        );
                    }
                }
                self.compare_submode = Some(compare::SubMode::Lineup);
                self.compare_smoke = Some(20);
            }
            // ADR-0068 step 5: the clip of the first model with clips plays
            // (its slot's ▶), then pauses; the GPU pose read back must match
            // the CPU pose of the same moment.
            Some(20) if frames.is_multiple_of(4) => {
                let slot = (0..compare::SLOTS).find(|&s| {
                    self.slot_asset(s)
                        .is_some_and(|a| !a.document().animation_clips().is_empty())
                });
                match slot {
                    Some(slot) => {
                        self.compare_clip = Some((slot, 0));
                        self.compare_smoke = Some(21);
                    }
                    None => self.compare_smoke = Some(7),
                }
            }
            Some(21) if frames.is_multiple_of(8) => {
                let slot = (0..compare::SLOTS)
                    .find(|&s| self.compare_clips[s].controls.playing)
                    .ok_or("Compare smoke: no clip is playing")?;
                self.compare_clip = Some((slot, 0));
                self.compare_smoke = Some(22);
            }
            Some(22) => {
                let Some((slot, (clip, time))) =
                    (0..compare::SLOTS).find_map(|s| self.compare_shown_pose[s].map(|p| (s, p)))
                else {
                    return Err("Compare smoke: no clip pose was shown".into());
                };
                let document = self
                    .slot_asset(slot)
                    .map(|a| a.document().id())
                    .ok_or("Compare smoke: the clip's model is gone")?;
                let Some(renderer) = self.renderer.as_mut() else {
                    return Ok(());
                };
                if renderer.skin_pending_of(document) {
                    return Ok(());
                }
                let got = renderer.scene_positions_of(document)?;
                let expected = self
                    .slot_asset(slot)
                    .expect("Model checked above")
                    .document()
                    .view()
                    .animated_snapshot(
                        clip,
                        time,
                        None,
                        ad_document::ImportLimits::default(),
                        &ad_document::Cancellation::default(),
                    )?;
                let error = got
                    .iter()
                    .zip(&expected.positions)
                    .flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| (a - b).abs() / (1. + b.abs())))
                    .fold(0f32, f32::max);
                let ok = got.len() == expected.positions.len() && error <= 1e-3;
                eprintln!(
                    "compare_smoke anim slot={slot} clip={clip} time={time:.3} vertices={} max_error={error:.2e} ok={ok}",
                    got.len()
                );
                if !ok {
                    return Err(
                        "Compare smoke: the clip pose on the GPU differs from the CPU".into(),
                    );
                }
                // ADR-0071 (R11): a click is tested against the pose on
                // screen — aimed at the middle of the posed first triangle.
                let (w, h) = self.last_view;
                let target = self
                    .compare_layout()
                    .into_iter()
                    .find(|m| m.0 == slot)
                    .and_then(|(_, _, _, place, _)| {
                        let corner = |k: usize| {
                            let i = *expected.indices.get(k)? as usize;
                            expected
                                .positions
                                .get(i)
                                .map(|p| glam::Vec3::from_array(*p))
                        };
                        let middle = (corner(0)? + corner(1)? + corner(2)?) / 3.;
                        let centre = place.apply(middle.to_array());
                        self.camera.project(centre, w, h)
                    });
                if let Some(uv) = target {
                    let (x, y) = self.ui.viewport_pixel(uv);
                    let picked = self.compare_pick(x, y);
                    eprintln!("compare_smoke pose_pick slot={slot} picked={picked:?}");
                    if picked != Some(slot) {
                        return Err("Compare smoke: a click missed the posed model".into());
                    }
                }
                self.compare_play_all = Some(true);
                self.compare_smoke = Some(23);
            }
            // «▶ Все» starts every model with clips; then «❚❚ Все».
            Some(23) if frames.is_multiple_of(4) => {
                let playing = self
                    .compare_clips
                    .iter()
                    .filter(|c| c.controls.playing)
                    .count();
                eprintln!("compare_smoke play_all playing={playing}");
                if playing == 0 {
                    return Err("Compare smoke: «play all» started nothing".into());
                }
                self.compare_play_all = Some(false);
                self.compare_smoke = Some(7);
            }
            Some(7) if frames.is_multiple_of(4) => {
                // Edits and saving are refused in Compare.
                if self.request_edit(EditKind::Undo) {
                    return Err("Compare smoke: an edit started in Compare".into());
                }
                let floor = self.compare_bounds().map_or(f32::NAN, |b| b.min[1]);
                eprintln!(
                    "compare_smoke drawn scenes={} gpu_bytes={} floor={floor:.4} same_height={}",
                    self.renderer.as_ref().map_or(0, Renderer::extra_scenes),
                    self.renderer
                        .as_ref()
                        .map_or(0, Renderer::extra_geometry_bytes),
                    self.compare.same_height
                );
                let last = (0..compare::SLOTS)
                    .rev()
                    .find(|&s| self.compare.slots[s].is_some())
                    .expect("Compare has models");
                let before = self.compare.total_bytes();
                self.remove_slot(last)?;
                eprintln!(
                    "compare_smoke removed slot={last} bytes_before={before} bytes_after={} extra_scenes={}",
                    self.compare.total_bytes(),
                    self.renderer.as_ref().map_or(0, Renderer::extra_scenes)
                );
                self.compare_smoke = Some(5);
            }
            Some(5) if frames.is_multiple_of(4) => {
                self.leave_compare()?;
                let basic = self
                    .current
                    .as_ref()
                    .map(|a| (a.document().id(), a.document().revision()));
                let tag = self.renderer.as_ref().and_then(Renderer::scene_tag);
                let extras = self.renderer.as_ref().map_or(0, Renderer::extra_scenes);
                let preserved =
                    basic == self.expected_tag && tag == self.expected_tag && extras == 0;
                eprintln!(
                    "compare_smoke done basic_preserved={preserved} models={} dirty={}",
                    self.compare.count(),
                    self.is_dirty()
                );
                if !preserved {
                    return Err("Compare smoke: the Basic model or its scene changed".into());
                }
                // ADR-0068 step 6: back to Compare for the slot menu and the
                // highlight, then a model opened in Basic.
                self.compare_toggle = true;
                self.compare_smoke = Some(30);
            }
            Some(30) if self.parked.is_some() && frames.is_multiple_of(4) => {
                // ADR-0068 step 7: the curtain with the table and charts.
                self.ui.set_curtain(600.);
                self.compare_smoke = Some(29);
            }
            Some(29) if frames.is_multiple_of(4) => {
                let rows = self.compare_view().stats.len();
                eprintln!(
                    "compare_smoke table models={rows} slots={}",
                    self.compare.count()
                );
                if rows != self.compare.count() {
                    return Err("Compare smoke: the table does not list every model".into());
                }
                self.ui.set_curtain(0.);
                self.compare_smoke = Some(34);
            }
            Some(34) if frames.is_multiple_of(4) => {
                self.compare_highlight = Some(true);
                let other = (0..compare::SLOTS)
                    .find(|&s| {
                        self.compare.slots[s].is_some() && Some(s) != self.compare.basic_slot()
                    })
                    .ok_or("Compare smoke: no Compare model left")?;
                self.compare_hide = Some((other, true));
                self.compare_smoke = Some(31);
            }
            Some(31) if frames.is_multiple_of(4) => {
                let glows = self.renderer.as_ref().map_or(0, Renderer::floor_glows);
                let drawn = self.compare_layout().len();
                eprintln!(
                    "compare_smoke highlight glows={glows} drawn={drawn} models={}",
                    self.compare.count()
                );
                if glows != drawn || drawn + 1 != self.compare.count() {
                    return Err("Compare smoke: highlight or hide did not apply".into());
                }
                self.compare_show_all = true;
                self.compare_smoke = Some(32);
            }
            Some(32) if frames.is_multiple_of(4) => {
                let other = (0..compare::SLOTS)
                    .find(|&s| {
                        self.compare.slots[s].is_some() && Some(s) != self.compare.basic_slot()
                    })
                    .ok_or("Compare smoke: no Compare model left")?;
                if self.compare_layout().len() != self.compare.count() {
                    return Err("Compare smoke: «Показать все» did not show every model".into());
                }
                self.expected_tag = self
                    .slot_asset(other)
                    .map(|a| (a.document().id(), a.document().revision()));
                self.compare_open_basic = Some(other);
                self.compare_smoke = Some(33);
            }
            Some(33) if self.parked.is_none() && !self.importing => {
                let basic = self
                    .current
                    .as_ref()
                    .map(|a| (a.document().id(), a.document().revision()));
                let tag = self.renderer.as_ref().and_then(Renderer::scene_tag);
                let ok = basic.is_some() && basic == self.expected_tag && tag == basic;
                eprintln!(
                    "compare_smoke promoted ok={ok} working_file={} dirty={}",
                    self.working_path.is_some(),
                    self.is_dirty()
                );
                if !ok {
                    return Err("Compare smoke: the model did not open in Basic".into());
                }
                self.compare_smoke = Some(9);
            }
            _ => {}
        }
        Ok(())
    }
    fn start_import(&mut self, path: PathBuf) {
        // A new model supersedes any edit still being prepared (decision 5).
        self.edits.cancel();
        self.editing = false;
        self.pending_preview = None;
        self.pending_path = Some(path.clone());
        if self.queue.as_ref().is_some_and(queue::Queue::running) {
            eprintln!("queue_stopped reason=model_replaced");
        }
        self.queue = None;
        let ticket = self.imports.request(path);
        self.importing = true;
        self.ui.error = None;
        eprintln!("import_started ticket={ticket}");
        if let Some(window) = self.window.as_ref() {
            window.set_title(&format!("{APP_TITLE} — Loading GLB… | Esc: cancel"));
        }
    }
    fn title(&self) {
        if let Some(window) = self.window.as_ref() {
            let title = if self.parked.is_some() {
                format!(
                    "{}{APP_TITLE} — Multi Compare: {} | Enter: Basic",
                    if self.is_dirty() { "* " } else { "" },
                    self.current.as_ref().map_or("нет моделей".into(), |a| a
                        .document()
                        .name()
                        .to_owned())
                )
            } else if let Some(asset) = self.current.as_ref() {
                format!(
                    "{}{APP_TITLE} — {} | {} vertices · {} triangles | Ctrl+O: open · F: fit · H: help",
                    if self.is_dirty() { "* " } else { "" },
                    asset.document().name(),
                    asset.snapshot().positions.len(),
                    asset.snapshot().indices.len() / 3
                )
            } else {
                format!("{APP_TITLE} — Ctrl+O: open GLB · Drop GLB into window · H: help")
            };
            window.set_title(&title);
        }
    }
    fn poll_import(&mut self) -> GpuResult<()> {
        let Some(completion) = self.imports.poll() else {
            return Ok(());
        };
        if completion.ticket != self.imports.ticket() {
            return Ok(());
        }
        self.importing = false;
        match completion.result {
            Ok(asset) => {
                if let Err(error) = self
                    .renderer
                    .as_mut()
                    .ok_or("No renderer for imported asset")?
                    .set_scene(asset.snapshot())
                {
                    if std::mem::take(&mut self.gpu_fault_armed) {
                        let actual = self.renderer.as_ref().and_then(Renderer::scene_tag);
                        let Some(expected) = self.expected_tag else {
                            return Err("GPU fault smoke has no published scene".into());
                        };
                        if actual != Some(expected)
                            || self.current.as_ref().is_none_or(|current| {
                                (current.document().id(), current.document().revision()) != expected
                            })
                        {
                            return Err("Injected GPU failure replaced the published scene".into());
                        }
                        self.gpu_fault_preserved = true;
                        eprintln!(
                            "gpu_fault_smoke stage={} preserved=true scene_document={} scene_revision={}",
                            match self.smoke_gpu_fault {
                                Some(SceneFault::Upload) => "upload",
                                _ => "wait",
                            },
                            expected.0.0,
                            expected.1
                        );
                        return Ok(());
                    }
                    if self.smoke.is_some() {
                        return Err(error);
                    }
                    native::show_error(&format!(
                        "Cannot display model: {error}. The previous model is retained."
                    ));
                    self.title();
                    return Ok(());
                }
                self.camera.fit(asset.snapshot().bounds);
                self.ui.tree.replace(asset.document());
                self.ui
                    .set_status(format!("Открыт {}", asset.document().name()), false);
                self.ui.error = None;
                self.confirmed = Some(Confirmed::imported(&asset));
                self.playback.reset();
                self.reset_gizmo_state();
                self.ui.root_path.motion = None;
                self.fit_worker.cancel();
                self.ui.fit = joint_fit::FitState::default();
                // ANIM-01: a model with clips starts its first one.
                if self.ui.autoplay {
                    let durations: Vec<f32> = asset
                        .document()
                        .animation_clips()
                        .iter()
                        .map(|clip| clip.duration)
                        .collect();
                    if let Some(controls) = self.playback.controls.toggled(&durations) {
                        self.playback.apply(controls);
                        self.ui.playback = controls;
                        eprintln!("autoplay clip=0 clips={}", durations.len());
                    }
                }
                self.current = Some(asset);
                self.working_path = self.pending_path.take();
                // ADR-0076 P9.3: a restored copy is unsaved work without a
                // working file: «Сохранить копию…» keeps it; the old copy
                // goes once this run's own copy is written.
                if let Some(found) = self.recovering.take() {
                    self.confirmed = Some(Confirmed::Recovered);
                    self.working_path = None;
                    self.restored_from = Some(found.folder.clone());
                    let from = found
                        .manifest
                        .source
                        .as_ref()
                        .map_or_else(String::new, |p| format!(" (файл {})", p.display()));
                    self.ui.set_status(
                        format!(
                            "Восстановлены несохранённые правки «{}»{from}. Сохраните их: «Сохранить копию…»",
                            found.manifest.name
                        ),
                        false,
                    );
                    eprintln!("recovery_restored name={}", found.manifest.name);
                }
                eprintln!("import_published ticket={}", completion.ticket);
                if self.overwrite_smoke == Some(4) {
                    let asset = self.current.as_ref().expect("Published above");
                    let report = asset.diagnostics().as_ref().ok();
                    let mesh = self.edit_mesh.unwrap_or(MeshId(0));
                    eprintln!(
                        "reopened_overwrite revision={} dirty={} mesh_vertices={} analysis={} target_in_mesh={}",
                        asset.document().revision(),
                        self.is_dirty(),
                        asset
                            .document()
                            .primitives()
                            .get(mesh.0)
                            .map_or(0, |m| m.positions.len()),
                        if report.is_some_and(|r| r.is_complete()) {
                            "complete"
                        } else {
                            "incomplete"
                        },
                        report.map_or(usize::MAX, |r| edits::findings_in_mesh(
                            r,
                            mesh,
                            self.smoke_repair
                        ))
                    );
                    self.overwrite_smoke = Some(5);
                }
                if let Some((dir, 5)) = self.save_smoke.as_ref() {
                    let dir = dir.clone();
                    let asset = self.current.as_ref().expect("Published above");
                    let report = asset.diagnostics().as_ref().ok();
                    eprintln!(
                        "reopened_saved revision={} primitives={} mesh_triangles={} analysis={} target_in_mesh={} dirty={}",
                        asset.document().revision(),
                        asset.document().primitives().len(),
                        asset
                            .document()
                            .primitives()
                            .get(self.edit_mesh.unwrap_or(MeshId(0)).0)
                            .map_or(0, |m| m.indices.len() / 3),
                        if report.is_some_and(|r| r.is_complete()) {
                            "complete"
                        } else {
                            "incomplete"
                        },
                        // Findings of the repaired rule on the repaired primitive
                        // only; siblings may legitimately keep their own.
                        report.map_or(usize::MAX, |r| edits::findings_in_mesh(
                            r,
                            self.edit_mesh.unwrap_or(MeshId(0)),
                            self.smoke_repair
                        )),
                        self.is_dirty()
                    );
                    self.save_smoke = Some((dir, 6));
                }
            }
            Err(error) => {
                eprintln!(
                    "import_failed ticket={} code={:?}",
                    completion.ticket, error.code
                );
                // ADR-0076 P9.3: a copy that did not open stays offered.
                if self.recovering.take().is_some() {
                    eprintln!("recovery_restore_failed");
                }
                if let Some(expected) = self.expected_tag {
                    let actual = self.renderer.as_ref().and_then(Renderer::scene_tag);
                    if actual != Some(expected)
                        || self
                            .current
                            .as_ref()
                            .is_none_or(|asset| asset.document().id() != expected.0)
                    {
                        return Err("Failed import replaced the previous document/GPU scene".into());
                    }
                    self.failed_replacement_preserved = true;
                    eprintln!("rejected_replacement_preserved document={}", expected.0.0);
                } else if self.smoke_import {
                    return Err(error.into());
                } else if error.code != ErrorCode::Cancelled {
                    self.ui.error = Some(error.to_string().chars().take(512).collect());
                    self.ui
                        .set_status("Загрузка не выполнена; предыдущая модель сохранена", true);
                    self.title();
                    native::show_error(&error.to_string());
                }
            }
        }
        self.title();
        Ok(())
    }
    fn request_edit(&mut self, kind: EditKind) -> bool {
        self.request_edit_with(kind, None, None)
    }
    fn request_edit_with_clip(
        &mut self,
        kind: EditKind,
        clip: Option<ad_document::ClipEdit>,
    ) -> bool {
        self.request_edit_with(kind, clip, None)
    }
    fn request_edit_with(
        &mut self,
        kind: EditKind,
        clip: Option<ad_document::ClipEdit>,
        joint: Option<ad_document::JointEdit>,
    ) -> bool {
        let Some(asset) = self.current.as_ref() else {
            return false;
        };
        // ADR-0068: Compare models are never edited.
        if self.importing || self.editing || self.saving || self.parked.is_some() {
            return false;
        }
        // ADR-0070 §3a–§3d: on a model with a skin, clips or morph targets
        // each repair asks its own rule; placement and object edits are
        // checked by the document (influence graph, animated roots).
        // Undo / Redo: the document checks each history entry itself.
        let allowed = matches!(
            kind,
            EditKind::Undo | EditKind::Redo | EditKind::Place(_) | EditKind::Node(_)
        ) || kind
            .repair()
            .is_some_and(|(_, repair)| repair.allowed_on(asset.document()));
        if matches!(kind, EditKind::Animation(..)) {
            self.playback.pause_for_edit();
        } else if !allowed && let Err(error) = asset.document().require_editable() {
            self.edit_note = Some(error.to_string());
            self.ui.set_status(error.to_string(), false);
            return false;
        }
        if self.ui.fit.running {
            self.fit_worker.cancel();
            self.ui.fit.running = false;
        }
        let input = EditInput {
            session: asset.session.clone(),
            base: asset.generation.stamp.clone(),
            kind: kind.clone(),
        };
        let ticket = self.edits.request_with(input, clip, joint);
        self.editing = true;
        self.edit_started = Instant::now();
        self.edit_busy = match &kind {
            EditKind::RemoveDuplicates(_) => "Расчёт и проверка ремонта G002…",
            EditKind::RemoveDegenerate(_) => "Расчёт и проверка ремонта G001…",
            EditKind::RemoveUnused(_) => "Расчёт и проверка ремонта G003…",
            EditKind::MergeVertices(_) => "Расчёт и проверка ремонта G012…",
            EditKind::CreateNormals(_) => "Расчёт и проверка нормалей G004…",
            EditKind::FixNormals(_) => "Расчёт и проверка нормалей G005…",
            EditKind::Place(_) => "Перемещение модели…",
            EditKind::Node(ad_document::NodeOp::Local(..)) => "Перемещение объекта…",
            EditKind::Node(ad_document::NodeOp::Detach(_)) => "Удаление объекта…",
            EditKind::Node(ad_document::NodeOp::Many(_)) => "Правка нескольких объектов…",
            EditKind::Animation(edits::AnimationEdit::Key(_), _) => {
                "Проверка ключа и экспорта GLB…"
            }
            EditKind::Animation(edits::AnimationEdit::Clip, _) => "Проверка клипа и экспорта GLB…",
            EditKind::Animation(edits::AnimationEdit::Joint, _) => {
                "Проверка скелета и экспорта GLB…"
            }
            EditKind::Undo | EditKind::Animation(edits::AnimationEdit::Undo, _) => {
                "Подготовка отмены правки…"
            }
            EditKind::Redo | EditKind::Animation(edits::AnimationEdit::Redo, _) => {
                "Подготовка повтора правки…"
            }
        }
        .into();
        eprintln!("edit_started ticket={ticket} kind={kind:?}");
        true
    }
    fn poll_edit(&mut self) -> GpuResult<()> {
        if !self.playback.is_idle() || !self.fit_worker.is_idle() {
            return Ok(());
        }
        let Some(completion) = self.edits.poll() else {
            return Ok(());
        };
        if completion.ticket != self.edits.ticket() {
            return Ok(());
        }
        self.editing = false;
        // ADR-0041: the drag preview ends with its edit, applied or refused.
        let placing = std::mem::take(&mut self.model_pending);
        if placing {
            self.model_preview = None;
        }
        let prepare_ms = self.edit_started.elapsed().as_millis();
        let queued = self
            .queue
            .as_ref()
            .is_some_and(|q| q.running() && q.current.is_some());
        if queued {
            match &completion.result {
                Ok(EditOutcome::NoChange(_)) => {
                    self.queue_skip("нечего исправлять");
                    return Ok(());
                }
                Err(error)
                    if matches!(
                        error.code,
                        ad_document::ErrorCode::Unsupported
                            | ad_document::ErrorCode::InvalidGeometry
                    ) =>
                {
                    let reason = error.message.clone();
                    self.queue_skip(&reason);
                    return Ok(());
                }
                Err(error) => {
                    eprintln!("edit_failed code={:?}", error.code);
                    let reason = format!("шаг не подготовлен: {error}");
                    self.stop_queue(&reason);
                    return Ok(());
                }
                Ok(EditOutcome::Candidate(_)) => {}
            }
        }
        let candidate = match completion.result {
            Ok(EditOutcome::NoChange(preview)) => {
                eprintln!(
                    "edit_no_change mesh={} triangles={} vertices={}",
                    preview.mesh.0, preview.before_triangles, preview.before_vertices
                );
                self.edit_note =
                    Some("nothing to repair: the defect is not in the primitive".into());
                self.ui.set_status(
                    "Исправлять нечего: дефект в примитиве не найден; модель не изменена",
                    false,
                );
                return Ok(());
            }
            Ok(EditOutcome::Candidate(candidate)) => *candidate,
            Err(error) => {
                eprintln!("edit_failed code={:?}", error.code);
                self.edit_note = Some(error.to_string());
                if self.smoke_edit {
                    return Err(error.into());
                }
                self.ui.set_status(
                    if placing {
                        format!("Модель не перемещена, положение прежнее: {error}")
                    } else {
                        format!("Правка не подготовлена, модель прежняя: {error}")
                    },
                    true,
                );
                return Ok(());
            }
        };
        if let Some(info) = candidate.info() {
            eprintln!(
                "edit_preview mesh={} before={} after={} references={} complete={} target_left={} vertices_before={} vertices_after={} appended_bytes={} changed_normals={}",
                info.mesh.0,
                info.before,
                info.after,
                info.references,
                info.complete,
                info.target_left.map_or(-1, |n| n as i64),
                info.vertices_before,
                info.vertices_after,
                info.appended_bytes,
                info.changed_normals
            );
            eprintln!("edit_timing stage=prepare kind=remove prepare_ms={prepare_ms}");
            self.ui
                .set_status("Предпросмотр готов; модель не изменена", false);
            self.pending_preview = Some(candidate);
            if self.smoke_edit || queued {
                return self.apply_preview();
            }
            return Ok(());
        }
        eprintln!(
            "edit_timing stage=prepare kind={} prepare_ms={prepare_ms}",
            edit_name(&candidate.kind())
        );
        self.publish_candidate(candidate)
    }
    fn apply_preview(&mut self) -> GpuResult<()> {
        match self.pending_preview.take() {
            Some(candidate) => self.publish_candidate(candidate),
            None => Ok(()),
        }
    }
    fn publish_candidate(&mut self, mut candidate: EditCandidate) -> GpuResult<()> {
        // Any publication attempt invalidates an older preview.
        self.pending_preview = None;
        let kind = candidate.kind();
        let mesh = candidate.mesh();
        let removed = candidate.preview().map_or(0, |p| {
            p.before_triangles - p.after_triangles + p.before_vertices - p.after_vertices
        });
        let (Some(asset), Some(renderer)) = (self.current.as_mut(), self.renderer.as_mut()) else {
            return Ok(());
        };
        let started = Instant::now();
        let queued = self.queue.as_ref().is_some_and(|q| q.current.is_some());
        let mut queue_failure = None;
        let step = candidate.preview().map(|p| {
            (
                (p.before_triangles, p.after_triangles),
                (p.before_vertices, p.after_vertices),
                p.changed_normals,
            )
        });
        let rule = kind.repair().map(|(_, k)| k);
        let animation_frame = candidate.animation_frame.take();
        let published = publish_edit(asset, renderer, candidate, &Cancellation::default());
        eprintln!(
            "edit_timing stage=publish kind={} publish_ms={}",
            edit_name(&kind),
            started.elapsed().as_millis()
        );
        match published {
            Ok(tag) => {
                if matches!(kind, EditKind::Animation(..)) {
                    self.playback.edit_published(animation_frame);
                }
                // RIG-03: names or nodes may have changed (also by Undo/Redo).
                if matches!(
                    kind,
                    EditKind::Animation(
                        edits::AnimationEdit::Joint
                            | edits::AnimationEdit::Undo
                            | edits::AnimationEdit::Redo,
                        _
                    )
                ) {
                    self.ui.tree.refresh(asset.document());
                }
                let report = asset.diagnostics().as_ref().ok();
                let count =
                    |kind| report.map_or(usize::MAX, |r| edits::findings_in_mesh(r, mesh, kind));
                eprintln!(
                    "edit_published kind={} removed={removed} mesh={} revision={} scene_revision={} mesh_triangles={} analysis={} g001_in_mesh={} g002_in_mesh={} undo={} redo={} consistent={} mesh_vertices={} g003_in_mesh={} g012_in_mesh={} g004_in_mesh={} g005_in_mesh={}",
                    edit_name(&kind),
                    mesh.0,
                    tag.revision,
                    renderer.scene_tag().map_or(u64::MAX, |t| t.1),
                    asset
                        .document()
                        .primitives()
                        .get(mesh.0)
                        .map_or(0, |m| m.indices.len() / 3),
                    match report {
                        Some(r) if r.is_complete() => "complete",
                        Some(_) => "partial",
                        None => "incomplete",
                    },
                    count(ad_heal::RepairKind::DegenerateTriangles),
                    count(ad_heal::RepairKind::DuplicateTriangles),
                    asset.session.history_usage().undo,
                    asset.session.history_usage().redo,
                    asset.is_consistent(),
                    asset
                        .document()
                        .primitives()
                        .get(mesh.0)
                        .map_or(0, |m| m.positions.len()),
                    count(ad_heal::RepairKind::UnusedVertices),
                    count(ad_heal::RepairKind::DuplicateVertices),
                    count(ad_heal::RepairKind::MissingNormals),
                    count(ad_heal::RepairKind::ZeroNormals)
                );
                self.ui
                    .set_status(format!("Правка применена; ревизия {}", tag.revision), false);
                let primitive = asset.document().primitives().get(mesh.0);
                let (t, v) = (
                    primitive.map_or(0, |m| m.indices.len() / 3),
                    primitive.map_or(0, |m| m.positions.len()),
                );
                let (triangles, vertices, normals) = step.unwrap_or(((t, t), (v, v), 0));
                let record = history::Record {
                    time: history::now(),
                    session: 0,
                    model: asset.document().name().to_owned(),
                    source_bytes: asset.document().source().len() as u64,
                    action: if queued { "queue" } else { edit_name(&kind) }.into(),
                    rule: rule.map_or("-", edits::repair_label).into(),
                    mesh: Some(mesh.0),
                    triangles,
                    vertices,
                    normals,
                    left: rule.and_then(|k| report.map(|r| edits::findings_in_mesh(r, mesh, k))),
                    complete: report.is_some_and(|r| r.is_complete()),
                    revision: tag.revision,
                    actor: match (&self.agent_queue, queued) {
                        (Some(q), true) => q.2.clone(),
                        _ => self.edit_actor.clone(),
                    },
                };
                self.last_publish = Some(Ok(tag.revision));
                if let Some(q) = self.queue.as_mut().filter(|q| q.current.is_some()) {
                    q.completed();
                }
                self.record_history(record);
            }
            Err(error)
                if !self.smoke_edit
                    && matches!(error, PublishError::Stale | PublishError::Busy) =>
            {
                eprintln!("edit_refused kind={} reason={error:?}", edit_name(&kind));
                self.last_publish = Some(Err(error.to_string()));
                self.ui.set_status(
                    format!("Правка не применена: {error}. Повторите предпросмотр."),
                    true,
                );
                if queued {
                    queue_failure = Some(format!("шаг не применён: {error}"));
                }
            }
            Err(error) => {
                let revision = asset.document().revision();
                eprintln!(
                    "edit_refused kind={} reason={error:?} revision={revision}",
                    edit_name(&kind)
                );
                self.last_publish = Some(Err(error.to_string()));
                if queued {
                    queue_failure = Some(format!("шаг не применён: {error}"));
                }
                if std::mem::take(&mut self.edit_fault_expected)
                    && matches!(error, PublishError::Gpu(_))
                {
                    let usage = asset.session.history_usage();
                    let scene = renderer.scene_tag();
                    if scene != Some((asset.document().id(), revision)) || !asset.is_consistent() {
                        return Err("Injected GPU failure changed the published edit state".into());
                    }
                    eprintln!(
                        "edit_gpu_fault preserved=true revision={revision} scene_revision={} undo={} redo={}",
                        scene.map_or(u64::MAX, |t| t.1),
                        usage.undo,
                        usage.redo
                    );
                    // Retry the same edit without the injected failure.
                    self.edit_queue.push_front(kind);
                    return Ok(());
                }
                if self.smoke_edit {
                    return Err(format!("Smoke edit refused: {error}").into());
                }
                self.ui.set_status(
                    format!("Правка не применена, модель прежняя: {error}"),
                    true,
                );
            }
        }
        if let Some(reason) = queue_failure {
            self.stop_queue(&reason);
        }
        self.title();
        Ok(())
    }
    /// Smoke sequence on the first finding of the smoke repair kind:
    /// [fault Apply,] Apply, Undo, Redo.
    fn advance_edit_smoke(&mut self) -> GpuResult<()> {
        if !self.smoke_edit || self.importing || self.editing || !self.failed_replacement_preserved
        {
            return Ok(());
        }
        if self.edit_mesh.is_none() && self.smoke_object {
            // ADR-0048 smoke: move node 1, Undo, Redo, delete node 2. ADR-0070
            // 3d (Deforming_Objects): Twin (6) and Holder (7), outside the
            // influence graph.
            self.ensure_pick_cache();
            let deforming = self
                .current
                .as_ref()
                .is_some_and(|asset| asset.document().is_read_only());
            let (move_node, delete_node) = if deforming { (6, 7) } else { (1, 2) };
            let moved = self
                .object_edit(
                    ad_document::NodeId(move_node),
                    glam::Mat4::from_translation(glam::Vec3::new(0.25, 0.5, -0.125))
                        * glam::Mat4::from_rotation_y(0.3),
                )
                .ok_or("Object smoke cannot compute the move")?;
            self.edit_mesh = Some(MeshId(0));
            self.edit_queue = VecDeque::from([
                moved,
                EditKind::Undo,
                EditKind::Redo,
                EditKind::Node(ad_document::NodeOp::Detach(ad_document::NodeId(
                    delete_node,
                ))),
            ]);
        }
        if self.edit_mesh.is_none() && self.smoke_place {
            let asset = self.current.as_ref().ok_or("Place smoke has no model")?;
            // ADR-0070 3d: an animated model shows its playing clip; a
            // placement publishes the rest pose, so the expected bounds are
            // the rest pose's.
            let bounds = if asset.document().is_read_only() {
                asset
                    .document()
                    .snapshot(
                        ad_document::ImportLimits::default(),
                        &Cancellation::default(),
                    )?
                    .bounds
            } else {
                asset.snapshot().bounds
            };
            let mut delta = model_gizmo::Delta::new(model_gizmo::pivot(bounds));
            delta.factor = 1.5;
            delta.offset = [
                model_gizmo::handle_length(bounds, self.ui.gizmo_size),
                0.,
                0.,
            ];
            // A quarter turn about Y keeps the placed bounds exact below.
            delta.turned = std::f32::consts::FRAC_PI_2;
            delta.rotation = glam::Quat::from_rotation_y(delta.turned).to_array();
            let placement = delta.placement(asset.document().placement());
            eprintln!(
                "place_smoke_target scale={} rotation={:?} translation={:?}",
                placement.scale, placement.rotation, placement.translation
            );
            self.edit_mesh = Some(MeshId(0));
            // Then «В центр» + «На пол» on the placed bounds, as the buttons do.
            let mut placed = ad_document::Bounds {
                min: [f32::INFINITY; 3],
                max: [f32::NEG_INFINITY; 3],
            };
            for i in 0..8 {
                let corner = [
                    if i & 1 == 0 {
                        bounds.min[0]
                    } else {
                        bounds.max[0]
                    },
                    if i & 2 == 0 {
                        bounds.min[1]
                    } else {
                        bounds.max[1]
                    },
                    if i & 4 == 0 {
                        bounds.min[2]
                    } else {
                        bounds.max[2]
                    },
                ];
                let p = placement.apply(corner);
                for a in 0..3 {
                    placed.min[a] = placed.min[a].min(p[a]);
                    placed.max[a] = placed.max[a].max(p[a]);
                }
            }
            // ADR-0074: a keyed placement moves the roots and their keys and
            // leaves the placement as it was — the next request starts there.
            let keyed = asset.document().keyed_placement();
            eprintln!("place_keyed={keyed}");
            let current = if keyed {
                asset.document().placement()
            } else {
                placement
            };
            let grounded = model_gizmo::on_floor(model_gizmo::centred(current, placed), placed);
            self.edit_queue = VecDeque::from([
                EditKind::Place(placement),
                EditKind::Undo,
                EditKind::Redo,
                EditKind::Place(grounded),
            ]);
        }
        if self.edit_mesh.is_none() {
            let mesh = self
                .current
                .as_ref()
                .and_then(|asset| asset.diagnostics().as_ref().ok())
                .and_then(|report| {
                    report
                        .findings
                        .iter()
                        .find(|f| f.code == edits::target_code(self.smoke_repair))
                })
                .map(|finding| finding.mesh)
                .ok_or("Edit smoke model has no finding for the smoke repair")?;
            self.edit_mesh = Some(mesh);
            self.edit_queue = VecDeque::from([
                EditKind::from_repair(mesh, self.smoke_repair),
                EditKind::Undo,
                EditKind::Redo,
            ]);
        }
        let Some(kind) = self.edit_queue.pop_front() else {
            if self.saving || !self.advance_overwrite_smoke() || !self.advance_save_smoke() {
                return Ok(());
            }
            if (self.smoke_place || self.smoke_object) && !self.place_smoke_done {
                self.place_smoke_done = true;
                if let Some(asset) = self.current.as_ref() {
                    let edits = asset.document().node_edits();
                    eprintln!(
                        "object_edits locals={} detached={} roots={}",
                        edits.locals.len(),
                        edits.detached.len(),
                        asset.document().scene_roots().len()
                    );
                }
                self.verify_place_export()?;
            }
            if !self.edit_smoke_done {
                self.edit_smoke_done = true;
                eprintln!("edit_smoke_done=true");
            }
            return Ok(());
        };
        if let (Some(fault), Some(renderer)) = (self.edit_fault.take(), self.renderer.as_mut()) {
            renderer.inject_scene_fault(Some(fault));
            self.edit_fault_expected = true;
        }
        self.request_edit(kind);
        Ok(())
    }
    /// Place smoke: the current placement must export, reimport and compare
    /// exactly (the same proof Save Copy uses), without writing a file.
    fn verify_place_export(&mut self) -> GpuResult<()> {
        let asset = self.current.as_ref().ok_or("Place smoke has no model")?;
        let document = asset.document();
        let cancel = Cancellation::default();
        let verified = ad_formats::prepare_glb(
            document,
            document.tag(),
            ad_formats::ExportLimits::default(),
            ad_document::ImportLimits::default(),
            &cancel,
        )?;
        let reimported = ad_formats::import_glb(
            verified.bytes().clone(),
            "place-smoke".into(),
            ad_document::DocumentId(u64::MAX),
            ad_document::ImportLimits::default(),
            &cancel,
        )?;
        ad_formats::compare_reimported(document, &reimported, &cancel)?;
        let placement = document.placement();
        let b = asset.snapshot().bounds;
        eprintln!(
            "place_grounded min_y={:.5} centre_x={:.5} centre_z={:.5}",
            b.min[1],
            (b.min[0] + b.max[0]) * 0.5,
            (b.min[2] + b.max[2]) * 0.5
        );
        eprintln!(
            "place_export_verified revision={} scale={} rotation={:?} translation={:?} bytes={} source_bytes={}",
            document.revision(),
            placement.scale,
            placement.rotation,
            placement.translation,
            verified.bytes().len(),
            document.source().len()
        );
        Ok(())
    }
    /// HEAL-03: appends one record; a failure is a warning, never an edit error.
    fn record_history(&mut self, mut record: history::Record) {
        let Some(history) = self.history.as_ref() else {
            return;
        };
        record.session = history.session;
        match history.append(&record) {
            Ok(()) => {
                self.history_appended += 1;
                eprintln!(
                    "history_append action={} rule={} ok=true",
                    record.action, record.rule
                );
            }
            Err(error) => {
                eprintln!("history_append action={} ok=false", record.action);
                self.ui.set_status(error, true);
            }
        }
        if self.ui.history.open {
            self.load_history();
        }
    }
    fn load_history(&mut self) {
        let view = &mut self.ui.history;
        view.lines.clear();
        view.corrupt = 0;
        view.error = None;
        let Some(history) = self.history.as_ref() else {
            view.error = Some("История ремонта отключена в этом запуске".into());
            return;
        };
        view.path = history.path().display().to_string();
        match history.load() {
            Ok((records, corrupt)) => {
                view.corrupt = corrupt;
                view.lines = records
                    .iter()
                    .rev()
                    .map(|r| (r.session == history.session, viewer_ui::history_line(r)))
                    .collect();
            }
            Err(error) => view.error = Some(error),
        }
    }
    /// HEAL-02: starts a queue on the current model (ADR-0038). ADR-0070 §9:
    /// deforming models too; each step asks its repair's own rule.
    fn start_queue(&mut self) {
        if self.current.is_none() || self.importing || self.saving {
            return;
        }
        if self.queue.as_ref().is_some_and(queue::Queue::running) {
            return;
        }
        // A pending manual preview would be stale once the queue edits.
        self.pending_preview = None;
        self.queue = Some(queue::Queue::default());
        eprintln!("queue_started");
        self.ui.set_status("Очередь ремонтов запущена", false);
    }
    fn stop_queue(&mut self, reason: &str) {
        let Some(q) = self.queue.as_mut().filter(|q| q.running()) else {
            return;
        };
        q.fail(reason);
        if self.editing {
            self.edits.cancel();
            self.editing = false;
        }
        self.pending_preview = None;
        self.finish_queue();
    }
    fn queue_skip(&mut self, reason: &str) {
        if let Some(q) = self.queue.as_mut() {
            if let Some((mesh, kind)) = q.current {
                eprintln!(
                    "queue_skip step={} mesh={} reason={reason}",
                    edits::repair_label(kind),
                    mesh.0
                );
            }
            q.skip(reason);
        }
    }
    /// Chooses and requests the next step when nothing else is running.
    fn advance_queue(&mut self) {
        if self.editing || self.importing || self.saving {
            return;
        }
        let Some(mut q) = self.queue.take() else {
            return;
        };
        if !q.running() || q.current.is_some() {
            self.queue = Some(q);
            return;
        }
        let next = match self.current.as_ref().map(|a| a.diagnostics().as_ref()) {
            Some(Ok(report)) => q.next(report),
            _ => {
                q.fail("анализ модели недоступен");
                queue::Next::Finished
            }
        };
        self.queue = Some(q);
        match next {
            queue::Next::Step(mesh, kind) => {
                eprintln!(
                    "queue_step step={} mesh={}",
                    edits::repair_label(kind),
                    mesh.0
                );
                // ADR-0070 §9: a repair this model does not allow is skipped
                // with its reason; the next frame picks the next step.
                if let Some(asset) = self.current.as_ref()
                    && !kind.allowed_on(asset.document())
                {
                    let reason = asset
                        .document()
                        .require_editable()
                        .err()
                        .map_or_else(|| "ремонт недоступен".to_owned(), |e| e.to_string());
                    self.queue_skip(&reason);
                    return;
                }
                if !self.request_edit(EditKind::from_repair(mesh, kind)) {
                    self.stop_queue("шаг не запущен");
                }
            }
            queue::Next::Finished => self.finish_queue(),
        }
    }
    fn finish_queue(&mut self) {
        let Some(q) = self.queue.as_ref() else {
            return;
        };
        let remaining = self
            .current
            .as_ref()
            .and_then(|a| a.diagnostics().as_ref().ok())
            .map_or(usize::MAX, queue::Queue::remaining);
        eprintln!(
            "queue_done done={} skipped={} remaining={remaining} stopped={} reason={}",
            q.done.len(),
            q.skipped.len(),
            q.stop.is_some(),
            q.stop.as_deref().unwrap_or("-")
        );
        let summary = format!(
            "Очередь ремонтов: выполнено {}, пропущено {}",
            q.done.len(),
            q.skipped.len()
        );
        match &q.stop {
            Some(reason) => self
                .ui
                .set_status(format!("{summary}; остановлена: {reason}"), true),
            None => self.ui.set_status(summary, false),
        }
        if self.smoke_queue {
            self.queue_smoke_done = true;
        }
    }
    /// ADR-0049: start-up state of updates (after an update or a rollback)
    /// and the quiet start-up check.
    fn start_updates(
        &mut self,
        smoke_update: bool,
        updated: (Option<String>, Option<String>),
        failed: Option<String>,
        smoke_run: bool,
    ) {
        self.updates.auto_install = smoke_update;
        if smoke_update {
            // The restarted program closes after its first frame.
            self.updates.restart_args.push("--exit-after-start".into());
        }
        if let (Some(from), Some(to)) = updated {
            eprintln!("update_restarted from={from} to={to}");
            self.ui
                .set_status(format!("Обновлено с v{from} до {to}"), false);
            if let Ok(root) = ad_update::updates_root(self.updates.root.as_deref()) {
                ad_update::stage::prune(&root, 1);
            }
        }
        if let Some(reason) = failed {
            eprintln!("update_rolled_back reason={reason}");
            self.ui
                .set_status(format!("Обновление не установлено: {reason}"), true);
        }
        let allowed = if smoke_run {
            smoke_update
        } else {
            !self.exit_after_start
        };
        if allowed && (self.ui.update.check_on_start || smoke_update) {
            self.updates.check(&mut self.ui.update, true);
        }
    }
    /// Background update results; a staged update starts the updater and
    /// closes the program.
    fn poll_updates(&mut self) {
        self.ui.update.can_install = !self.is_dirty();
        let Some(staged) = self.updates.poll(&mut self.ui.update) else {
            return;
        };
        if self.is_dirty() {
            self.ui.update.phase = updates::Phase::Failed(
                "есть несохранённые правки: сохраните модель и повторите".into(),
            );
            return;
        }
        match self.updates.launch(&staged) {
            Ok(()) => {
                self.ui.update.phase = updates::Phase::Installing;
                self.exit_for_update = true;
            }
            Err(error) => self.ui.update.phase = updates::Phase::Failed(error),
        }
    }
    fn is_dirty(&self) -> bool {
        let (asset, confirmed) = match self.parked.as_ref() {
            Some(parked) => (self.basic_asset(), parked.confirmed.as_ref()),
            None => (self.current.as_ref(), self.confirmed.as_ref()),
        };
        match (asset, confirmed) {
            (Some(asset), Some(confirmed)) => confirmed.is_dirty(asset),
            _ => false,
        }
    }
    /// Smoke-only «Сохранить» sequence (ADR-0035); true when finished or absent.
    fn advance_overwrite_smoke(&mut self) -> bool {
        let Some(stage) = self.overwrite_smoke else {
            return true;
        };
        let Some(path) = self.working_path.clone() else {
            return false;
        };
        match stage {
            0 => {
                // Another program edits the working file: Save must refuse.
                use std::io::Write;
                let appended = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .and_then(|mut f| f.write_all(b"outside edit"));
                eprintln!("overwrite_smoke outside_edit={}", appended.is_ok());
                self.overwrite_smoke = Some(1);
                self.start_overwrite();
            }
            2 => {
                self.overwrite_smoke = Some(3);
                self.start_overwrite();
            }
            5 => return true,
            _ => (),
        }
        false
    }
    /// Smoke-only Save Copy sequence; returns true when finished or absent.
    /// Stages: 0 start refused save, 1 waiting, 2 start new copy, 3 waiting,
    /// 4 reopen saved copy, 5 waiting for import, 6 done.
    fn advance_save_smoke(&mut self) -> bool {
        let Some((dir, stage)) = self.save_smoke.clone() else {
            return true;
        };
        match stage {
            0 => {
                eprintln!(
                    "unsaved_guard dirty={} decision={:?}",
                    self.is_dirty(),
                    guard(self.is_dirty(), None)
                );
                self.save_smoke = Some((dir.clone(), 1));
                self.start_save_to(dir.join("existing.glb"), None);
            }
            2 => {
                self.save_smoke = Some((dir.clone(), 3));
                self.start_save_to(dir.join("healed.glb"), None);
            }
            4 => {
                eprintln!(
                    "unsaved_guard dirty={} decision={:?}",
                    self.is_dirty(),
                    guard(self.is_dirty(), None)
                );
                self.save_smoke = Some((dir.clone(), 5));
                self.start_import(dir.join("healed.glb"));
            }
            6 => return true,
            _ => (),
        }
        false
    }
    /// User-facing Save Copy: asks for a new path unless a smoke target exists.
    fn start_save(&mut self, after: Option<AfterSave>) {
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        if self.saving || self.editing || self.importing || self.parked.is_some() {
            return;
        }
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let name = asset.document().name();
        let stem = name.strip_suffix(".glb").unwrap_or(name);
        let suggested = format!("{stem}_copy.glb");
        match native::choose_save_path(window, &suggested) {
            Ok(Some(path)) => self.start_save_to(path, after),
            Ok(None) => {
                eprintln!("save_cancelled dialog=true");
                self.ui
                    .set_status("Сохранение отменено; правки не сохранены", false);
            }
            Err(error) => native::show_error(&error.to_string()),
        }
    }
    fn start_save_to(&mut self, path: PathBuf, after: Option<AfterSave>) {
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        if self.saving || self.editing || self.importing {
            return;
        }
        let ticket = self.saves.request(SaveInput {
            session: asset.session.clone(),
            base: asset.generation.stamp.clone(),
            target: SaveTarget::Copy(path),
        });
        self.saving = true;
        self.after_save = after;
        eprintln!(
            "save_started ticket={ticket} revision={}",
            asset.document().revision()
        );
    }
    /// «Сохранить» (ADR-0035): replaces the working file after verification.
    /// The first overwrite of each working file is confirmed in a native dialog.
    fn start_overwrite(&mut self) {
        if self.saving || self.editing || self.importing || self.parked.is_some() {
            return;
        }
        let (Some(asset), Some(path)) = (self.current.as_ref(), self.working_path.clone()) else {
            return;
        };
        if !self.is_dirty() {
            self.ui
                .set_status("Изменений нет; рабочий файл уже совпадает с моделью", false);
            return;
        }
        if self.overwrite_confirmed.as_ref() != Some(&path) {
            let Some(window) = self.window.as_ref() else {
                return;
            };
            if self.overwrite_smoke.is_some() {
                native::answer_next_dialog(saving::UnsavedChoice::SaveCopy);
            }
            eprintln!("save_overwrite_confirm asked=true");
            if !native::ask_overwrite(window, &path.display().to_string()) {
                eprintln!("save_overwrite_declined");
                self.ui
                    .set_status("Сохранение отменено; правки не сохранены", false);
                return;
            }
            self.overwrite_confirmed = Some(path.clone());
        }
        let ticket = self.saves.request(SaveInput {
            session: asset.session.clone(),
            base: asset.generation.stamp.clone(),
            target: SaveTarget::Replace {
                path,
                on_disk: asset.document().source().clone(),
            },
        });
        self.saving = true;
        self.after_save = None;
        eprintln!(
            "save_started ticket={ticket} revision={} replace=true",
            asset.document().revision()
        );
    }
    fn poll_save(&mut self, event_loop: &ActiveEventLoop) -> GpuResult<()> {
        let Some(completion) = self.saves.poll() else {
            return Ok(());
        };
        if completion.ticket != self.saves.ticket() {
            return Ok(());
        }
        self.saving = false;
        let after = self.after_save.take();
        let stage = self.save_smoke.as_ref().map(|(_, stage)| *stage);
        match completion.result {
            Ok(outcome) => {
                let path = outcome.receipt.path().display().to_string();
                let tag = outcome.receipt.tag();
                let accepted = match (self.confirmed.as_mut(), self.current.as_ref()) {
                    (Some(confirmed), Some(asset)) => confirmed.accept(outcome.receipt, asset),
                    _ => false,
                };
                eprintln!(
                    "save_published revision={} bytes={} exact_copy={} reimported_triangles={} cleanup_warning={} accepted={accepted} dirty={} replaced={} backup_kept={}",
                    tag.revision,
                    outcome.bytes,
                    outcome.exact_copy,
                    outcome.reimported_triangles,
                    outcome.cleanup_warning,
                    self.is_dirty(),
                    outcome.replaced,
                    outcome.backup_kept
                );
                let saved = history::Record {
                    time: history::now(),
                    session: 0,
                    model: self
                        .current
                        .as_ref()
                        .map_or(String::new(), |a| a.document().name().to_owned()),
                    source_bytes: outcome.bytes as u64,
                    action: if outcome.replaced {
                        "save"
                    } else {
                        "save-copy"
                    }
                    .into(),
                    rule: "-".into(),
                    mesh: None,
                    triangles: (outcome.reimported_triangles, outcome.reimported_triangles),
                    vertices: (0, 0),
                    normals: 0,
                    left: None,
                    complete: true,
                    revision: tag.revision,
                    actor: history::Actor::Owner,
                };
                self.record_history(saved);
                if outcome.replaced && self.overwrite_smoke == Some(3) {
                    self.overwrite_smoke = Some(4);
                }
                if outcome.replaced {
                    // The working file now holds the saved bytes: reopen it as
                    // a fresh revision-0 document (ADR-0035 safe default).
                    self.ui.set_status(
                        if outcome.backup_kept {
                            format!(
                                "Сохранено и проверено: {path}. Резервная копия рядом не удалена"
                            )
                        } else {
                            format!("Сохранено и проверено: {path}")
                        },
                        outcome.backup_kept,
                    );
                    self.start_import(PathBuf::from(&path));
                    self.title();
                    return Ok(());
                }
                if stage == Some(1) {
                    return Err("Smoke Save Copy replaced an existing destination".into());
                }
                if let (Some(3), Some((dir, _))) = (stage, self.save_smoke.clone()) {
                    self.save_smoke = Some((dir, 4));
                }
                if accepted {
                    self.ui
                        .set_status(format!("Копия сохранена и проверена: {path}"), false);
                    if let Some(after) = after {
                        self.perform(after, event_loop);
                    } else if self.smoke.is_none()
                        && self
                            .window
                            .as_ref()
                            .is_some_and(|w| native::ask_rebind(w, &path))
                    {
                        // ADR-0035: the verified copy becomes the working file.
                        eprintln!("save_rebind path_changed=true");
                        self.start_import(PathBuf::from(&path));
                    }
                } else {
                    self.ui.set_status(format!(
                        "Копия {path} сохранена для более ранней ревизии; текущие правки не сохранены"
                    ), true);
                }
            }
            Err(error) => {
                eprintln!(
                    "save_failed code={:?} dirty={} reason={}",
                    error.code,
                    self.is_dirty(),
                    error.message
                );
                if self.overwrite_smoke == Some(1) && error.code == ad_document::ErrorCode::Conflict
                {
                    // The outside edit must survive untouched; then restore the
                    // bytes the program opened and try «Сохранить» again.
                    let path = self.working_path.clone().ok_or("No working path")?;
                    let source = self
                        .current
                        .as_ref()
                        .ok_or("No model")?
                        .document()
                        .source()
                        .clone();
                    let on_disk = std::fs::read(&path)?;
                    let untouched = on_disk.len() == source.len() + 12
                        && on_disk.starts_with(&source)
                        && on_disk.ends_with(b"outside edit");
                    eprintln!("overwrite_conflict refused=true outside_edit_kept={untouched}");
                    if !untouched {
                        return Err("Refused Save changed the working file".into());
                    }
                    std::fs::write(&path, &source)?;
                    self.overwrite_smoke = Some(2);
                } else if let (Some(1), Some((dir, _))) = (stage, self.save_smoke.clone()) {
                    self.save_smoke = Some((dir, 2));
                } else if self.smoke.is_some() {
                    return Err(error.into());
                } else {
                    let what = if error.code == ad_document::ErrorCode::Conflict {
                        "Рабочий файл изменён на диске другой программой и не перезаписан. Сохраните копию"
                    } else {
                        "Файл не сохранён"
                    };
                    self.ui
                        .set_status(format!("{what}; правки остаются несохранёнными"), true);
                    native::show_error(&format!("{what}: {error}"));
                }
            }
        }
        self.title();
        Ok(())
    }
    /// Close/replace guard (decision 2): ask only when the model is dirty.
    fn guarded(&mut self, after: AfterSave, event_loop: &ActiveEventLoop) {
        // ADR-0068: the unsaved guard and its save act on the Basic model.
        if self.parked.is_some()
            && let Err(error) = self.leave_compare()
        {
            self.ui.set_status(format!("Compare: {error}"), true);
            return;
        }
        if self.saving {
            self.ui
                .set_status("Дождитесь окончания сохранения копии", false);
            return;
        }
        let dirty = self.is_dirty();
        let mut decision = guard(dirty, None);
        if decision == Guard::Ask {
            let Some(window) = self.window.as_ref() else {
                return;
            };
            match self.smoke_guard {
                1 => native::answer_next_dialog(saving::UnsavedChoice::Cancel),
                2 => native::answer_next_dialog(saving::UnsavedChoice::Discard),
                _ => (),
            }
            let choice = native::ask_unsaved(window, after.verb());
            if self.smoke_guard == 2 {
                self.smoke_guard = 3;
            }
            decision = guard(dirty, Some(choice));
            eprintln!("unsaved_guard dirty=true choice={choice:?} decision={decision:?}");
        }
        match decision {
            Guard::Proceed => self.perform(after, event_loop),
            Guard::SaveThenProceed => self.start_save(Some(after)),
            Guard::Stay | Guard::Ask => {
                self.ui
                    .set_status("Действие отменено; модель и правки сохранены в окне", false);
                if self.smoke_guard == 1 && after == AfterSave::Close {
                    eprintln!(
                        "unsaved_guard_stayed window_open={} dirty={}",
                        !self.closed,
                        self.is_dirty()
                    );
                    self.smoke_guard = 2;
                    if let Some(window) = self.window.as_ref() {
                        let _ = native::request_close(window);
                    }
                }
            }
        }
    }
    fn perform(&mut self, after: AfterSave, event_loop: &ActiveEventLoop) {
        match after {
            AfterSave::Close => {
                self.close_requested = true;
                self.finish(event_loop);
            }
            AfterSave::Choose => self.choose_model(),
            AfterSave::Open(path) => self.start_import(path),
            AfterSave::Promote(slot) => {
                if let Err(error) = self.promote_to_basic(slot) {
                    self.ui
                        .set_status(format!("Модель не открыта в Basic: {error}"), true);
                }
            }
            AfterSave::Clear => {
                if let Err(error) = self.clear_scene() {
                    self.ui
                        .set_status(format!("Сцена не очищена: {error}"), true);
                }
            }
        }
    }
    /// ADR-0071 (R12): one busy rule for the «Очистить сцену» buttons and for
    /// the moment «Очистить» is pressed — a load (Basic or the Compare
    /// queue), an edit, a save or a running repair queue.
    fn clear_blocked(&self) -> bool {
        self.importing
            || self.compare.is_loading()
            || self.editing
            || self.saving
            || self.queue.as_ref().is_some_and(queue::Queue::running)
    }
    /// Owner 2026-12-01: «Очистить сцену» — Compare has been left and the
    /// unsaved guard has run. Every Compare model and the Basic model leave;
    /// the viewer is empty and ready for new models. Files are not touched.
    fn clear_scene(&mut self) -> GpuResult<()> {
        let models = self.compare.count() + usize::from(self.current.is_some());
        // ADR-0071 (R10): the GPU first. If it fails, nothing on the CPU has
        // changed and «Сцена не очищена» is true; the models and the Basic
        // file state stay.
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.clear_extra_scenes()?;
            renderer.clear_scene()?;
        }
        self.compare.clear();
        self.compare_clips = (0..compare::SLOTS)
            .map(|_| CompareClip::default())
            .collect();
        self.compare_shown_pose = vec![None; compare::SLOTS];
        self.compare_picks.clear();
        self.compare_pose_picks.clear();
        self.compare_last_click = None;
        *self.stats_cache.borrow_mut() = Default::default();
        self.imports.cancel();
        self.importing = false;
        self.pending_preview = None;
        self.playback.reset();
        self.ui.playback = self.playback.controls;
        self.reset_gizmo_state();
        self.fit_worker.cancel();
        self.ui.fit = joint_fit::FitState::default();
        self.ui.root_path.motion = None;
        self.current = None;
        self.confirmed = None;
        self.working_path = None;
        self.pending_path = None;
        self.overwrite_confirmed = None;
        self.ui.tree = ui_model::SceneTree::default();
        self.pick_cache = None;
        self.overrides_key = None;
        eprintln!("scene_cleared models={models}");
        self.ui.set_status(
            format!("Сцена очищена: убрано моделей {models}; перетащите новые"),
            false,
        );
        self.title();
        Ok(())
    }
    /// ADR-0068 step 6: a Compare model becomes the Basic model (Compare
    /// has been left and the unsaved guard has run). The previous Basic
    /// model leaves; the new one gets its file as the working file.
    fn promote_to_basic(&mut self, slot: usize) -> GpuResult<()> {
        let Some(snapshot) = self.slot_snapshot(slot) else {
            return Ok(());
        };
        // The scene first: if the upload fails, nothing changes.
        self.renderer
            .as_mut()
            .ok_or("No renderer")?
            .set_scene(&snapshot)?;
        let Some((asset, path)) = self.compare.promote(slot) else {
            return Ok(());
        };
        self.compare_clips[slot] = CompareClip::default();
        self.compare_picks.clear();
        self.compare_pose_picks.clear();
        self.playback.reset();
        self.ui.playback = self.playback.controls;
        self.reset_gizmo_state();
        self.pending_preview = None;
        self.queue = None;
        self.confirmed = Some(Confirmed::imported(&asset));
        self.working_path = path;
        self.overwrite_confirmed = None;
        self.camera.fit(asset.snapshot().bounds);
        self.ui.tree.replace(asset.document());
        self.pick_cache = None;
        self.overrides_key = None;
        self.basic_posed = false;
        // ANIM-01, as when a file opens: a model with clips starts its first.
        if self.ui.autoplay {
            let durations: Vec<f32> = asset
                .document()
                .animation_clips()
                .iter()
                .map(|clip| clip.duration)
                .collect();
            if let Some(controls) = self.playback.controls.toggled(&durations) {
                self.playback.apply(controls);
                self.ui.playback = controls;
                eprintln!("autoplay clip=0 clips={}", durations.len());
            }
        }
        eprintln!(
            "compare_promoted slot={slot} document={}",
            asset.document().id().0
        );
        self.ui.set_status(
            format!("Открыта в Basic: {}", asset.document().name()),
            false,
        );
        self.current = Some(asset);
        self.title();
        Ok(())
    }
    fn choose_model(&mut self) {
        if let Some(window) = self.window.as_ref() {
            match native::choose_models(window) {
                Ok(paths) => self.route_paths(paths),
                Err(error) => native::show_error(&error.to_string()),
            }
        }
    }

    /// ADR-0040 skybox: dialog, background decode and upload. Failures leave
    /// the preset sky and say why in the status line.
    fn poll_skybox(&mut self) {
        if std::mem::take(&mut self.pending_skybox_choose)
            && let Some(window) = self.window.as_ref()
        {
            match native::choose_image(window) {
                Ok(Some(path)) => {
                    self.skybox_job = Some(skybox::spawn(path, self.skybox_width()));
                    self.ui.set_status("Загрузка скайбокса...", false);
                }
                Ok(None) => (),
                Err(error) => self.ui.set_status(error.to_string(), true),
            }
        }
        // SkyBox window «Папка…»: any file in the folder picks the folder.
        if std::mem::take(&mut self.pending_skybox_folder)
            && let Some(window) = self.window.as_ref()
        {
            match native::choose_image(window) {
                Ok(Some(path)) => {
                    if let Some(folder) = path.parent().map(std::path::Path::to_path_buf) {
                        self.ui.skybox_folder = Some(folder.clone());
                        self.ui.skybox_library.open(folder);
                    }
                }
                Ok(None) => (),
                Err(error) => self.ui.set_status(error.to_string(), true),
            }
        }
        if let Some(job) = self.skybox_job.as_ref() {
            match job.try_recv() {
                Ok(Ok(loaded)) => {
                    self.skybox_job = None;
                    self.pending_skybox = Some(loaded);
                }
                Ok(Err(error)) => {
                    self.skybox_job = None;
                    if self.skybox_restore_on.take().is_some() {
                        self.ui.set_status(
                            format!("Скайбокс прошлого запуска не загружен: {error}"),
                            true,
                        );
                    } else {
                        self.ui.set_status(error, true);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => (),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.skybox_job = None;
                    self.ui.set_status("Скайбокс не загружен", true);
                }
            }
        }
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        if let Some(loaded) = self.pending_skybox.take() {
            match renderer.set_environment_map(Some(&loaded.map)) {
                Ok(()) => {
                    eprintln!(
                        "skybox_loaded name={} size={}x{}",
                        loaded.name, loaded.width, loaded.height
                    );
                    eprintln!(
                        "environment_map hdr={} levels={} gpu_size={}x{} prepare_ms={}",
                        loaded.map.hdr,
                        loaded.map.levels.len(),
                        loaded.map.width,
                        loaded.map.height,
                        loaded.prepare_ms
                    );
                    if loaded.not_panorama {
                        self.ui.set_status(
                            format!(
                                "Скайбокс {}: не 2:1 ({}x{}), картинка будет растянута",
                                loaded.name, loaded.width, loaded.height
                            ),
                            true,
                        );
                    } else {
                        self.ui
                            .set_status(format!("Скайбокс: {}", loaded.name), false);
                    }
                    self.ui.skybox_name = Some(loaded.name);
                    self.ui.skybox_path = Some(loaded.path);
                    self.ui.skybox_light = Some(loaded.light);
                    self.ui.skybox_on = self.skybox_restore_on.take().unwrap_or(true);
                }
                Err(error) => {
                    self.ui.skybox_name = None;
                    self.ui.skybox_path = None;
                    self.ui.skybox_light = None;
                    self.skybox_restore_on = None;
                    self.ui
                        .set_status(format!("Скайбокс не загружен: {error}"), true);
                }
            }
        }
    }

    fn mods(&self) -> input::Mods {
        input::Mods {
            ctrl: self.modifiers.control_key(),
            shift: self.modifiers.shift_key(),
            alt: self.modifiers.alt_key(),
        }
    }
    /// ADR-0043: the next key or mouse button goes to the slot being
    /// captured. A modifier alone waits; plain Esc cancels; a chord owned by
    /// another action asks the owner first.
    fn capture_chord(&mut self, chord: input::Chord, escape: bool, modifier: bool) {
        let Some((action, slot)) = self.ui.input_capture else {
            return;
        };
        match input::capture(&mut self.ui.bindings, action, slot, chord, escape, modifier) {
            input::Captured::Wait => return,
            input::Captured::Cancelled => (),
            input::Captured::Assigned => self.ui.bindings_changed = true,
            input::Captured::Conflict(owner) => {
                self.ui.input_conflict = Some((action, slot, chord, owner))
            }
        }
        self.ui.input_capture = None;
    }
    fn run_command(&mut self, action: input::Action) {
        use input::Action as A;
        // ADR-0068: Compare has no edits, saving, selection or animation
        // controls (clip buttons on the slots come later).
        if self.parked.is_some()
            && !matches!(
                action,
                A::Open
                    | A::Fit
                    | A::ToggleFloor
                    | A::ToggleWireframe
                    | A::ToggleAxes
                    | A::ToggleBounds
                    | A::ToggleLampIcon
                    | A::ToggleFullscreen
                    | A::ToggleFrameless
                    | A::Help
                    | A::Cancel
                    | A::Orbit
                    | A::Pan
                    | A::ToggleCompare
                    | A::ToggleHighlight
                    | A::ModeBasic
                    | A::ModeRig
                    | A::ModeAnimation
                    | A::ModeCompare
            )
        {
            return;
        }
        // ADR-0075: object tools belong to Basic, playback to Animation.
        let mode = self.ui.mode();
        if (matches!(action, A::Grab | A::DeleteObject) && mode != viewer_ui::Mode::Basic)
            || (matches!(action, A::TogglePlayback | A::FrameBack | A::FrameForward)
                && mode != viewer_ui::Mode::Animation)
        {
            return;
        }
        match action {
            A::ModeBasic => self.set_mode(viewer_ui::Mode::Basic),
            A::ModeRig => self.set_mode(viewer_ui::Mode::Rig),
            A::ModeAnimation => self.set_mode(viewer_ui::Mode::Animation),
            A::ModeCompare => self.set_mode(viewer_ui::Mode::Compare),
            // Owner 2026-12-16: where the snowflake button is (Basic, Compare).
            A::ToggleFreeze
                if matches!(mode, viewer_ui::Mode::Basic | viewer_ui::Mode::Compare) =>
            {
                self.ui.toggle_freeze();
                eprintln!("selection_frozen on={} key=true", self.ui.selection_frozen);
            }
            A::ToggleFreeze => {}
            A::ToggleCompare => self.compare_toggle = true,
            A::ToggleHighlight => {
                if self.parked.is_some() {
                    self.compare_highlight = Some(!self.compare.highlight);
                }
            }
            A::Open => self.open_requested(),
            A::Save => self.pending_overwrite = true,
            A::SaveCopy => self.pending_save = true,
            A::Undo => self.request_history(EditKind::Undo),
            A::Redo => self.request_history(EditKind::Redo),
            A::Fit => {
                if self.parked.is_some() {
                    self.compare_fit = true;
                } else if let Some(asset) = self.current.as_ref() {
                    self.camera.fit(asset.snapshot().bounds);
                }
            }
            A::ToggleFloor => {
                let on = self.ui.toggle_floor();
                eprintln!("floor_toggle on={on}");
            }
            A::ToggleWireframe => {
                self.ui.wireframe = !self.ui.wireframe && self.ui.wireframe_supported;
            }
            A::ToggleAxes => self.ui.show_axes = !self.ui.show_axes,
            A::ToggleBounds => self.ui.show_bounds = !self.ui.show_bounds,
            A::ToggleLampIcon => self.ui.lamp_icon = !self.ui.lamp_icon,
            // Owner 2026-12-16: the same key hides the joint gizmo in Rig
            // and Animation.
            A::ToggleModelGizmo
                if matches!(mode, viewer_ui::Mode::Rig | viewer_ui::Mode::Animation) =>
            {
                self.ui.joint_gizmo_on = !self.ui.joint_gizmo_on;
                self.ui.set_status(
                    if self.ui.joint_gizmo_on {
                        "Гизмо сустава показано"
                    } else {
                        "Гизмо сустава скрыто"
                    },
                    false,
                );
            }
            A::ToggleModelGizmo if mode == viewer_ui::Mode::Basic => {
                self.ui.model_gizmo_on = !self.ui.model_gizmo_on
            }
            A::ToggleModelGizmo => {}
            A::ToggleOutline => self.ui.outline_on = !self.ui.outline_on,
            A::DeleteObject => self.delete_selected(),
            // ADR-0075: Q hides the left block of the mode on screen.
            A::ToggleLeftPanel => {
                if self.ui.mode() == viewer_ui::Mode::Rig {
                    self.ui.show_skeleton = !self.ui.show_skeleton;
                } else if self.ui.mode() == viewer_ui::Mode::Animation {
                    self.ui.show_clips = !self.ui.show_clips;
                } else {
                    self.ui.show_tree = !self.ui.show_tree;
                }
            }
            A::ToggleSkeleton => {
                self.ui.skeleton_on = !self.ui.skeleton_on;
                self.ui.set_status(
                    if self.ui.skeleton_on {
                        "Риг показан (Z)"
                    } else {
                        "Риг скрыт (Z)"
                    },
                    false,
                );
            }
            A::Grab => self.toggle_grab(),
            A::TogglePlayback => self.toggle_playback(),
            A::FrameBack => self.step_frame(-1.),
            A::FrameForward => self.step_frame(1.),
            A::ToggleRightPanel => self.ui.show_summary = !self.ui.show_summary,
            A::ToggleFrameless => self.ui.frameless = !self.ui.frameless,
            A::ToggleFullscreen => {
                self.ui.window_mode = if self.ui.window_mode == viewer_ui::WindowMode::Fullscreen {
                    viewer_ui::WindowMode::Normal
                } else {
                    viewer_ui::WindowMode::Fullscreen
                };
            }
            A::Help => self.ui.help(),
            A::Cancel => {
                // ADR-0071 (R12): Esc in «Очистить сцену?» closes only the
                // question — the window mode, loads, edits and saves stay.
                if self.ui.confirm_clear {
                    self.ui.confirm_clear = false;
                    return;
                }
                if self.object_drag.as_ref().is_some_and(|d| d.grab) {
                    self.object_drag = None;
                    self.ui.set_status("Захват отменён", false);
                    return;
                }
                if self.ui.window_mode == viewer_ui::WindowMode::Fullscreen {
                    self.ui.window_mode = viewer_ui::WindowMode::Normal;
                }
                self.ui.dismiss_help();
                if self.compare.is_loading() {
                    self.compare.cancel();
                    self.ui.set_status("Compare: загрузка отменена", false);
                }
                if self.importing {
                    self.cancel_import();
                }
                self.cancel_edit();
            }
            A::Orbit | A::Pan => (),
        }
    }
    /// Scene node under a window position (pixels), if any.
    fn pick_at(&mut self, x: f64, y: f64) -> Option<ad_document::NodeId> {
        self.pick_hit(x, y).map(|(node, _)| node)
    }
    /// Scene node and world point under a window position (pixels).
    /// Exactly under the pointer first; if that misses, the nearest hit on
    /// rings 3 and 6 pixels around it, so small or far objects (a few
    /// pixels on screen) can still be clicked.
    fn pick_hit(&mut self, x: f64, y: f64) -> Option<(ad_document::NodeId, glam::Vec3)> {
        // ADR-0075: objects are picked in Basic only (Rig and Animation pick
        // joints through `pose_pick`).
        if self.ui.work != viewer_ui::Mode::Basic {
            return None;
        }
        self.pick_shown(x, y)
    }
    /// The node under the pointer as shown (a clip frame in Animation) and
    /// the world point hit; nothing in Compare (ADR-0068).
    fn pick_shown(&mut self, x: f64, y: f64) -> Option<(ad_document::NodeId, glam::Vec3)> {
        const RINGS: [f64; 3] = [0., 3., 6.];
        if self.parked.is_some() {
            return None;
        }
        self.current.as_ref()?;
        let moved = self.shown_moves();
        self.ui.viewport_uv(x, y)?;
        self.ensure_pick_cache();
        let asset = self.current.as_ref()?;
        let cache = self.pick_cache.as_ref()?;
        let (w, h) = self.last_view;
        let marks = ui_model::node_marks(asset.document(), &self.ui.tree);
        let snapshot = asset.snapshot();
        // Owner 2026-12-16: a frozen selection — only the selected objects
        // (with everything under them) can be hit.
        let frozen =
            (self.ui.selection_frozen && self.ui.work == viewer_ui::Mode::Basic).then(|| {
                let mut allowed = vec![false; snapshot.draws.len()];
                for node in self.ui.tree.all_selected() {
                    for draw in self.subtree_draws(node) {
                        if let Some(a) = allowed.get_mut(draw) {
                            *a = true;
                        }
                    }
                }
                allowed
            });
        for radius in RINGS {
            let steps = if radius == 0. { 1 } else { 8 };
            let mut best: Option<(usize, glam::Vec3, f32)> = None;
            for k in 0..steps {
                let angle = k as f64 * std::f64::consts::TAU / 8.;
                let (px, py) = (x + radius * angle.cos(), y + radius * angle.sin());
                let Some(uv) = self.ui.viewport_uv(px, py) else {
                    continue;
                };
                let Some((origin, direction)) = picking::ray(&self.camera, uv, w, h) else {
                    continue;
                };
                if let Some((draw, t)) = picking::pick_moved(
                    snapshot,
                    &cache.data,
                    origin,
                    direction,
                    |i| {
                        // Skipped: hidden, or outside a frozen selection.
                        marks.get(snapshot.draws[i].node.0).is_some_and(|m| m.0)
                            || frozen
                                .as_ref()
                                .is_some_and(|f| f.get(i).copied() != Some(true))
                    },
                    |i| {
                        let node = snapshot.draws[i].node.0;
                        moved.as_ref()?.get(node).copied().flatten()
                    },
                ) && best.is_none_or(|b| t < b.2)
                {
                    best = Some((draw, origin + direction * t, t));
                }
            }
            if let Some((draw, hit, _)) = best {
                return Some((snapshot.draws[draw].node, hit));
            }
        }
        None
    }
    /// Per node: how a rigid part stands in the Animation frame on screen
    /// relative to the snapshot (rest), for picking what is seen; skinned
    /// meshes and unmoved nodes give None. Nothing outside Animation.
    fn shown_moves(&self) -> Option<Vec<Option<glam::Mat4>>> {
        if self.ui.mode() != viewer_ui::Mode::Animation {
            return None;
        }
        let pose = self.playback.shown_pose()?;
        let document = self.current.as_ref()?.document();
        let cancel = ad_document::Cancellation::default();
        let shown = document.view().node_worlds(Some(pose), &cancel).ok()?;
        let rest = document.view().node_worlds(None, &cancel).ok()?;
        let motion = document.motions();
        Some(
            shown
                .iter()
                .zip(&rest)
                .enumerate()
                .map(|(node, (shown, rest))| {
                    if matches!(motion.get(node), Some(ad_document::Motion::Skinned)) {
                        return None;
                    }
                    let shown = glam::Mat4::from_cols_array_2d(shown.as_ref()?);
                    let rest = glam::Mat4::from_cols_array_2d(rest.as_ref()?);
                    let moved = shown * rest.inverse();
                    (moved.is_finite() && !moved.abs_diff_eq(glam::Mat4::IDENTITY, 1e-6))
                        .then_some(moved)
                })
                .collect(),
        )
    }
    /// Owner 2026-12-16: what a click on the model selects in Rig and
    /// Animation — on a skinned mesh the nearest joint of its skin (at
    /// rest), on a rigid part the part itself or the nearest node above it
    /// the gizmo works on (Animation: keyed in the clip first; Rig: a skin
    /// joint).
    fn pose_pick(&mut self, x: f64, y: f64) -> Option<ad_document::NodeId> {
        let (node, hit) = self.pick_shown(x, y)?;
        let animation = self.ui.mode() == viewer_ui::Mode::Animation;
        let clip = self.playback.controls.clip;
        let parents = self.pick_cache.as_ref()?.parents.clone();
        let document = self.current.as_ref()?.document();
        let rig = document.rig();
        let skin_joint = |n: ad_document::NodeId| {
            rig.is_some_and(|rig| rig.skins.iter().any(|s| s.joints.contains(&n)))
        };
        let skin = rig.and_then(|rig| rig.node_skin(node));
        if let Some(skin) = skin {
            let rest = document
                .view()
                .node_worlds(None, &ad_document::Cancellation::default())
                .ok()?;
            return skin
                .joints
                .iter()
                .filter(|j| !animation || document.can_animate_node(**j))
                .filter_map(|j| {
                    let m = (*rest.get(j.0)?)?;
                    let at = glam::Vec3::new(m[3][0], m[3][1], m[3][2]);
                    Some((*j, at.distance_squared(hit)))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(joint, _)| joint);
        }
        let keyed: Vec<bool> = match clip.and_then(|c| document.animation_clips().get(c)) {
            Some(active) if animation => {
                let mut keyed = vec![false; document.nodes().len()];
                for track in active.tracks() {
                    if let Some(k) = keyed.get_mut(track.node().0) {
                        *k = true;
                    }
                }
                keyed
            }
            _ => Vec::new(),
        };
        let chain: Vec<ad_document::NodeId> =
            std::iter::successors(Some(node.0), |n| parents.get(*n).copied().flatten())
                .take(parents.len() + 1)
                .map(ad_document::NodeId)
                .collect();
        if animation {
            chain
                .iter()
                .copied()
                .find(|n| keyed.get(n.0).copied().unwrap_or(false) && document.can_animate_node(*n))
                .or_else(|| {
                    chain
                        .iter()
                        .copied()
                        .find(|n| document.can_animate_node(*n))
                })
        } else {
            chain.into_iter().find(|n| skin_joint(*n))
        }
    }
    /// A plain click in Rig or Animation: the joint or part under the
    /// pointer becomes the gizmo's; a double click on empty space clears it
    /// (owner 2026-12-16) and the gizmo goes away.
    fn pose_click(&mut self, x: f64, y: f64) {
        let picked = self.pose_pick(x, y);
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        let document = asset.document();
        let id = document.id().0;
        let joint = viewer_ui::skeleton_ui::joint_id(id);
        let animation_node = viewer_ui::skeleton_ui::animation_node_id(id);
        if let Some(node) = picked {
            self.pose_empty_click = None;
            let animatable = document.can_animate_node(node) && !self.playback.controls.playing;
            let name = document
                .nodes()
                .get(node.0)
                .map_or_else(String::new, |n| n.name.clone());
            self.ui.context.data_mut(|d| {
                d.insert_temp(joint, node);
                if animatable {
                    d.insert_temp(animation_node, node);
                }
            });
            if animatable {
                self.playback.preview_live(None);
            }
            eprintln!("pose_pick node={} animatable={animatable}", node.0);
            self.ui.set_status(format!("Выбран узел: {name}"), false);
            return;
        }
        let now = Instant::now();
        let near = DOUBLE_CLICK_DISTANCE * f64::from(self.ui.context.pixels_per_point());
        let double = self
            .pose_empty_click
            .is_some_and(|(at, px, py)| now - at <= DOUBLE_CLICK && (px - x).hypot(py - y) <= near);
        if !double {
            self.pose_empty_click = Some((now, x, y));
            return;
        }
        self.pose_empty_click = None;
        self.ui.context.data_mut(|d| {
            d.remove::<ad_document::NodeId>(joint);
            d.remove::<ad_document::NodeId>(animation_node);
        });
        self.playback.preview_live(None);
        eprintln!("pose_selection_cleared");
        self.ui.set_status("Выбор снят", false);
    }
    /// Left-button drag of an object: move it in the plane facing the camera
    /// through the grabbed point.
    fn drag_object(&mut self, x: f64, y: f64) {
        let Some(uv) = self.ui.viewport_uv(x, y) else {
            return;
        };
        let (w, h) = self.last_view;
        let Some(drag) = self.object_drag.as_mut() else {
            return;
        };
        let Some((origin, direction)) = picking::ray(&self.camera, uv, w, h) else {
            return;
        };
        let normal = glam::Vec3::from_array(self.camera.view_direction());
        let denominator = direction.dot(normal);
        if denominator.abs() < 1e-6 {
            return;
        }
        let t = (drag.hit - origin).dot(normal) / denominator;
        if t > 0. {
            drag.offset = origin + direction * t - drag.hit;
        }
    }
    /// Gives the OS window the mode chosen in «Настройки → Окно» / F11.
    fn apply_window_mode(&mut self) {
        use viewer_ui::WindowMode as W;
        let state = (self.ui.window_mode, self.ui.frameless);
        if state == self.applied_window_mode || self.smoke.is_some() {
            return;
        }
        let Some(window) = self.window.as_ref() else {
            return;
        };
        match state.0 {
            W::Fullscreen => {
                window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)))
            }
            W::Normal => window.set_fullscreen(None),
        }
        // F1: a window without frame and title bar (same place and size).
        window.set_decorations(!state.1);
        eprintln!("window_mode {} frameless={}", state.0.key(), state.1);
        self.applied_window_mode = state;
    }
    /// Hover pick of the latest pointer move, at most once per frame.
    fn update_hover(&mut self) {
        if let Some((x, y)) = self.hover_request.take() {
            self.ui.hover_node = self.pick_at(x, y);
        }
    }
    /// Builds the picking data of the shown snapshot once.
    fn ensure_pick_cache(&mut self) {
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        let key = (asset.snapshot().revision, asset.document().id());
        if self.pick_cache.as_ref().is_some_and(|c| c.key == key) {
            return;
        }
        let document = asset.document();
        let mut parents = vec![None; document.nodes().len()];
        for (i, node) in document.nodes().iter().enumerate() {
            for child in &node.children {
                if let Some(p) = parents.get_mut(child.0) {
                    *p = Some(i);
                }
            }
        }
        self.pick_cache = Some(PickCache {
            key,
            data: picking::PickData::new(asset.snapshot()),
            parents,
        });
    }
    /// Outline of this frame: the selected and the hovered node with all
    /// their children (the hovered one only when it is another node).
    fn outline_settings(&mut self) -> ad_render_vulkan::outline::OutlineSettings {
        if !self.ui.outline_on || self.current.is_none() {
            return Default::default();
        }
        self.ensure_pick_cache();
        let selected = self.ui.tree.all_selected();
        let hovered = self.ui.hover_node.filter(|h| !self.ui.tree.is_selected(*h));
        let mut selected_draws: Vec<usize> = selected
            .iter()
            .flat_map(|n| self.subtree_draws(*n))
            .collect();
        selected_draws.sort_unstable();
        selected_draws.dedup();
        ad_render_vulkan::outline::OutlineSettings {
            selected: selected_draws,
            hovered: hovered.map(|n| self.subtree_draws(n)).unwrap_or_default(),
            color: self
                .ui
                .outline_color
                .map(|i| viewer_ui::OUTLINE_COLORS[i % viewer_ui::OUTLINE_COLORS.len()]),
            width: self.ui.outline_width,
        }
    }
    /// Selects a node (Work-Tree, Info, outline) or clears the selection.
    fn select(&mut self, node: Option<ad_document::NodeId>) {
        self.ui.tree.select_only(node);
        let name = node
            .and_then(|n| {
                self.current
                    .as_ref()?
                    .document()
                    .nodes()
                    .get(n.0)
                    .map(|n| n.name.clone())
            })
            .map(|n| {
                if n.is_empty() {
                    "Без имени".to_string()
                } else {
                    n
                }
            });
        match name {
            Some(name) => self.ui.set_status(format!("Выбран объект: {name}"), false),
            None => eprintln!("selection_cleared"),
        }
    }
    /// ADR-0085: opens or closes the channel by the owner's switch, takes
    /// what the pipe thread reported and answers the agent's requests.
    fn agent_tick(&mut self) {
        if self.smoke_agent_wanted && self.current.is_some() && self.agent.is_none() {
            self.ui.agents = agent::Switches {
                channel: true,
                scan: true,
                edit: true,
                handoff: true,
            };
        }
        match (self.ui.agents.channel, self.agent.is_some()) {
            (true, false) => self.open_agent_channel(),
            (false, true) => self.close_agent_channel("канал выключен владельцем"),
            _ => {}
        }
        let Some(channel) = self.agent.as_ref() else {
            return;
        };
        let events = channel.poll();
        let mut failed = None;
        for event in events {
            match event {
                agent_pipe::Event::Connected {
                    conn,
                    client,
                    version,
                    pid,
                } => {
                    eprintln!(
                        "agent_connected conn={conn} client={client:?} version={version:?} pid={pid}"
                    );
                    self.ui
                        .set_status(format!("Агент подключился: {client}"), false);
                    self.ui.agent_client = Some(client.clone());
                    self.agent_conn = Some((conn, client));
                }
                agent_pipe::Event::Request { conn, id, request } => {
                    // Edits that run in the background answer when they end.
                    if let Some(reply) = self.agent_answer(conn, &id, request)
                        && let Some(channel) = self.agent.as_ref()
                    {
                        channel.send(conn, ad_agent::session::answer(&id, reply));
                    }
                }
                agent_pipe::Event::Closed { conn, reason } => {
                    eprintln!("agent_disconnected conn={conn} reason={reason:?}");
                    if self.agent_conn.as_ref().is_some_and(|c| c.0 == conn) {
                        let name = self.agent_conn.take().map(|c| c.1).unwrap_or_default();
                        self.ui.agent_client = None;
                        self.ui
                            .set_status(format!("Агент отключился: {name}"), false);
                    }
                    self.agent_tasks.retain(|t| t.0 != conn);
                }
                agent_pipe::Event::Failed(error) => failed = Some(error),
            }
        }
        if let Some(error) = failed {
            eprintln!("agent_channel_failed error={error:?}");
            self.ui.agents.channel = false;
            self.close_agent_channel(&format!("сбой канала: {error}"));
            self.ui
                .set_status(format!("Канал агентов закрыт после сбоя: {error}"), true);
        }
        self.agent_finished_scans();
        self.advance_agent_edits();
        self.advance_agent_handoff();
        self.announce_document_change();
        self.advance_agent_smoke();
    }
    fn open_agent_channel(&mut self) {
        let name = agent_pipe::pipe_name();
        let session = std::process::id().to_string();
        match agent_pipe::Channel::start(
            name.clone(),
            self.agent_registry.clone(),
            env!("CARGO_PKG_VERSION").to_owned(),
            session,
        ) {
            Ok(channel) => {
                let started = history::now();
                self.agent_endpoint = data_dir::root().map(|root| agent::endpoint_path(&root));
                if let Some(path) = self.agent_endpoint.as_ref()
                    && let Err(error) = agent::write_endpoint(
                        path,
                        &agent::endpoint(&name, env!("CARGO_PKG_VERSION"), started),
                    )
                {
                    eprintln!(
                        "agent_endpoint_failed path={} error={error}",
                        path.display()
                    );
                }
                eprintln!(
                    "agent_channel_open pipe={name} tools={}",
                    self.agent_registry.len()
                );
                self.ui.agent_note = format!("Канал открыт: {name}");
                self.agent = Some(channel);
            }
            Err(error) => {
                eprintln!("agent_channel_failed error={error:?}");
                self.ui.agents.channel = false;
                self.ui.agent_note = format!("Канал не открыт: {error}");
                self.ui
                    .set_status(format!("Канал агентов не открыт: {error}"), true);
            }
        }
    }
    fn close_agent_channel(&mut self, why: &str) {
        let Some(channel) = self.agent.take() else {
            return;
        };
        // Dropping the channel stops its thread and closes the pipe.
        drop(channel);
        if let Some(job) = self.agent_handoff.take() {
            // The job stops at its next check; nobody waits for its folder.
            job.cancel();
        }
        if let Some(path) = self.agent_endpoint.take() {
            agent::remove_endpoint(&path);
        }
        self.agent_conn = None;
        self.agent_tasks.clear();
        self.ui.agent_client = None;
        self.ui.agent_note = "Канал закрыт".into();
        eprintln!("agent_channel_closed why={why:?}");
    }
    /// One request of connection `conn`, answered from the shown model.
    fn agent_answer(
        &mut self,
        conn: u64,
        id: &ad_agent::rpc::Id,
        request: ad_agent::session::Request,
    ) -> Option<Result<serde_json::Value, ad_agent::rpc::Error>> {
        use ad_agent::rpc::{Code, Error};
        let switches = self.ui.agents;
        let call = match request {
            ad_agent::session::Request::ListTools => {
                return Some(Ok(self.agent_registry.list(|k| switches.allows(k))));
            }
            ad_agent::session::Request::Call(call) => call,
        };
        if !switches.allows(call.kind) {
            let switch = agent::Switches::label(call.kind);
            eprintln!("agent_refused tool={} switch={switch:?}", call.tool);
            return Some(Err(Error::new(
                Code::NotAllowed,
                format!("the owner's switch «{switch}» is off"),
            )
            .with("switch", serde_json::json!(switch))));
        }
        if call.tool == "scan_run" {
            return Some(self.agent_scan(conn, &call));
        }
        if call.tool == "motion_check" {
            if self.motion_running {
                return Some(Err(Error::new(
                    Code::Busy,
                    "a motion check is running; wait for its task/finished",
                )));
            }
            if !self.start_motion_check() {
                return Some(Err(Error::new(
                    Code::NotFound,
                    "the shown model has no clips",
                )));
            }
            self.agent_task_seq += 1;
            let task = format!("motion-{}", self.agent_task_seq);
            self.agent_motion = Some((conn, task.clone()));
            let snapshot = self
                .current
                .as_ref()
                .map(|a| (a.document().id().0, a.document().revision()));
            return Some(Ok(ad_agent::tools::envelope(
                serde_json::json!({"task": task, "started": true, "next": "motion_findings after task/finished"}),
                snapshot,
                &call.warnings,
                &[],
            )));
        }
        if call.kind == ad_agent::tools::Kind::Edit {
            return self.agent_edit_call(conn, id, call);
        }
        if call.tool == "surgeon_handoff" {
            return Some(self.agent_handoff_start(conn, &call));
        }
        let models = self.agent_models();
        let (path, dirty, read_only) = if self.parked.is_none() {
            (self.working_path.as_deref(), self.is_dirty(), false)
        } else {
            let path = self
                .compare
                .shown
                .and_then(|s| self.compare.slots.get(s)?.as_ref()?.path.as_deref());
            (path, false, true)
        };
        let ctx = agent::Context {
            motion: self.motion.as_deref(),
            bone_map: self.ui.bone_map.as_deref(),
            asset: self.current.as_ref(),
            path,
            dirty,
            read_only,
            scan: self.ui.scan.as_deref(),
            scan_running: self.scan_running,
            models,
            history: self.history.as_ref(),
            run: u64::from(std::process::id()),
        };
        Some(agent::answer(&call, &ctx))
    }
    /// `scan_run`: the same scan as the owner's buttons, in the background.
    fn agent_scan(
        &mut self,
        conn: u64,
        call: &ad_agent::tools::Call,
    ) -> Result<serde_json::Value, ad_agent::rpc::Error> {
        use ad_agent::rpc::{Code, Error};
        let key = call
            .arguments
            .get("level")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("deep");
        let level = agent::level_of(key)
            .ok_or_else(|| Error::new(Code::InvalidParams, format!("no scan level {key:?}")))?;
        let Some(asset) = self.current.as_ref() else {
            return Err(Error::new(Code::UnknownDocument, "AD shows no model"));
        };
        let snapshot = (asset.document().id().0, asset.document().revision());
        if let Some(running) = self.scan_running {
            return Err(Error::new(
                Code::Busy,
                format!(
                    "a {} scan is running; wait for it",
                    agent::level_key(running)
                ),
            )
            .with("running", serde_json::json!(agent::level_key(running))));
        }
        self.agent_task_seq += 1;
        let task = format!("scan-{}", self.agent_task_seq);
        let client = self
            .agent_conn
            .as_ref()
            .map(|c| c.1.clone())
            .unwrap_or_default();
        eprintln!("agent_scan task={task} level={key} client={client:?}");
        self.start_scan(level);
        self.agent_tasks.push((conn, task.clone(), level));
        Ok(ad_agent::tools::envelope(
            serde_json::json!({"task": task, "level": key, "started": true}),
            Some(snapshot),
            &call.warnings,
            &[],
        ))
    }
    /// `task/finished` for the agent's scans once nothing runs any more.
    fn agent_finished_scans(&mut self) {
        if self.scan_running.is_some() || self.agent_tasks.is_empty() {
            return;
        }
        let tasks = std::mem::take(&mut self.agent_tasks);
        let Some(channel) = self.agent.as_ref() else {
            return;
        };
        let current = self
            .current
            .as_ref()
            .map(|a| (a.document().id(), a.document().revision()));
        for (conn, task, level) in tasks {
            let done = self
                .ui
                .scan
                .as_deref()
                .filter(|s| s.level == level && Some((s.document, s.revision)) == current);
            let params = serde_json::json!({
                "task": task,
                "level": agent::level_key(level),
                "ok": done.is_some(),
                "document": current.map(|c| c.0.0),
                "revision": current.map(|c| c.1),
                "cards": done.map(|s| s.cards.len()),
                "millis": done.map(|s| s.millis as u64),
            });
            eprintln!("agent_task_finished task={task} ok={}", done.is_some());
            channel.send(conn, ad_agent::rpc::notification("task/finished", params));
        }
    }
    /// The models open in AD for `model_list`.
    fn agent_models(&self) -> Vec<agent::ModelEntry> {
        let entry = |asset: &PreparedAsset, path: Option<&std::path::Path>, place, slot, shown| {
            agent::ModelEntry {
                document: asset.document().id().0,
                revision: asset.document().revision(),
                name: asset.document().name().to_owned(),
                path: path.map(std::path::Path::to_path_buf),
                place,
                slot,
                shown,
            }
        };
        let mut models = Vec::new();
        if self.parked.is_none() {
            if let Some(asset) = self.current.as_ref() {
                models.push(entry(
                    asset,
                    self.working_path.as_deref(),
                    "basic",
                    None,
                    true,
                ));
            }
            return models;
        }
        for slot in 0..self.compare.slots.len() {
            if let (Some(asset), Some(e)) =
                (self.slot_asset(slot), self.compare.slots[slot].as_ref())
            {
                let basic = self.compare.basic_slot() == Some(slot);
                let path = if basic {
                    self.parked.as_ref().and_then(|p| p.working_path.as_deref())
                } else {
                    e.path.as_deref()
                };
                models.push(entry(
                    asset,
                    path,
                    if basic { "basic" } else { "compare" },
                    Some(slot),
                    self.compare.shown == Some(slot),
                ));
            }
        }
        models
    }
    /// --smoke-agent: once the channel is open, a client in this process
    /// talks to it over the real pipe; the result is printed for the script.
    fn advance_agent_smoke(&mut self) {
        if self.smoke_agent_wanted && self.agent.is_some() && self.smoke_agent.is_none() {
            let name = agent_pipe::pipe_name();
            self.smoke_agent = Some(std::thread::spawn(move || agent_smoke_client(&name)));
            return;
        }
        if self
            .smoke_agent
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
        {
            self.smoke_agent_wanted = false;
            let result = self.smoke_agent.take().map(|t| {
                t.join()
                    .unwrap_or_else(|_| Err("the client panicked".into()))
            });
            match result {
                Some(Ok(line)) => eprintln!("agent_smoke {line} ok=true"),
                Some(Err(error)) => eprintln!("agent_smoke error={error:?} ok=false"),
                None => {}
            }
        }
    }
    /// Owner 2026-12-16: while the selection is frozen a click in the
    /// viewport does not change it; says so in the status line.
    fn selection_frozen_notice(&mut self) -> bool {
        if self.ui.selection_frozen {
            self.ui.set_status(
                "Выбор заморожен: другие объекты не выбираются · снять — кнопка со снежинкой или S",
                false,
            );
        }
        self.ui.selection_frozen
    }
    /// --smoke-freeze: the object at the viewport centre is hit; frozen on
    /// another object (or on nothing) it is not, and a click keeps the
    /// selection. The smoke script requires `ok=true`.
    fn freeze_smoke(&mut self) {
        let [cx, cy] = self.ui.scene_centre_px();
        let before = self.pick_at(cx, cy);
        let node_count = self
            .current
            .as_ref()
            .map_or(0, |a| a.document().nodes().len());
        let centre_draws = before.map(|n| self.subtree_draws(n)).unwrap_or_default();
        let other = (0..node_count).map(ad_document::NodeId).find(|&n| {
            let draws = self.subtree_draws(n);
            !draws.is_empty() && draws.iter().all(|d| !centre_draws.contains(d))
        });
        self.ui.tree.select_only(other);
        self.ui.selection_frozen = true;
        let after = self.pick_at(cx, cy);
        let allowed = other.map(|n| self.subtree_draws(n)).unwrap_or_default();
        let after_ok =
            after.is_none_or(|n| self.subtree_draws(n).iter().all(|d| allowed.contains(d)));
        // The release path of a plain click while frozen.
        let blocked = self.selection_frozen_notice();
        let kept = self.ui.tree.all_selected() == other.into_iter().collect::<Vec<_>>();
        self.ui.selection_frozen = false;
        self.ui.tree.select_only(None);
        let ok = before.is_some() && after_ok && blocked && kept;
        eprintln!(
            "freeze_smoke before={} other={} after={} kept={kept} ok={ok}",
            before.map_or(-1, |n| n.0 as i64),
            other.map_or(-1, |n| n.0 as i64),
            after.map_or(-1, |n| n.0 as i64),
        );
    }
    /// Owner 2026-12-16: the freeze holds while the same model is shown.
    fn track_frozen_selection(&mut self) {
        let shown = self.current.as_ref().map(|a| a.document().id());
        if !self.ui.selection_frozen {
            if self.frozen_on.take().is_some() {
                eprintln!("selection_frozen on=false");
            }
            return;
        }
        match (self.frozen_on, shown) {
            (None, Some(id)) => {
                self.frozen_on = Some(id);
                eprintln!(
                    "selection_frozen on=true selected={}",
                    self.ui.tree.all_selected().len()
                );
            }
            (Some(was), Some(id)) if was == id => {}
            _ => {
                self.ui.selection_frozen = false;
                self.frozen_on = None;
                eprintln!("selection_frozen on=false reason=model_changed");
                if shown.is_some() {
                    self.ui
                        .set_status("Заморозка выбора снята: показана другая модель", false);
                }
            }
        }
    }
    /// Draws of a node and all nodes under it.
    fn subtree_draws(&self, node: ad_document::NodeId) -> Vec<usize> {
        let (Some(asset), Some(cache)) = (self.current.as_ref(), self.pick_cache.as_ref()) else {
            return Vec::new();
        };
        asset
            .snapshot()
            .draws
            .iter()
            .enumerate()
            .filter(|(_, d)| {
                let mut at = Some(d.node.0);
                let mut steps = 0;
                while let Some(n) = at {
                    if n == node.0 {
                        return true;
                    }
                    steps += 1;
                    if steps > cache.parents.len() {
                        return false;
                    }
                    at = cache.parents.get(n).copied().flatten();
                }
                false
            })
            .map(|(i, _)| i)
            .collect()
    }
    /// X / Delete: takes the selected object out of the scene (one edit,
    /// Undo brings it back; «Сохранить» writes it).
    fn delete_selected(&mut self) {
        let nodes = self.top_level(self.ui.tree.all_selected());
        if nodes.is_empty() {
            self.ui
                .set_status("Нет выбранного объекта: выберите его левой кнопкой", true);
            return;
        }
        let op = if let [node] = nodes[..] {
            ad_document::NodeOp::Detach(node)
        } else {
            ad_document::NodeOp::Many(
                nodes
                    .iter()
                    .map(|n| ad_document::NodeOp::Detach(*n))
                    .collect(),
            )
        };
        if self.request_edit(EditKind::Node(op)) {
            self.ui.tree.select_only(None);
            self.ui.hover_node = None;
            if self.ui.object_gizmo.is_some_and(|g| nodes.contains(&g)) {
                self.ui.object_gizmo = None;
            }
        } else {
            self.ui
                .set_status("Объект сейчас нельзя удалить: идёт другая работа", true);
        }
    }
    /// Space: play / pause the chosen clip (the first one when none is
    /// chosen). Nothing happens while an edit is prepared or without clips.
    fn toggle_playback(&mut self) {
        if self.editing || self.ui.edit.busy.is_some() {
            return;
        }
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        let durations: Vec<f32> = asset
            .document()
            .animation_clips()
            .iter()
            .map(|clip| clip.duration)
            .collect();
        if let Some(controls) = self.playback.controls.toggled(&durations) {
            self.playback.apply(controls);
            self.ui.playback = controls;
        }
    }
    /// Middle button: take the selection (or the object under the pointer)
    /// so that it follows the pointer; pressed again, put it down.
    fn toggle_grab(&mut self) {
        if self.object_drag.as_ref().is_some_and(|d| d.grab) {
            let drag = self.object_drag.take().expect("grab checked");
            self.finish_object_drag(drag);
            return;
        }
        let Some((x, y)) = self.cursor.filter(|(x, y)| self.ui.camera_at(*x, *y)) else {
            return;
        };
        if self.model_pending || self.editing || self.object_drag.is_some() {
            return;
        }
        if self.ui.tree.all_selected().is_empty() {
            let picked = self.pick_at(x, y);
            self.ui.tree.select_only(picked);
        }
        let selected = self.ui.tree.all_selected();
        // ADR-0074: a skinned mesh moves through its skeleton root; a joint
        // inside a skeleton moves in the Rig mode.
        let nodes = match self.movable(selected) {
            Ok(nodes) => nodes,
            Err(reason) => {
                self.ui.set_status(format!("Захват: {reason}"), true);
                return;
            }
        };
        let Some(&node) = nodes.first() else {
            self.ui
                .set_status("Захват: наведите на объект или выделите объекты", true);
            return;
        };
        // The objects' centre sticks to the pointer.
        self.ensure_pick_cache();
        let Some(cache) = self.pick_cache.as_ref() else {
            return;
        };
        let (mut lo, mut hi) = (
            glam::Vec3::splat(f32::INFINITY),
            glam::Vec3::splat(f32::NEG_INFINITY),
        );
        for draw in nodes.iter().flat_map(|n| self.subtree_draws(*n)) {
            if let Some((a, b)) = cache.data.bounds.get(draw) {
                lo = lo.min(*a);
                hi = hi.max(*b);
            }
        }
        if !lo.is_finite() || !hi.is_finite() {
            return;
        }
        self.object_drag = Some(ObjectDrag {
            node,
            nodes,
            grab: true,
            hit: (lo + hi) * 0.5,
            offset: glam::Vec3::ZERO,
            start: (x, y),
            active: true,
        });
        self.drag_object(x, y);
        self.ui.hover_node = None;
        self.ui.set_status(
            "Захват: объекты следуют за курсором · ЛКМ или СКМ — положить, ПКМ или Esc — отмена",
            false,
        );
        eprintln!(
            "grab_started objects={}",
            self.object_drag.as_ref().map_or(0, |d| d.nodes.len())
        );
    }
    /// Gizmo, drag and grab state back to rest: a new model, a cancelled
    /// edit. Nothing stays previewed and the gizmo follows the selection.
    fn reset_gizmo_state(&mut self) {
        self.model_preview = None;
        self.scale_wheel_until = None;
        self.model_pending = false;
        self.model_turning = None;
        self.object_drag = None;
        self.marquee = None;
        self.ui.marquee = None;
        self.ui.object_gizmo = None;
        self.ui.reset_placement_draft();
    }
    /// ADR-0075: switch the workspace mode. Leaving a mode ends its drags,
    /// gizmos and playback (as Esc), so nothing of it stays in the viewport;
    /// the document, history, camera and view settings stay.
    fn set_mode(&mut self, mode: viewer_ui::Mode) {
        let current = self.ui.mode();
        if mode == current {
            return;
        }
        if mode == viewer_ui::Mode::Compare || current == viewer_ui::Mode::Compare {
            // ADR-0068: parking and unparking happen in the Compare toggle.
            self.compare_toggle = true;
        }
        if mode != viewer_ui::Mode::Compare {
            self.ui.work = mode;
        }
        if self.model_pending || self.object_drag.is_some() {
            self.ui
                .set_status("Перетаскивание отменено: сменился режим", false);
        }
        self.reset_gizmo_state();
        self.ui.end_mode_drags();
        if current == viewer_ui::Mode::Animation {
            self.playback.pause_for_edit();
        }
        eprintln!("mode from={} to={}", current.key(), mode.key());
    }
    /// ADR-0076 P9.1: the normal window's place and size (saved with the
    /// view settings); a maximized window keeps the place it returns to;
    /// full screen and minimized are not recorded.
    fn remember_window_place(&mut self) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        if self.ui.window_mode != viewer_ui::WindowMode::Normal
            || window.is_minimized().unwrap_or(false)
        {
            return;
        }
        let maximized = window.is_maximized();
        let mut place = self.ui.window_place.unwrap_or(viewer_ui::WindowPlace {
            x: 0,
            y: 0,
            width: 1200,
            height: 760,
            maximized,
            scale_percent: 0,
        });
        place.maximized = maximized;
        place.scale_percent = (window.scale_factor() * 100.).round().clamp(50., 800.) as u16;
        if !maximized {
            let size = window.inner_size();
            if let Ok(at) = window.outer_position() {
                place.x = at.x;
                place.y = at.y;
            }
            place.width = size.width;
            place.height = size.height;
        }
        if place.valid() {
            self.ui.window_place = Some(place);
        }
    }
    /// ADR-0076 P9.3: «Восстановить» opens the newest left copy (not over
    /// unsaved edits); «Удалить» removes every left copy.
    fn recovery_actions(&mut self, actions: &viewer_ui::Actions) {
        if actions.recover {
            if self.is_dirty() {
                self.ui.set_status(
                    "Сначала сохраните или закройте текущую модель с правками",
                    true,
                );
            } else if let Some(found) = self.recovery_found.first().cloned() {
                self.ui.recovery = None;
                self.ui.previous_crash = None;
                eprintln!("recovery_restore name={}", found.manifest.name);
                self.recovering = Some(found.clone());
                self.start_import(found.model());
            }
        }
        if actions.discard_recovery {
            for found in self.recovery_found.drain(..) {
                recovery::discard(&found.folder);
            }
            self.ui.recovery = None;
            eprintln!("recovery_discarded");
            self.ui.set_status("Автосохранённые правки удалены", false);
        }
    }
    /// ADR-0076 P9.3: keeps the automatic copy in step with the unsaved
    /// edits — written in the background 1.5 s after a change settles (not
    /// more often than every 5 s, not during an edit, save or import), and
    /// removed when the model is saved, back to its saved state or closed.
    fn advance_autosave(&mut self) {
        let Some(folder) = self.autosave_folder.clone() else {
            return;
        };
        if let Some(done) = self.autosaves.poll()
            && done.ticket == self.autosaves.ticket()
        {
            match done.result {
                Ok(stamp) => {
                    eprintln!("autosave_written revision={}", stamp.tag().revision);
                    self.autosaved = Some(stamp);
                    // The restored copy is now kept by this run.
                    if let Some(old) = self.restored_from.take() {
                        recovery::discard(&old);
                    }
                }
                Err(error) => eprintln!("autosave_failed error={}", error.message),
            }
        }
        if self.parked.is_some() {
            return;
        }
        if !self.is_dirty() {
            if self.autosaved.take().is_some() || folder.exists() {
                recovery::discard(&folder);
                eprintln!("autosave_removed");
            }
            self.autosave_seen = None;
            return;
        }
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        let document = asset.document();
        if self
            .autosaved
            .as_ref()
            .is_some_and(|s| s.is_current(document))
        {
            return;
        }
        let tag = document.tag();
        let since = match self.autosave_seen {
            Some((seen, at)) if seen == tag => at,
            _ => {
                self.autosave_seen = Some((tag, Instant::now()));
                return;
            }
        };
        if since.elapsed() < Duration::from_millis(1500)
            || self.editing
            || self.saving
            || self.importing
            || !self.autosaves.is_idle()
            || self
                .autosave_last
                .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.autosave_last = Some(Instant::now());
        let name = std::path::Path::new(document.name())
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case("manifest.json"))
            .unwrap_or_else(|| "model.glb".to_owned());
        let name = if name.to_lowercase().ends_with(".glb") {
            name
        } else {
            format!("{name}.glb")
        };
        let ticket = self.autosaves.request(recovery::AutosaveInput {
            session: asset.session.clone(),
            base: document.stamp(),
            folder,
            manifest: recovery::Manifest {
                source: self.working_path.clone(),
                name,
                saved: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
                revision: document.revision(),
            },
        });
        eprintln!(
            "autosave_started ticket={ticket} revision={}",
            document.revision()
        );
    }
    /// ADR-0075: the pose an edit publishes with — the clip's frame in the
    /// Animation mode, the rest pose elsewhere.
    fn edit_frame(&self) -> Option<(usize, f32)> {
        let controls = self.playback.controls;
        (self.ui.mode() == viewer_ui::Mode::Animation)
            .then_some(())
            .and(controls.clip.map(|clip| (clip, controls.time)))
    }
    /// The nodes the object gizmo works on: the top-level selected nodes
    /// (the primary one when nothing else is selected).
    fn gizmo_nodes(&mut self) -> Vec<ad_document::NodeId> {
        if self.ui.object_gizmo.is_none() {
            return Vec::new();
        }
        let mut all = self.ui.tree.all_selected();
        if all.is_empty() {
            all = self.ui.object_gizmo.into_iter().collect();
        }
        // ADR-0074: joints (Rig mode) get no object gizmo; a skinned mesh
        // is moved through its skeleton root.
        self.movable(all).unwrap_or_default()
    }
    /// ADR-0074: the nodes a move of `nodes` really moves — a skinned-mesh
    /// node becomes its skeleton root — top-level only; a joint inside a
    /// skeleton gives the reason it does not move here.
    fn movable(
        &mut self,
        nodes: Vec<ad_document::NodeId>,
    ) -> Result<Vec<ad_document::NodeId>, String> {
        let Some(asset) = self.current.as_ref() else {
            return Ok(Vec::new());
        };
        let document = asset.document();
        let motion = document.motions();
        let mut moved = Vec::new();
        for node in nodes {
            match motion.get(node.0).copied() {
                Some(ad_document::Motion::Joint) => {
                    return Err(
                        "отдельный сустав двигается в режиме Rig; здесь скелет двигается за его корень".into(),
                    );
                }
                Some(ad_document::Motion::Skinned) => match document.skeleton_root(node) {
                    Some(root) => moved.push(root),
                    None => {
                        return Err("у этого скин-меша нет общего корня скелета".into());
                    }
                },
                _ => moved.push(node),
            }
        }
        moved.sort_by_key(|n| n.0);
        moved.dedup();
        Ok(self.top_level(moved))
    }
    /// Shift + click adds the object under the pointer, Ctrl + click removes
    /// it; a click on empty space with a modifier changes nothing.
    fn modified_click(&mut self, x: f64, y: f64) {
        if self.selection_frozen_notice() {
            return;
        }
        let Some(node) = self.pick_at(x, y) else {
            return;
        };
        if self.press_mods.ctrl {
            self.ui.tree.select_remove(node);
        } else {
            self.ui.tree.select_add(node);
        }
        eprintln!(
            "select_modified ctrl={} selected={}",
            self.press_mods.ctrl,
            self.ui.tree.all_selected().len()
        );
    }
    /// A left-button drag ends: one edit moves every dragged object.
    fn finish_object_drag(&mut self, drag: ObjectDrag) {
        if drag.offset.length() <= 0. {
            return;
        }
        let delta = glam::Mat4::from_translation(drag.offset);
        let ops: Option<Vec<_>> = drag
            .nodes
            .iter()
            .map(|node| match self.object_edit(*node, delta)? {
                EditKind::Node(op) => Some(op),
                _ => None,
            })
            .collect();
        let Some(mut ops) = ops.filter(|ops| !ops.is_empty()) else {
            return;
        };
        let op = if ops.len() == 1 {
            ops.remove(0)
        } else {
            ad_document::NodeOp::Many(ops.into())
        };
        if !self.request_edit(EditKind::Node(op)) {
            self.ui
                .set_status("Объект сейчас нельзя переместить: идёт другая работа", true);
        }
    }
    /// `nodes` without those that lie under another one of them (moving or
    /// deleting the parent already takes them along).
    fn top_level(&mut self, nodes: Vec<ad_document::NodeId>) -> Vec<ad_document::NodeId> {
        self.ensure_pick_cache();
        let Some(cache) = self.pick_cache.as_ref() else {
            return nodes;
        };
        nodes
            .iter()
            .copied()
            .filter(|node| {
                let mut at = cache.parents.get(node.0).copied().flatten();
                let mut steps = 0;
                while let Some(parent) = at
                    && steps <= cache.parents.len()
                {
                    if nodes.iter().any(|n| n.0 == parent) {
                        return false;
                    }
                    at = cache.parents.get(parent).copied().flatten();
                    steps += 1;
                }
                true
            })
            .collect()
    }
    /// Nodes whose geometry has a vertex inside the window-pixel rectangle
    /// (hidden ones skipped), in draw order.
    fn nodes_in_box(&mut self, a: (f64, f64), b: (f64, f64)) -> Vec<ad_document::NodeId> {
        self.ensure_pick_cache();
        let (Some(asset), Some(cache)) = (self.current.as_ref(), self.pick_cache.as_ref()) else {
            return Vec::new();
        };
        let (Some(ua), Some(ub)) = (
            self.ui.viewport_uv_unclamped(a.0, a.1),
            self.ui.viewport_uv_unclamped(b.0, b.1),
        ) else {
            return Vec::new();
        };
        let (lo, hi) = (
            [ua[0].min(ub[0]), ua[1].min(ub[1])],
            [ua[0].max(ub[0]), ua[1].max(ub[1])],
        );
        let (w, h) = self.last_view;
        let matrix = glam::Mat4::from_cols_array_2d(&self.camera.matrix(w, h));
        let marks = ui_model::node_marks(asset.document(), &self.ui.tree);
        let snapshot = asset.snapshot();
        let mut found = Vec::new();
        for draw in picking::draws_in_box(snapshot, &cache.data, matrix, lo, hi, |i| {
            marks.get(snapshot.draws[i].node.0).is_some_and(|m| m.0)
        }) {
            let node = snapshot.draws[draw].node;
            if !found.contains(&node) {
                found.push(node);
            }
        }
        found
    }
    /// World matrix of a node: placement, then every effective local from
    /// the root down.
    fn node_world(&self, node: ad_document::NodeId) -> Option<glam::Mat4> {
        let asset = self.current.as_ref()?;
        let cache = self.pick_cache.as_ref()?;
        let document = asset.document();
        let mut chain = vec![node.0];
        while let Some(Some(parent)) = cache.parents.get(*chain.last()?) {
            if chain.len() > cache.parents.len() {
                return None;
            }
            chain.push(*parent);
        }
        let mut world = document.placement().matrix();
        for n in chain.iter().rev() {
            world *= glam::Mat4::from_cols_array_2d(
                &document
                    .node_edits()
                    .local(document, ad_document::NodeId(*n)),
            );
        }
        world.is_finite().then_some(world)
    }
    /// The edit that applies a world change `delta` to an object:
    /// L' = P⁻¹ · D · P · L with P the parent's world.
    fn object_edit(&self, node: ad_document::NodeId, delta: glam::Mat4) -> Option<EditKind> {
        let asset = self.current.as_ref()?;
        let world = self.node_world(node)?;
        let local = glam::Mat4::from_cols_array_2d(
            &asset.document().node_edits().local(asset.document(), node),
        );
        let parent = world * local.inverse();
        let next = parent.inverse() * delta * world;
        next.is_finite()
            .then(|| EditKind::Node(ad_document::NodeOp::Local(node, next.to_cols_array_2d())))
    }
    /// Bounds the gizmo works on: the object (with its children) or the model.
    fn gizmo_bounds(&mut self) -> Option<ad_document::Bounds> {
        let asset = self.current.as_ref()?;
        let model = asset.snapshot().bounds;
        if self.ui.object_gizmo.is_none() {
            return Some(model);
        }
        let nodes = self.gizmo_nodes();
        self.ensure_pick_cache();
        let cache = self.pick_cache.as_ref()?;
        let draws: Vec<usize> = nodes.iter().flat_map(|n| self.subtree_draws(*n)).collect();
        let (mut lo, mut hi) = (
            glam::Vec3::splat(f32::INFINITY),
            glam::Vec3::splat(f32::NEG_INFINITY),
        );
        for i in draws {
            if let Some((a, b)) = cache.data.bounds.get(i) {
                lo = lo.min(*a);
                hi = hi.max(*b);
            }
        }
        (lo.is_finite() && hi.is_finite()).then(|| ad_document::Bounds {
            min: lo.to_array(),
            max: hi.to_array(),
        })
    }
    /// P7 skeleton overlay: the joints of every skin in the pose on screen,
    /// projected into the viewport, each linked to its nearest joint
    /// ancestor.
    fn skeleton_overlay(
        &self,
        width: u32,
        height: u32,
    ) -> Option<viewer_ui::skeleton_ui::SkeletonOverlay> {
        use viewer_ui::skeleton_ui::{OverlayJoint, SkeletonOverlay};
        let asset = self.current.as_ref()?;
        let document = asset.document();
        let rig = document.rig()?;
        let worlds = document
            .view()
            .node_worlds(
                self.playback.shown_pose(),
                &ad_document::Cancellation::default(),
            )
            .ok()?;
        let nodes = document.nodes();
        let mut parents = vec![None; nodes.len()];
        for (index, node) in nodes.iter().enumerate() {
            for child in &node.children {
                if let Some(slot) = parents.get_mut(child.0) {
                    *slot = Some(index);
                }
            }
        }
        let mut slot_of = vec![None; nodes.len()];
        let mut order = Vec::new();
        for joint in rig.skins.iter().flat_map(|skin| skin.joints.iter()) {
            if joint.0 < nodes.len() && slot_of[joint.0].is_none() {
                slot_of[joint.0] = Some(order.len());
                order.push(*joint);
            }
        }
        let joints = order
            .iter()
            .map(|node| {
                // Nearest ancestor that is a joint (helper nodes in between
                // are skipped); a few hundred steps at most.
                let mut parent = parents[node.0];
                let mut steps = 0;
                while let Some(p) = parent
                    && slot_of[p].is_none()
                    && steps < nodes.len()
                {
                    parent = parents[p];
                    steps += 1;
                }
                let at = worlds[node.0].and_then(|m| {
                    let [x, y, z, _] = m[3];
                    self.camera.project([x, y, z], width, height)
                });
                OverlayJoint {
                    node: *node,
                    name: nodes[node.0].name.clone(),
                    at,
                    parent: parent.and_then(|p| slot_of[p]),
                    animatable: document.can_animate_node(*node),
                }
            })
            .collect();
        Some(SkeletonOverlay {
            document: document.id().0,
            joints,
        })
    }
    /// ANIM-05: the measured root path projected into the viewport, and the
    /// point at the current time; only for the shown clip, in Rigging.
    #[allow(clippy::type_complexity)]
    fn root_path_overlay(
        &self,
        width: u32,
        height: u32,
    ) -> Option<(Vec<Option<[f32; 2]>>, Option<[f32; 2]>)> {
        let state = &self.ui.root_path;
        if self.ui.mode() != viewer_ui::Mode::Animation || !state.show {
            return None;
        }
        let motion = state.motion.as_ref()?;
        let document = self.current.as_ref()?.document();
        let controls = self.playback.controls;
        if motion.document != document.id().0
            || motion.revision != document.revision()
            || controls.clip != Some(motion.clip)
        {
            return None;
        }
        let points = motion
            .points
            .iter()
            .map(|p| self.camera.project(*p, width, height))
            .collect();
        let now = motion
            .at(controls.time)
            .and_then(|p| self.camera.project(p, width, height));
        Some((points, now))
    }
    /// ADR-0083: runs a scan at `level` in the background (Fast is the
    /// report the program already has).
    fn start_scan(&mut self, level: scan::Level) {
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        self.scan_running = Some(level);
        self.scans.request(scan::ScanInput {
            session: asset.session.clone(),
            snapshot: asset.snapshot().clone(),
            level,
        });
        eprintln!("scan_started level={}", level.number());
        self.ui
            .set_status(format!("Сканирование «{}»…", level.label()), false);
    }
    /// ADR-0087 (7.2): checks every clip's motion in the background.
    fn start_motion_check(&mut self) -> bool {
        let Some(asset) = self
            .current
            .as_ref()
            .filter(|a| !a.document().animation_clips().is_empty())
        else {
            self.ui
                .set_status("Проверка движения: у модели нет клипов", true);
            return false;
        };
        let bones = self.ui.bone_map.clone();
        self.motion_running = true;
        self.motions.request(motion_ui::MotionInput {
            session: asset.session.clone(),
            bones,
        });
        eprintln!(
            "motion_started clips={}",
            asset.document().animation_clips().len()
        );
        self.ui.set_status("Проверка движения…", false);
        true
    }
    /// The finished motion check: kept if it is of the shown revision.
    fn advance_motion(&mut self) {
        if self.smoke_motion == 1 && self.current.is_some() {
            self.smoke_motion = 2;
            self.start_motion_check();
        }
        let Some(done) = self.motions.poll() else {
            return;
        };
        if done.ticket != self.motions.ticket() {
            return;
        }
        self.motion_running = false;
        let summary = match done.result {
            Ok(report) => {
                let warnings = report
                    .findings
                    .iter()
                    .filter(|f| f.severity == ad_analysis::motion::Severity::Warning)
                    .count();
                eprintln!(
                    "motion_done clips={} findings={} warnings={warnings} ms={} uncertainty={}",
                    report.clips.len(),
                    report.findings.len(),
                    report.millis,
                    report.uncertainty.len()
                );
                if self.smoke_motion == 2 {
                    self.smoke_motion = 3;
                    eprintln!(
                        "motion_smoke clips={} findings={} height={:.3}",
                        report.clips.len(),
                        report.findings.len(),
                        report.height
                    );
                }
                self.ui.set_status(
                    format!(
                        "Проверка движения: клипов {}, замечаний {warnings}, сведений {} · {} мс",
                        report.clips.len(),
                        report.findings.len() - warnings,
                        report.millis
                    ),
                    false,
                );
                let summary = serde_json::json!({
                    "ok": true,
                    "clips": report.clips.len(),
                    "findings": report.findings.len(),
                    "warnings": warnings,
                    "document": report.document.0,
                    "revision": report.revision,
                    "millis": report.millis as u64,
                });
                self.motion = Some(std::sync::Arc::new(report));
                summary
            }
            Err(error) => {
                eprintln!("motion_failed error={error}");
                self.ui
                    .set_status(format!("Проверка движения не выполнена: {error}"), true);
                serde_json::json!({"ok": false, "reason": error.to_string()})
            }
        };
        if let Some((conn, task)) = self.agent_motion.take()
            && let Some(channel) = self.agent.as_ref()
        {
            let mut params = summary;
            params["task"] = serde_json::json!(task);
            channel.send(conn, ad_agent::rpc::notification("task/finished", params));
        }
    }
    /// ADR-0078: asks where to write the cards of the open model.
    fn choose_card_export(&mut self) {
        let (Some(asset), Some(window)) = (self.current.as_ref(), self.window.as_ref()) else {
            return;
        };
        if self.exporting {
            return;
        }
        match card_export::choose_path(window, &card_export::suggested(asset.document().name())) {
            Ok(Some(path)) => self.start_card_export(path),
            Ok(None) => self.ui.set_status("Экспорт карточек отменён", false),
            Err(error) => native::show_error(&error),
        }
    }
    /// ADR-0078: writes the cards in the background.
    fn start_card_export(&mut self, path: PathBuf) {
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        self.exporting = true;
        self.exports.request(card_export::ExportInput {
            session: asset.session.clone(),
            path,
            run: u64::from(std::process::id()),
        });
        eprintln!("cards_started");
        self.ui.set_status("Экспорт карточек…", false);
    }
    /// ADR-0078: the export's result (and the smoke's start).
    fn advance_card_export(&mut self) {
        if let Some(done) = self.exports.poll()
            && done.ticket == self.exports.ticket()
        {
            self.exporting = false;
            match done.result {
                Ok(exported) => {
                    eprintln!(
                        "cards_done cards={} ms={} jsonl={} text={}",
                        exported.cards,
                        exported.millis,
                        exported.jsonl.display(),
                        exported.text.display()
                    );
                    self.ui.set_status(
                        format!(
                            "Карточек записано: {} · {} и .txt рядом",
                            exported.cards,
                            exported.jsonl.display()
                        ),
                        false,
                    );
                    if self.smoke_cards == 2 {
                        self.smoke_cards = 3;
                        // Then the first finding's picture, the way an open
                        // card back asks for it.
                        self.ui.picture.want = self.current.as_ref().and_then(|a| {
                            a.diagnostics()
                                .as_ref()
                                .ok()
                                .and_then(|r| r.findings.first())
                                .map(scan::FindingKey::of)
                        });
                        self.advance_picture();
                        let lines = std::fs::read_to_string(&exported.jsonl)
                            .map(|t| t.lines().count())
                            .unwrap_or(0);
                        let text = std::fs::metadata(&exported.text).map_or(0, |m| m.len());
                        eprintln!(
                            "cards_smoke cards={} lines={lines} text_bytes={text}",
                            exported.cards
                        );
                        let _ = std::fs::remove_file(&exported.jsonl);
                        let _ = std::fs::remove_file(&exported.text);
                    }
                }
                Err(error) => {
                    eprintln!("cards_failed {}", error.message);
                    self.ui
                        .set_status(format!("Карточки не записаны: {}", error.message), true);
                    if self.smoke_cards == 2 {
                        self.smoke_cards = 4;
                    }
                }
            }
        }
        if self.smoke_cards == 1
            && self.current.as_ref().is_some_and(|a| {
                a.diagnostics()
                    .as_ref()
                    .is_ok_and(|r| r.matches(a.document()))
            })
        {
            self.smoke_cards = 2;
            let path =
                std::env::temp_dir().join(format!("ad-smoke-{}.cards.jsonl", std::process::id()));
            self.start_card_export(path);
        }
        self.ui.exporting = self.exporting;
    }
    /// Plan step 4: the open model's own history for «Параметры», read again
    /// after an edit or a new record.
    fn refresh_model_history(&mut self) {
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        let key = (asset.document().tag(), self.history_appended);
        if self.model_history_for == Some(key) {
            return;
        }
        self.model_history_for = Some(key);
        let name = asset.document().name();
        self.ui.model_history = match self.history.as_ref() {
            None => Err("История ремонта отключена в этом запуске".into()),
            Some(history) => history.load().map(|(records, _)| {
                records
                    .iter()
                    .rev()
                    .filter(|r| r.model == name)
                    .map(model_info::history_line)
                    .collect()
            }),
        };
    }
    /// Plan step 4: writes the picture on the open card back as PNG.
    fn save_picture(&mut self) {
        let (Some(asset), Some(window), Some(picture)) = (
            self.current.as_ref(),
            self.window.as_ref(),
            self.picture_last.as_ref(),
        ) else {
            return;
        };
        if picture.revision != asset.document().revision() {
            self.ui
                .set_status("Снимок устарел: модель изменилась", true);
            return;
        }
        let name = asset.document().name();
        let stem = name
            .strip_suffix(".glb")
            .or_else(|| name.strip_suffix(".GLB"))
            .unwrap_or(name);
        let rule = diagnostic_ui::card_code(picture.key.code);
        let suggested = format!("{stem}-{rule}-AD{}.png", picture.key.mesh.0);
        let path = match card_export::choose_save(
            window,
            &suggested,
            "Снимок PNG (*.png)\0*.png\0\0",
            "Сохранить снимок находки",
            "png",
        ) {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(error) => {
                native::show_error(&error);
                return;
            }
        };
        let written = snapshot::png(&picture.shot)
            .map_err(|e| e.to_string())
            .and_then(|bytes| card_export::write(&path, bytes).map_err(|e| e.message));
        match written {
            Ok(()) => {
                eprintln!("picture_saved {}", path.display());
                self.ui
                    .set_status(format!("Снимок записан: {}", path.display()), false);
            }
            Err(error) => self
                .ui
                .set_status(format!("Снимок не записан: {error}"), true),
        }
    }
    /// Plan step 4: draws the picture an open card back asks for, in the
    /// background, and hands the finished one to the UI.
    fn advance_picture(&mut self) {
        if let Some(done) = self.pictures.poll()
            && done.ticket == self.pictures.ticket()
        {
            match done.result {
                Ok(picture) => {
                    eprintln!(
                        "picture_done width={} height={} model={} highlighted={} ms={}",
                        picture.shot.width,
                        picture.shot.height,
                        picture.shot.model,
                        picture.shot.highlighted,
                        picture.millis
                    );
                    if self.smoke_cards == 3 {
                        self.smoke_cards = 4;
                        eprintln!(
                            "picture_smoke width={} height={} model={} highlighted={}",
                            picture.shot.width,
                            picture.shot.height,
                            picture.shot.model,
                            picture.shot.highlighted
                        );
                    }
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [picture.shot.width as usize, picture.shot.height as usize],
                        &picture.shot.rgba,
                    );
                    let texture = self.ui.context.load_texture(
                        "card_picture",
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    self.ui.picture.shown = Some((picture.key, picture.revision, texture));
                    self.picture_last = Some(picture);
                }
                Err(error) => {
                    eprintln!("picture_failed {}", error.message);
                    if self.smoke_cards == 3 {
                        self.smoke_cards = 4;
                    }
                }
            }
        }
        let Some(key) = self.ui.picture.want else {
            return;
        };
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        let revision = asset.document().revision();
        let color = self.ui.focus_color;
        if self.picture_asked == Some((key, revision, color)) {
            return;
        }
        let finding = match asset.diagnostics() {
            Ok(report) if report.matches(asset.document()) => {
                key.find(report).map(|(_, f)| f.clone())
            }
            _ => None,
        };
        let Some(finding) = finding else {
            return;
        };
        self.picture_asked = Some((key, revision, color));
        self.pictures.request(snapshot::PictureInput {
            session: asset.session.clone(),
            scene: asset.snapshot().clone(),
            finding,
            key,
            color,
        });
    }
    /// ADR-0083: the current model's scan — a finished deeper scan of this
    /// revision, else Fast from its report; a stale running scan is dropped.
    fn advance_scan(&mut self) {
        if let Some(done) = self.scans.poll()
            && done.ticket == self.scans.ticket()
        {
            let level = self.scan_running.take();
            match done.result {
                Ok(scan) => {
                    let fresh = self.current.as_ref().is_some_and(|a| {
                        a.document().id() == scan.document
                            && a.document().revision() == scan.revision
                    });
                    eprintln!(
                        "scan_done level={} cards={} ms={} fresh={fresh}",
                        scan.level.number(),
                        scan.cards.len(),
                        scan.millis
                    );
                    if fresh {
                        self.ui.set_status(
                            format!(
                                "Сканирование «{}» готово: карточек {} · {}",
                                scan.level.label(),
                                scan.cards.len(),
                                scan.took()
                            ),
                            false,
                        );
                        if self.smoke_scan == 2 {
                            self.smoke_scan = 3;
                            let [top, middle, bottom] = scan::ribbons(&scan);
                            eprintln!(
                                "scan_smoke level={} top={} middle={} bottom={} not_run={} check={}",
                                scan.level.number(),
                                top.len(),
                                middle.len(),
                                bottom.len(),
                                scan.cards
                                    .iter()
                                    .filter(|c| c.code == "НЕ ВЫПОЛНЕНО")
                                    .count(),
                                scan.cards
                                    .iter()
                                    .find(|c| c.code == "СВЕРКА")
                                    .map_or("-", |c| c.headline.as_str())
                            );
                        }
                        self.scan = Some(std::sync::Arc::new(scan));
                    }
                }
                Err(error) => {
                    eprintln!("scan_failed level={level:?} {}", error.message);
                    self.ui.set_status(
                        format!("Сканирование не завершено: {}", error.message),
                        true,
                    );
                }
            }
        }
        if self.smoke_scan == 1
            && self.current.as_ref().is_some_and(|a| {
                a.diagnostics()
                    .as_ref()
                    .is_ok_and(|r| r.matches(a.document()))
            })
        {
            self.smoke_scan = 2;
            self.start_scan(scan::Level::Full);
        }
        match self.current.as_ref() {
            Some(asset) => {
                let (id, revision) = (asset.document().id(), asset.document().revision());
                if self
                    .scan
                    .as_ref()
                    .is_none_or(|s| (s.document, s.revision) != (id, revision))
                {
                    self.scan = match asset.diagnostics() {
                        Ok(report) if report.matches(asset.document()) => {
                            Some(std::sync::Arc::new(scan::fast(asset.document(), report)))
                        }
                        _ => None,
                    };
                }
            }
            None => self.scan = None,
        }
        self.ui.scan = self.scan.clone();
        self.ui.scanning = self.scan_running;
        self.ui.motion = self.motion.clone();
        self.ui.motion_running = self.motion_running;
        // ADR-0087: the bone map, once per shown revision.
        let shown = self
            .current
            .as_ref()
            .map(|a| (a.document().id(), a.document().revision()));
        if self.bone_map_key != shown {
            self.bone_map_key = shown;
            self.ui.bone_map = self.current.as_ref().and_then(bone_map_ui::compute);
        }
    }
    /// ADR-0082 (review A): every element of a finding on the model; the
    /// camera only turns to it.
    fn show_finding(&mut self, key: scan::FindingKey) {
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        let finding = match asset.diagnostics() {
            Ok(report) if report.matches(asset.document()) => key.find(report).map(|(_, f)| f),
            _ => None,
        };
        let Some(finding) = finding else {
            self.ui
                .set_status("Анализ обновляется; покажите находку ещё раз", true);
            return;
        };
        let started = Instant::now();
        match finding_focus::build(asset, finding, &ad_document::Cancellation::default()) {
            Ok(focus) => {
                // Owner 13.12: the camera keeps its place and distance; it
                // only turns so the finding faces it.
                if let Some(b) = focus.bounds {
                    self.camera
                        .face(std::array::from_fn(|i| (b.min[i] + b.max[i]) * 0.5));
                }
                eprintln!(
                    "finding_focus code={} mesh={} count={} fetched={} drawn={} instances={} ms={}",
                    &focus.title[..4],
                    focus.mesh.0,
                    focus.count,
                    focus.fetched,
                    focus.drawn,
                    focus.instances,
                    started.elapsed().as_millis()
                );
                self.ui.set_status(
                    format!("На модели: {} · элементов {}", focus.title, focus.count),
                    false,
                );
                self.focus = Some(focus);
            }
            Err(error) => {
                self.focus = None;
                self.ui.set_status(error.message, true);
            }
        }
    }
    /// ADR-0082: the shown finding projected on the viewport (Basic only);
    /// dropped once the model changes.
    fn focus_overlay(&mut self, width: u32, height: u32) {
        if self
            .focus
            .as_ref()
            .is_some_and(|f| self.current.as_ref().is_none_or(|a| !f.matches(a)))
        {
            self.focus = None;
            eprintln!("finding_focus dropped (model changed)");
        }
        self.ui.focus_info = self.focus.as_ref().map(|f| viewer_ui::FocusInfo {
            title: f.title.clone(),
            count: f.count,
            fetched: f.fetched,
            instances: f.instances,
        });
        self.ui.focus_uv = match self.focus.as_ref() {
            Some(f) if self.ui.mode() == viewer_ui::Mode::Basic => {
                let segments = f
                    .segments
                    .iter()
                    .filter_map(|[a, b]| self.camera.project_segment(*a, *b, width, height))
                    .collect();
                let points = f
                    .points
                    .iter()
                    .filter_map(|p| self.camera.project(*p, width, height))
                    .collect();
                Some((segments, points))
            }
            _ => None,
        };
    }
    /// RIG-05: current and suggested joint positions in the viewport (and
    /// whether each is selected), for fresh results in the Rigging tab.
    #[allow(clippy::type_complexity)]
    fn fit_overlay(
        &self,
        width: u32,
        height: u32,
    ) -> Vec<(Option<[f32; 2]>, Option<[f32; 2]>, bool)> {
        let Some(asset) = self.current.as_ref() else {
            return Vec::new();
        };
        if self.ui.mode() != viewer_ui::Mode::Rig || !self.ui.fit.is_current(asset.document()) {
            return Vec::new();
        }
        self.ui
            .fit
            .items
            .iter()
            .map(|item| {
                (
                    self.camera.project(item.fit.current, width, height),
                    self.camera.project(item.fit.suggested, width, height),
                    item.selected,
                )
            })
            .collect()
    }
    /// One frame back or forward (1/30 s) in the chosen clip, paused.
    fn step_frame(&mut self, frames: f32) {
        if self.editing || self.ui.edit.busy.is_some() {
            return;
        }
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        let mut controls = self.playback.controls;
        let Some(duration) = controls
            .clip
            .and_then(|clip| asset.document().animation_clips().get(clip))
            .map(|clip| clip.duration)
        else {
            return;
        };
        controls.playing = false;
        controls.time = ((controls.time * 30.).round() + frames) / 30.;
        controls.time = controls.time.clamp(0., duration);
        self.playback.apply(controls);
        self.ui.playback = controls;
    }
    /// P7 joint gizmo on the key editor's joint: Rigging tab, skeleton
    /// shown, a clip chosen and paused, a joint with TRS channels.
    fn joint_gizmo(&self, width: u32, height: u32) -> Option<joint_gizmo::JointGizmo> {
        if !self.ui.joint_gizmo_on {
            return None;
        }
        let controls = self.playback.controls;
        if self.ui.mode() == viewer_ui::Mode::Rig {
            return self.rest_gizmo(width, height);
        }
        if self.ui.mode() != viewer_ui::Mode::Animation || !self.ui.skeleton_on || controls.playing
        {
            return None;
        }
        let clip = controls.clip?;
        let asset = self.current.as_ref()?;
        let document = asset.document();
        let id = document.id().0;
        let node = self.ui.context.data(|d| {
            d.get_temp::<ad_document::NodeId>(viewer_ui::skeleton_ui::animation_node_id(id))
        })?;
        if !document.can_animate_node(node) {
            return None;
        }
        let time = controls.time;
        let worlds = document
            .view()
            .node_worlds(
                Some((clip, time, None)),
                &ad_document::Cancellation::default(),
            )
            .ok()?;
        let world = glam::Mat4::from_cols_array_2d(&(*worlds.get(node.0)?)?);
        let parent = document
            .nodes()
            .iter()
            .position(|n| n.children.contains(&node))
            .map_or_else(
                || Some(document.placement().matrix()),
                |p| worlds[p].map(|m| glam::Mat4::from_cols_array_2d(&m)),
            )?;
        let rotation = document
            .animation_value(clip, node, ad_document::TrackKind::Rotation, time)
            .ok()?;
        let translation = document
            .animation_value(clip, node, ad_document::TrackKind::Translation, time)
            .ok()?;
        // RIG-02 twist: the bone runs to the first child with a pose (a skin
        // joint first), else from the parent.
        let position = |m: glam::Mat4| m.w_axis.truncate();
        let skin_joint = |n: ad_document::NodeId| {
            document
                .rig()
                .is_some_and(|rig| rig.skins.iter().any(|s| s.joints.contains(&n)))
        };
        let children = &document.nodes()[node.0].children;
        let child = children
            .iter()
            .filter(|c| skin_joint(**c))
            .chain(children.iter())
            .find_map(|c| worlds.get(c.0).copied().flatten());
        let bone = child
            .map(|c| position(glam::Mat4::from_cols_array_2d(&c)) - position(world))
            .or_else(|| Some(position(world) - position(parent)))
            .filter(|b| b.length() > 1e-6);
        let camera = &self.camera;
        joint_gizmo::build(
            id,
            node,
            clip,
            time,
            world,
            parent,
            rotation,
            [translation[0], translation[1], translation[2]],
            self.ui.joint_local_axes,
            joint_gizmo::RADIUS_PX * self.ui.joint_gizmo_size,
            bone,
            glam::Vec3::from_array(camera.view_direction()),
            glam::Vec2::new(width.max(1) as f32, height.max(1) as f32),
            |p| camera.project(p.to_array(), width, height),
        )
    }
    /// ADR-0075 step 2: the Rig mode's gizmo on the selected skin joint at
    /// rest — arrows and planes move its rest position (RIG-03).
    fn rest_gizmo(&self, width: u32, height: u32) -> Option<joint_gizmo::JointGizmo> {
        if !self.ui.skeleton_on {
            return None;
        }
        let asset = self.current.as_ref()?;
        let document = asset.document();
        let id = document.id().0;
        let node = self
            .ui
            .context
            .data(|d| d.get_temp::<ad_document::NodeId>(viewer_ui::skeleton_ui::joint_id(id)))?;
        let rig = document.rig()?;
        if !rig.skins.iter().any(|skin| skin.joints.contains(&node)) {
            return None;
        }
        let rest = document.rest_transform(node)?;
        let worlds = document
            .view()
            .node_worlds(None, &ad_document::Cancellation::default())
            .ok()?;
        let world = glam::Mat4::from_cols_array_2d(&(*worlds.get(node.0)?)?);
        let parent = document
            .nodes()
            .iter()
            .position(|n| n.children.contains(&node))
            .map_or_else(
                || Some(document.placement().matrix()),
                |p| worlds[p].map(|m| glam::Mat4::from_cols_array_2d(&m)),
            )?;
        let camera = &self.camera;
        let mut gizmo = joint_gizmo::build(
            id,
            node,
            0,
            0.,
            world,
            parent,
            rest.rotation,
            rest.translation,
            self.ui.joint_local_axes,
            joint_gizmo::RADIUS_PX * self.ui.joint_gizmo_size,
            None,
            glam::Vec3::from_array(camera.view_direction()),
            glam::Vec2::new(width.max(1) as f32, height.max(1) as f32),
            |p| camera.project(p.to_array(), width, height),
        )?;
        gizmo.rest = true;
        Some(gizmo)
    }
    /// Point lamp frame: model centre and radius (half the box diagonal).
    fn lamp_frame(&self) -> Option<([f32; 3], f32)> {
        let bounds = if self.parked.is_some() {
            self.compare_bounds()?
        } else {
            self.playback
                .reference_snapshot(self.current.as_ref()?)
                .bounds
        };
        let (min, max) = (
            glam::Vec3::from_array(bounds.min),
            glam::Vec3::from_array(bounds.max),
        );
        let radius = ((max - min).length() * 0.5).max(1e-4);
        (min.is_finite() && max.is_finite()).then(|| (((min + max) * 0.5).to_array(), radius))
    }
    /// SkyBox width: the chosen quality within what the GPU accepts.
    fn skybox_width(&self) -> u32 {
        let limit = self
            .renderer
            .as_ref()
            .map_or(u32::MAX, |r| r.max_image_side());
        self.ui.skybox_width.min(limit)
    }
    /// Writes the view settings once a change has settled for a second
    /// (`now`: at exit, at once). A failure is a warning and is not retried
    /// until the next change.
    fn save_view_settings(&mut self, now: bool) {
        let Some(path) = self.view_settings_path.clone() else {
            return;
        };
        let current = self.ui.view_settings();
        if current == self.view_saved {
            self.view_pending = None;
            return;
        }
        let due = match &self.view_pending {
            Some((pending, since)) if *pending == current => {
                now || since.elapsed() >= std::time::Duration::from_secs(1)
            }
            _ => {
                self.view_pending = Some((current.clone(), Instant::now()));
                now
            }
        };
        if !due {
            return;
        }
        match viewer_ui::view_settings::save(&path, &current) {
            Ok(()) => eprintln!("view_settings_saved ok=true"),
            Err(error) => {
                eprintln!("view_settings_saved ok=false");
                self.ui
                    .set_status(format!("Настройки вида не сохранены: {error}"), true);
            }
        }
        self.view_saved = current;
        self.view_pending = None;
    }
    /// Writes changed bindings; a failure is a warning, the change stays.
    fn save_bindings(&mut self) {
        if !std::mem::take(&mut self.ui.bindings_changed) {
            return;
        }
        let Some(path) = self.bindings_path.as_ref() else {
            return;
        };
        match input::save(path, &self.ui.bindings) {
            Ok(()) => eprintln!("bindings_saved ok=true"),
            Err(error) => {
                eprintln!("bindings_saved ok=false");
                self.ui
                    .set_status(format!("Управление не сохранено: {error}"), true);
            }
        }
    }
    /// Smoke: a new binding, a refused conflict and a dispatched chord.
    fn advance_input_smoke(&mut self) {
        if !self.smoke_input || self.input_smoke_done || self.current.is_none() {
            return;
        }
        self.input_smoke_done = true;
        let w = input::Chord::key(KeyCode::KeyW, input::Mods::NONE);
        let added = self
            .ui
            .bindings
            .assign(input::Action::ToggleWireframe, 0, w, false)
            .is_ok();
        self.ui.bindings_changed |= added;
        let floor = self.ui.bindings.slots(input::Action::ToggleFloor)[0];
        let refused =
            floor.map(|chord| self.ui.bindings.assign(input::Action::Fit, 0, chord, false));
        eprintln!(
            "input_conflict refused={} owner={}",
            matches!(refused, Some(Err(_))),
            match refused {
                Some(Err(owner)) => owner.action.key(),
                _ => "-",
            }
        );
        // Press the rebound floor key twice: off, then back on.
        for _ in 0..2 {
            if let Some(chord) = floor
                && let Some(action) = self.ui.bindings.command(chord)
            {
                self.run_command(action);
                eprintln!(
                    "input_dispatch chord={} action={} floor_on={}",
                    chord.name(),
                    action.key(),
                    self.ui.floor.is_some()
                );
            }
        }
        eprintln!(
            "input_assigned toggle_wireframe={}",
            self.ui.bindings.describe(input::Action::ToggleWireframe)
        );
    }
    /// ADR-0071 (R10) smoke: a GPU failure while leaving Compare must give
    /// back the whole Basic file state (receipt, working path, unsaved
    /// status); a GPU failure while clearing must change nothing on the CPU.
    fn clear_fault_smoke(&mut self) -> GpuResult<()> {
        let parked = self
            .parked
            .as_ref()
            .ok_or("Clear fault smoke: Compare closed")?;
        let file = (parked.confirmed.is_some(), parked.working_path.clone());
        let (dirty, basic, models) = (
            self.is_dirty(),
            self.basic_asset().is_some(),
            self.compare.count(),
        );
        let renderer = self.renderer.as_mut().ok_or("No renderer")?;
        renderer.inject_scene_fault(Some(SceneFault::Wait));
        let failed = self.leave_compare().is_err();
        let ok = failed
            && self.parked.is_none()
            && self.current.is_some() == basic
            && (self.confirmed.is_some(), self.working_path.clone()) == file
            && self.is_dirty() == dirty;
        eprintln!("clear_fault_smoke leave failed={failed} ok={ok} dirty={dirty}");
        if !ok {
            return Err("Clear fault smoke: leaving Compare lost the Basic file state".into());
        }
        let renderer = self.renderer.as_mut().ok_or("No renderer")?;
        renderer.inject_scene_fault(Some(SceneFault::Wait));
        let failed = self.clear_scene().is_err();
        let ok = failed
            && self.compare.count() == models
            && self.current.is_some() == basic
            && (self.confirmed.is_some(), self.working_path.clone()) == file;
        eprintln!("clear_fault_smoke clear failed={failed} ok={ok}");
        if !ok {
            return Err("Clear fault smoke: a failed clear changed the CPU state".into());
        }
        Ok(())
    }
    /// Owner 2026-12-01 smoke: after the Compare smoke, open Compare again
    /// and clear the scene as the dialog does; nothing may stay on the GPU.
    fn advance_clear_smoke(&mut self) -> GpuResult<()> {
        match self.smoke_clear {
            Some(0) if self.compare_smoke == Some(9) && !self.importing => {
                self.compare_toggle = true;
                self.smoke_clear = Some(1);
            }
            Some(1) if self.parked.is_some() && !self.compare.is_loading() => {
                // ADR-0071 (R10): the fault needs a Compare scene on the GPU
                // (only the Basic model is left here): drop one model in.
                if self.smoke_clear_fault
                    && self
                        .renderer
                        .as_ref()
                        .is_some_and(|r| r.extra_scenes() == 0)
                {
                    if self.pending_drops.is_empty()
                        && let Some(path) = self.smoke_compare.first()
                    {
                        self.pending_drops.push(path.clone());
                    }
                    return Ok(());
                }
                eprintln!(
                    "clear_smoke before models={} basic={}",
                    self.compare.count(),
                    self.basic_asset().is_some()
                );
                // ADR-0071 (R12): Esc in the open question closes only it.
                let mode = self.ui.window_mode;
                self.ui.confirm_clear = true;
                self.ui.window_mode = viewer_ui::WindowMode::Fullscreen;
                self.run_command(input::Action::Cancel);
                let esc = !self.ui.confirm_clear
                    && self.ui.window_mode == viewer_ui::WindowMode::Fullscreen
                    && self.parked.is_some();
                self.ui.window_mode = mode;
                eprintln!("clear_smoke esc ok={esc}");
                if !esc {
                    return Err("Clear smoke: Esc in the question did more than close it".into());
                }
                if self.smoke_clear_fault {
                    self.clear_fault_smoke()?;
                }
                // What «Очистить» in the dialog sends.
                self.pending_guard = Some(AfterSave::Clear);
                self.smoke_clear = Some(2);
            }
            Some(2) if self.pending_guard.is_none() => {
                let extras = self.renderer.as_ref().map_or(0, Renderer::extra_scenes);
                let scene = self.renderer.as_ref().and_then(Renderer::scene_tag);
                let ok = self.current.is_none()
                    && self.parked.is_none()
                    && self.compare.count() == 0
                    && extras == 0
                    && scene.is_none()
                    && !self.is_dirty();
                eprintln!(
                    "clear_smoke ok={ok} models={} extra_scenes={extras} scene={scene:?}",
                    self.compare.count()
                );
                if !ok {
                    return Err("Clear smoke: a model stayed in the scene".into());
                }
                self.smoke_clear = Some(3);
            }
            _ => {}
        }
        Ok(())
    }
    /// ADR-0070 smoke: with the clip playing, a slider at weight 1 lifts
    /// the fixture's third vertex to 2 over the clip's weight; released, the
    /// clip's pose comes back.
    /// ADR-0075 smoke (see `smoke_modes`).
    fn advance_modes_smoke(&mut self) -> GpuResult<()> {
        if !self.smoke_modes
            || self.parked.is_some()
            || self.modes_smoke == Some(4)
            || self.editing
            || self.renderer.as_ref().is_none_or(|r| r.mesh_frames < 10)
        {
            return Ok(());
        }
        let Some(asset) = self.current.as_ref() else {
            return Ok(());
        };
        if asset.document().animation_clips().is_empty() {
            return Err("Mode smoke needs a model with clips".into());
        }
        let posed = self.playback.shown_pose().is_some();
        let clip = self.playback.controls.clip;
        match self.modes_smoke {
            None => {
                self.set_mode(viewer_ui::Mode::Animation);
                if !self.playback.controls.playing {
                    self.toggle_playback();
                }
                self.modes_smoke = Some(0);
            }
            Some(0) if posed => {
                eprintln!("modes_smoke animation posed=true clip={clip:?}");
                self.set_mode(viewer_ui::Mode::Rig);
                self.modes_smoke = Some(1);
            }
            Some(1) if !posed && self.playback.is_idle() => {
                eprintln!(
                    "modes_smoke rig rest=true clip_kept={} playing={}",
                    clip.is_some(),
                    self.playback.controls.playing
                );
                self.set_mode(viewer_ui::Mode::Basic);
                self.modes_smoke = Some(2);
            }
            Some(2) if !posed => {
                eprintln!("modes_smoke basic rest=true clip_kept={}", clip.is_some());
                self.set_mode(viewer_ui::Mode::Animation);
                self.toggle_playback();
                self.modes_smoke = Some(3);
            }
            Some(3) if posed => {
                eprintln!("modes_smoke animation_again posed=true clip={clip:?}");
                self.modes_smoke = Some(4);
            }
            _ => {}
        }
        Ok(())
    }
    /// Window pixels of a node's draws (their middle) as shown now.
    fn shown_node_px(&mut self, name: &str) -> Option<(f64, f64)> {
        let node = self
            .current
            .as_ref()?
            .document()
            .nodes()
            .iter()
            .position(|n| n.name == name)
            .map(ad_document::NodeId)?;
        self.ensure_pick_cache();
        let moved = self.shown_moves();
        let draws = self.subtree_draws(node);
        let cache = self.pick_cache.as_ref()?;
        let (lo, hi) = *cache.data.bounds.get(*draws.first()?)?;
        let mut centre = (lo + hi) * 0.5;
        if let Some(m) = moved
            .as_ref()
            .and_then(|m| m.get(node.0).copied().flatten())
        {
            centre = m.transform_point3(centre);
        }
        let (w, h) = self.last_view;
        let uv = self.camera.project(centre.to_array(), w, h)?;
        let [x, y] = self.ui.uv_px(uv);
        Some((x, y))
    }
    fn pose_node(&self) -> Option<ad_document::NodeId> {
        let id = self.current.as_ref()?.document().id().0;
        self.ui.context.data(|d| {
            d.get_temp::<ad_document::NodeId>(viewer_ui::skeleton_ui::animation_node_id(id))
        })
    }
    fn node_named(&self, node: Option<ad_document::NodeId>) -> String {
        node.and_then(|n| {
            Some(
                self.current
                    .as_ref()?
                    .document()
                    .nodes()
                    .get(n.0)?
                    .name
                    .clone(),
            )
        })
        .unwrap_or_else(|| "-".into())
    }
    /// --smoke-pose on Deforming_Objects.glb (a skinned mesh and keyed
    /// rigid parts «Spinner» and «Blink»).
    fn advance_pose_smoke(&mut self) -> GpuResult<()> {
        if !self.smoke_pose
            || self.parked.is_some()
            || self.pose_smoke.is_some_and(|s| s.0 == 4)
            || self.editing
            || self.renderer.as_ref().is_none_or(|r| r.mesh_frames < 10)
            || self.current.is_none()
            || self.last_view.0 == 0
        {
            return Ok(());
        }
        let frames = self.renderer.as_ref().map_or(0, |r| r.mesh_frames);
        let posed = self.playback.shown_pose().is_some() && self.playback.is_idle();
        let (stage, since) = self.pose_smoke.unwrap_or((0, frames));
        let waited = frames >= since + 5;
        let (w, h) = self.last_view;
        match self.pose_smoke {
            None => {
                self.set_mode(viewer_ui::Mode::Animation);
                if self.playback.controls.clip.is_none() {
                    self.toggle_playback();
                }
                self.pose_smoke = Some((0, frames));
            }
            Some((0, _)) if waited && self.playback.controls.playing => {
                self.toggle_playback();
                self.pose_smoke = Some((0, frames));
            }
            Some((0, _)) if waited && posed => {
                let Some((x, y)) = self.shown_node_px("Spinner") else {
                    return Err("Pose smoke: Spinner not on screen".into());
                };
                self.pose_click(x, y);
                let spinner = self.pose_node();
                let gizmo = self.joint_gizmo(w, h).is_some();
                eprintln!(
                    "pose_smoke first={} gizmo={gizmo}",
                    self.node_named(spinner)
                );
                self.set_mode(viewer_ui::Mode::Basic);
                self.set_mode(viewer_ui::Mode::Animation);
                self.pose_smoke = Some((1, frames));
            }
            Some((1, _)) if waited && posed => {
                let Some((x, y)) = self.shown_node_px("Blink") else {
                    return Err("Pose smoke: Blink not on screen".into());
                };
                self.pose_click(x, y);
                let after = self.node_named(self.pose_node());
                // Two clicks on empty space (a viewport corner) clear it.
                let [cx, cy] = self.ui.uv_px([0.02, 0.97]);
                self.pose_click(cx, cy);
                self.pose_click(cx, cy);
                let cleared = self.pose_node().is_none() && self.joint_gizmo(w, h).is_none();
                eprintln!("pose_smoke after_modes={after} cleared={cleared}");
                self.pose_smoke = Some((2, frames));
            }
            Some((2, _)) if waited => {
                // The key editor ran meanwhile and did not choose a node.
                let stays = self.pose_node().is_none();
                let skinned = self.shown_node_px("Skinned");
                if let Some((x, y)) = skinned {
                    self.pose_click(x, y);
                }
                let joint = self.node_named(self.pose_node());
                let shown = self.joint_gizmo(w, h).is_some();
                self.run_command(input::Action::ToggleModelGizmo);
                let hidden = self.joint_gizmo(w, h).is_none() && !self.ui.joint_gizmo_on;
                self.run_command(input::Action::ToggleModelGizmo);
                eprintln!(
                    "pose_smoke stays_cleared={stays} skinned_joint={joint} gizmo_shown={shown} key_hides={hidden}"
                );
                self.pose_smoke = Some((3, frames));
            }
            Some((3, _)) => {
                let _ = stage;
                self.pose_smoke = Some((4, frames));
            }
            _ => {}
        }
        Ok(())
    }
    fn advance_morph_smoke(&mut self) -> GpuResult<()> {
        if !self.smoke_morph
            || self.parked.is_some()
            || self.morph_smoke == Some(2)
            || self.renderer.as_ref().is_none_or(|r| r.mesh_frames < 10)
        {
            return Ok(());
        }
        let Some(asset) = self.current.as_ref() else {
            return Ok(());
        };
        if asset.document().morphs().is_none() || !self.playback.controls.playing {
            return Ok(());
        }
        let lifted = asset.snapshot().positions.get(2).map(|p| p[1]);
        match self.morph_smoke {
            None => {
                let mut preview = ad_document::MorphPreview::default();
                preview.set(0, 0, Some(1.));
                self.playback.set_morph(Some(preview));
                self.morph_smoke = Some(0);
            }
            Some(0) if self.playback.morph_shown() => {
                if lifted != Some(2.) {
                    return Err(format!("Morph slider: vertex at {lifted:?}, expected 2").into());
                }
                eprintln!("morph_preview_smoke lifted=2 ok=true");
                self.playback.set_morph(None);
                self.morph_smoke = Some(1);
            }
            Some(1) if self.playback.morph_shown() => {
                eprintln!(
                    "morph_preview_smoke released lifted={:.3} ok=true",
                    lifted.unwrap_or(f32::NAN)
                );
                self.morph_smoke = Some(2);
            }
            _ => {}
        }
        Ok(())
    }
    /// ADR-0066 smoke: the opened model autoplays a clip that the GPU can
    /// skin (no morph targets), and its first GPU frame is not checked yet.
    fn gpu_skin_expected(&self) -> bool {
        // ADR-0075: clips play only in the Animation mode.
        !self.gpu_skin_checked
            && self.ui.autoplay
            && self.ui.mode() == viewer_ui::Mode::Animation
            && self.renderer.as_ref().is_some_and(Renderer::gpu_skinning)
            && self.current.as_ref().is_some_and(|asset| {
                let document = asset.document();
                !document.animation_clips().is_empty() && document.morphs().is_none()
            })
    }
    /// ADR-0041: gizmo drags update the preview; release or reset requests
    /// one placement edit.
    fn model_gizmo_actions(&mut self, actions: &viewer_ui::Actions, width: u32, height: u32) {
        let Some(bounds) = self.gizmo_bounds() else {
            return;
        };
        let Some(asset) = self.current.as_ref() else {
            return;
        };
        // An object scales freely within the same limits as the model.
        let current = if self.ui.object_gizmo.is_some() {
            ad_document::Placement::IDENTITY
        } else {
            asset.document().placement()
        };
        // Owner 2026-12-16: the wheel over the centre square and the
        // «Размер» slider size what the gizmo works on; the wheel's change
        // is published once it rests.
        let wheel_done = actions.scale_wheel.is_none()
            && self.scale_wheel_until.is_some_and(|t| Instant::now() >= t);
        if !self.model_pending {
            let delta =
                (actions.scale_wheel.is_some() || actions.scale_preview.is_some()).then(|| {
                    self.model_preview
                        .get_or_insert_with(|| model_gizmo::Delta::new(model_gizmo::pivot(bounds)))
                });
            if let Some(delta) = delta {
                if let Some(steps) = actions.scale_wheel {
                    model_gizmo::wheel_scale(delta, current, steps);
                    self.scale_wheel_until = Some(Instant::now() + SCALE_WHEEL_REST);
                }
                if let Some(factor) = actions.scale_preview {
                    model_gizmo::set_scale(delta, current, factor);
                }
            }
        }
        if wheel_done {
            self.scale_wheel_until = None;
        }
        let drag_end = actions.model_drag_end || wheel_done;
        if let Some((handle, [nx, ny])) = actions.model_drag
            && !self.model_pending
        {
            let delta = self
                .model_preview
                .get_or_insert_with(|| model_gizmo::Delta::new(model_gizmo::pivot(bounds)));
            let drag = [nx * width as f32, ny * height as f32];
            match handle {
                // Knobs turn through `model_ring_drag` (by angle).
                model_gizmo::Handle::Rotate(_) => {}
                model_gizmo::Handle::Plane(plane) => {
                    if let Some(g) = model_gizmo::screen(
                        &self.camera,
                        bounds,
                        None,
                        None,
                        width,
                        height,
                        self.ui.gizmo_size,
                    ) {
                        let [u, v] = gizmo_paint::PLANES[plane.min(2)];
                        let axis_px = |axis: usize| {
                            g.ends[axis].map(|end| {
                                [
                                    (end[0] - g.pivot[0]) * width as f32,
                                    (end[1] - g.pivot[1]) * height as f32,
                                ]
                            })
                        };
                        if let (Some(u_px), Some(v_px)) = (axis_px(u), axis_px(v)) {
                            let len = model_gizmo::handle_length(bounds, self.ui.gizmo_size);
                            model_gizmo::drag_plane(delta, plane, len, drag, u_px, v_px);
                        }
                    }
                }
                model_gizmo::Handle::Axis(axis) => {
                    if let Some(g) = model_gizmo::screen(
                        &self.camera,
                        bounds,
                        None,
                        None,
                        width,
                        height,
                        self.ui.gizmo_size,
                    ) && let Some(end) = g.ends[axis]
                    {
                        let axis_px = [
                            (end[0] - g.pivot[0]) * width as f32,
                            (end[1] - g.pivot[1]) * height as f32,
                        ];
                        let len = model_gizmo::handle_length(bounds, self.ui.gizmo_size);
                        model_gizmo::drag_axis(delta, axis, len, drag, axis_px);
                    }
                }
                model_gizmo::Handle::Scale => model_gizmo::drag_scale(delta, current, drag[1]),
            }
        }
        // A ring or knob drag: the pointer's angle step around the centre.
        if let Some((axis, step)) = actions.model_ring_drag
            && !self.model_pending
        {
            self.model_turning = Some(axis);
            let delta = self
                .model_preview
                .get_or_insert_with(|| model_gizmo::Delta::new(model_gizmo::pivot(bounds)));
            let origin = delta
                .matrix()
                .transform_point3(glam::Vec3::from_array(delta.pivot));
            let eye = glam::Vec3::from_array(self.camera.eye(width, height)) - origin;
            let axis_vector = [glam::Vec3::X, glam::Vec3::Y, glam::Vec3::Z][axis.min(2)];
            model_gizmo::drag_ring(delta, axis, step, axis_vector.dot(eye.normalize_or_zero()));
        }
        if drag_end {
            self.model_turning = None;
        }
        if drag_end && !self.model_pending && self.ui.object_gizmo.is_some() {
            // ADR-0048: the object gizmo edits the selected nodes (one edit
            // for the whole group), not the placement.
            if let Some(delta) = self.model_preview.filter(|d| !d.is_noop()) {
                let ops: Option<Vec<_>> = self
                    .gizmo_nodes()
                    .into_iter()
                    .map(|node| match self.object_edit(node, delta.matrix())? {
                        EditKind::Node(op) => Some(op),
                        _ => None,
                    })
                    .collect();
                let kind = ops.filter(|ops| !ops.is_empty()).map(|mut ops| {
                    EditKind::Node(if ops.len() == 1 {
                        ops.remove(0)
                    } else {
                        ad_document::NodeOp::Many(ops.into())
                    })
                });
                match kind {
                    Some(kind) if self.request_edit(kind.clone()) => self.model_pending = true,
                    _ => {
                        self.model_preview = None;
                        self.ui
                            .set_status("Объект сейчас нельзя изменить: идёт другая работа", true);
                    }
                }
            } else {
                self.model_preview = None;
            }
        } else if drag_end && !self.model_pending {
            match self.model_preview {
                Some(delta) if !delta.is_noop() => {
                    let placement = delta.placement(current);
                    if placement.valid() && self.request_edit(EditKind::Place(placement)) {
                        self.model_pending = true;
                    } else {
                        self.model_preview = None;
                        self.ui.set_status(
                            "Модель сейчас нельзя переместить: идёт другая работа",
                            true,
                        );
                    }
                }
                _ => self.model_preview = None,
            }
        }
        // Numeric fields: preview while editing, one edit on release.
        if let Some(target) = actions.place_preview
            && !self.model_pending
        {
            self.model_preview = Some(model_gizmo::between(current, target));
        }
        if let Some(target) = actions.place
            && !self.model_pending
        {
            if target == current || !target.valid() {
                self.model_preview = None;
            } else if self.request_edit(EditKind::Place(target)) {
                self.model_pending = true;
                self.model_preview = Some(model_gizmo::between(current, target));
            } else {
                self.model_preview = None;
                self.ui
                    .set_status("Положение не изменено: идёт другая работа", true);
            }
        }
        if actions.model_reset
            && !current.is_identity()
            && !self.model_pending
            && !self.request_edit(EditKind::Place(ad_document::Placement::IDENTITY))
        {
            self.ui
                .set_status("Положение не сброшено: идёт другая работа", true);
        }
    }

    fn cancel_import(&mut self) {
        self.imports.cancel();
        self.importing = false;
        self.ui.set_status("Загрузка отменена", false);
        self.title();
    }

    fn redraw(&mut self) -> GpuResult<()> {
        let Some(window) = self.window.clone() else {
            return Ok(());
        };
        if self.renderer.as_ref().is_none_or(|r| !r.drawable()) {
            return Ok(());
        }
        self.refresh_edit_ui();
        self.ui.playback = self.playback.controls;
        self.ui.morph_preview = self.playback.morph().cloned();
        self.ui.can_clear = (self.current.is_some()
            || self.parked.as_ref().is_some_and(|p| p.current.is_some())
            || self.compare.count() > 0)
            && !self.clear_blocked();
        if self.current.is_some()
            && let Some(view) = self.initial_view.take()
        {
            self.camera.set_view(view);
            eprintln!("camera_view view={view:?} ortho={}", self.camera.is_ortho());
        }
        if self.smoke_work_tree && self.current.is_some() {
            self.smoke_work_tree = false;
            self.ui.tree.hidden.insert(1);
            self.ui.tree.tints.insert(2, [235, 64, 64]);
            self.ui.tree.rev += 1;
            eprintln!("work_tree_smoke hidden=1 tinted=2");
        }
        if self.smoke_view_change && self.current.is_some() {
            self.smoke_view_change = false;
            self.ui.show_axes = !self.ui.show_axes;
            eprintln!("view_settings_changed axes={}", self.ui.show_axes);
        }
        self.save_view_settings(false);
        self.track_frozen_selection();
        if self.smoke_freeze
            && self.current.is_some()
            && self.ui.scene_size()[0] > 0.
            && self.last_view.0 > 0
        {
            self.smoke_freeze = false;
            self.freeze_smoke();
        }
        // ADR-0040 lamp gizmo: lamp 1.25 model radii from the centre.
        let (view_w, view_h) = self.last_view;
        self.ui.skeleton = if self.ui.skeleton_on {
            self.skeleton_overlay(view_w, view_h)
        } else {
            None
        };
        self.ui.joint_gizmo = self.joint_gizmo(view_w, view_h);
        self.ui.root_path_uv = self.root_path_overlay(view_w, view_h);
        self.ui.fit_uv = self.fit_overlay(view_w, view_h);
        if self.smoke_focus == 1
            && self.current.as_ref().is_some_and(|a| {
                a.diagnostics()
                    .as_ref()
                    .is_ok_and(|r| r.matches(a.document()) && !r.findings.is_empty())
            })
        {
            self.smoke_focus = 2;
            let first = self.current.as_ref().and_then(|a| {
                a.diagnostics()
                    .as_ref()
                    .ok()
                    .and_then(|r| r.findings.first())
                    .map(scan::FindingKey::of)
            });
            if let Some(key) = first {
                self.show_finding(key);
            }
        }
        self.focus_overlay(view_w, view_h);
        if self.smoke_focus == 2 {
            self.smoke_focus = 3;
            let (segments, points) = self
                .ui
                .focus_uv
                .as_ref()
                .map_or((0, 0), |(s, p)| (s.len(), p.len()));
            let on_screen = self.ui.focus_uv.as_ref().is_some_and(|(s, p)| {
                let inside =
                    |q: &[f32; 2]| (0.0..=1.0).contains(&q[0]) && (0.0..=1.0).contains(&q[1]);
                s.iter().any(|(a, b)| inside(a) || inside(b)) || p.iter().any(inside)
            });
            eprintln!("focus_smoke segments={segments} points={points} on_screen={on_screen}");
        }
        // ADR-0041 model gizmo at the (previewed) bottom centre.
        // The gizmo follows the selection (owner 2026-11-25): objects
        // selected -> object gizmo on them; nothing selected -> the model.
        // It does not jump while a gizmo drag or its edit is running.
        // A preview with no drag, no numeric field and no edit behind it is
        // stale (a drag whose end never arrived): drop it.
        if self.model_preview.is_some()
            && !self.model_pending
            && !self.ui.gizmo_dragging
            && !self.ui.editing_placement()
            && self.scale_wheel_until.is_none()
            && self.ui.scale_draft.is_none()
        {
            self.model_preview = None;
            self.model_turning = None;
        }
        if self.model_preview.is_none() && !self.model_pending {
            self.ui.object_gizmo = self.ui.tree.selected.filter(|n| {
                self.current
                    .as_ref()
                    .is_some_and(|a| n.0 < a.document().nodes().len())
            });
        }
        let gizmo_bounds = self.gizmo_bounds();
        self.ui.model_gizmo = gizmo_bounds.and_then(|bounds| {
            model_gizmo::screen(
                &self.camera,
                bounds,
                self.model_preview.as_ref(),
                self.model_turning,
                view_w,
                view_h,
                self.ui.gizmo_size,
            )
        });
        if self.parked.is_some() {
            self.ui.model_gizmo = if self.in_free() {
                self.free_base().and_then(|(bounds, _)| {
                    model_gizmo::screen(
                        &self.camera,
                        bounds,
                        self.free_preview.as_ref(),
                        self.free_turning,
                        view_w,
                        view_h,
                        self.ui.gizmo_size,
                    )
                    .map(compare::free_handles)
                })
            } else {
                None
            };
        }
        self.ui.helper_overlay = self
            .current
            .as_ref()
            .filter(|_| self.parked.is_none())
            .and_then(|asset| {
                (self.ui.show_axes || self.ui.show_bounds).then(|| {
                    helpers::build(
                        &self.camera,
                        asset.snapshot().bounds,
                        self.ui.show_axes,
                        self.ui.show_bounds,
                        view_w,
                        view_h,
                    )
                })
            });
        self.ui.placement = self
            .current
            .as_ref()
            .map_or(ad_document::Placement::IDENTITY, |a| {
                a.document().placement()
            });
        // Point lamp around the model centre at its distance (model radii).
        let lamp_frame = self.lamp_frame();
        self.ui.lamp_gizmo = lamp_frame.and_then(|(centre, radius)| {
            let camera = &self.camera;
            let distance = self.ui.lighting.distance;
            let point = |d: [f32; 3], k: f32| {
                (glam::Vec3::from_array(centre) + glam::Vec3::from_array(d) * radius * k).to_array()
            };
            let mut guides = lamp::guides(self.ui.lighting.direction, |d| {
                camera.project(point(d, distance), view_w, view_h)
            });
            let here =
                camera.project(point(self.ui.lighting.direction, distance), view_w, view_h)?;
            guides.distance = camera
                .project(
                    point(self.ui.lighting.direction, distance + 0.1),
                    view_w,
                    view_h,
                )
                .map(|p| [(p[0] - here[0]) / 0.1, (p[1] - here[1]) / 0.1]);
            Some(viewer_ui::LampGizmo {
                lamp: here,
                center: camera.project(centre, view_w, view_h)?,
                guides: Some(std::sync::Arc::new(guides)),
            })
        });
        let started = Instant::now();
        self.ui.compare = self.parked.is_some().then(|| self.compare_view());
        if let Some(m) = self.measure.as_mut() {
            m.view_ms.push(started.elapsed().as_secs_f32() * 1000.);
        }
        let (mut frame, mut actions) =
            self.ui
                .frame(&window, self.current.as_ref(), self.importing);
        if actions.cancel {
            self.cancel_import();
        }
        if actions.fit && self.parked.is_some() {
            self.compare_fit = true;
        } else if actions.fit
            && let Some(asset) = &self.current
        {
            self.camera.fit(asset.snapshot().bounds);
        }
        {
            let (width, height) = frame.scene.map_or((1, 1), |r| (r.width, r.height));
            if self.in_free() {
                self.free_gizmo_actions(&actions, width, height);
            } else {
                self.model_gizmo_actions(&actions, width, height);
            }
        }
        self.update_hover();
        let outline = self.outline_settings();
        // ADR-0048: an object gizmo or a left-button drag previews only the
        // object's draws; the model gizmo previews the whole model.
        // A gizmo drag previews the whole selection; a left drag or a grab
        // previews every dragged object.
        let gizmo_nodes = self.gizmo_nodes();
        let object_preview = if let (Some(_), Some(delta)) =
            (self.ui.object_gizmo, self.model_preview)
        {
            Some((delta.matrix(), gizmo_nodes))
        } else {
            self.object_drag
                .as_ref()
                .filter(|d| d.active)
                .map(|d| (glam::Mat4::from_translation(d.offset), d.nodes.clone()))
        }
        .map(|(m, nodes)| {
            let mut draws: Vec<usize> = nodes.iter().flat_map(|n| self.subtree_draws(*n)).collect();
            draws.sort_unstable();
            draws.dedup();
            (m.to_cols_array_2d(), draws)
        });
        // ADR-0068 «Вьюпорты»: one viewport per model (none otherwise).
        let compare_viewports = self.compare_viewports(frame.scene);
        let viewports_on = !compare_viewports.is_empty();
        // ADR-0068: in Compare the floor and the shadow cover every model.
        let compare_bounds = if self.parked.is_some() {
            self.compare_bounds()
        } else {
            None
        };
        // The far plane reaches every model and the floor, also when the
        // camera is focused on one of them (owner 2026-11-29: the cut line).
        // Owner 13.12 («невидимая стена»): in Basic too — after the camera
        // framed a small part (a finding, an object) the far plane followed
        // that part and cut the rest of the model, its floor and shadows.
        let scene_bounds = compare_bounds.or_else(|| {
            self.current
                .as_ref()
                .filter(|_| self.parked.is_none())
                .map(|asset| asset.snapshot().bounds)
        });
        self.camera
            .reach_bounds(scene_bounds.filter(|_| !viewports_on));
        let renderer = self.renderer.as_mut().expect("Drawable renderer checked");
        renderer.set_outline(outline);
        let (width, height) = frame.scene.map_or((1, 1), |r| (r.width, r.height));
        self.last_view = (width, height);
        if let (Some([dx, dy]), Some((centre, radius))) = (actions.lamp_drag, lamp_frame) {
            let camera = &self.camera;
            let distance = self.ui.lighting.distance;
            self.ui.lighting.direction = lamp::drag(self.ui.lighting.direction, dx, dy, |d| {
                camera.project(
                    (glam::Vec3::from_array(centre)
                        + glam::Vec3::from_array(d) * radius * distance)
                        .to_array(),
                    width,
                    height,
                )
            });
        }
        if let Some(step) = actions.lamp_distance {
            let range = ad_render_vulkan::lighting::LAMP_DISTANCES;
            self.ui.lighting.distance =
                (self.ui.lighting.distance + step).clamp(*range.start(), *range.end());
        }
        if let Some([turn_azimuth, turn_elevation]) = actions.lamp_turn {
            let (azimuth, elevation) = lamp::angles(self.ui.lighting.direction);
            self.ui.lighting.direction =
                lamp::from_angles(azimuth + turn_azimuth, elevation + turn_elevation);
        }
        if actions.lamp_from_camera {
            self.ui.lighting.direction = self.camera.view_direction();
        }
        let floor_grid = self.ui.floor.and_then(|theme| {
            compare_bounds
                .or_else(|| {
                    // ADR-0041: the floor stays at the imported model's bottom,
                    // so a moved or turned model is seen moving against it.
                    self.current
                        .as_ref()
                        .map(|asset| self.playback.reference_snapshot(asset).source_bounds)
                })
                .and_then(|bounds| {
                    ad_render_vulkan::grid::grid_for_bounds(bounds.min, bounds.max)
                        .map(|grid| ad_render_vulkan::grid::GridSettings { theme, ..grid })
                })
        });
        renderer.set_grid(floor_grid);
        // ADR-0044: lamp shadow fitted to the model and its shadow on the floor.
        // Point lamp: a perspective shadow from the lamp itself.
        let lamp_position = lamp_frame
            .filter(|_| self.ui.shadows)
            .map(|(centre, radius)| {
                (glam::Vec3::from_array(centre)
                    + glam::Vec3::from_array(self.ui.lighting.direction)
                        * radius
                        * self.ui.lighting.distance)
                    .to_array()
            });
        // ADR-0084 «Вьюпорты»: the same lamp, but each model's shadow is
        // fitted to that model and its floor alone (its own tile of the map).
        let tile_side = ad_render_vulkan::shadow::tile_side(compare_viewports.len());
        renderer.set_compare_viewports(
            compare_viewports
                .into_iter()
                .map(
                    |(viewport, bounds)| ad_render_vulkan::renderer::CompareViewport {
                        shadow: lamp_position.and_then(|lamp| {
                            let (matrix, texel) = lamp::point_shadow_matrix(
                                lamp,
                                bounds,
                                viewport.grid.map(|g| g.floor_y),
                                tile_side,
                            )?;
                            Some(ad_render_vulkan::shadow::ViewportShadow {
                                light_view_projection: matrix.to_cols_array_2d(),
                                normal_offset: texel * 1.5,
                            })
                        }),
                        ..viewport
                    },
                )
                .collect(),
        );
        renderer.set_shadow(
            self.current
                .as_ref()
                .zip(lamp_position)
                .and_then(|(asset, lamp)| {
                    lamp::point_shadow_matrix(
                        lamp,
                        compare_bounds.unwrap_or(asset.snapshot().bounds),
                        floor_grid.map(|g| g.floor_y),
                        ad_render_vulkan::shadow::SIZE,
                    )
                })
                .map(|(matrix, texel)| ad_render_vulkan::shadow::ShadowSettings {
                    light_view_projection: matrix.to_cols_array_2d(),
                    strength: self.ui.shadow_strength,
                    bias: 0.0005,
                    normal_offset: texel * 1.5,
                }),
        );
        renderer.set_lamp_position(lamp_frame.map(|(centre, radius)| {
            (
                (glam::Vec3::from_array(centre)
                    + glam::Vec3::from_array(self.ui.lighting.direction)
                        * radius
                        * self.ui.lighting.distance)
                    .to_array(),
                radius * ad_render_vulkan::lighting::DEFAULT_LAMP_DISTANCE,
            )
        }));
        let view_projection = self.camera.matrix(width, height);
        // ADR-0040 environment: sky only, lamps/exposure stay as they are.
        renderer.set_sky(Some(ad_render_vulkan::sky::SkySettings {
            inverse_view_projection: glam::Mat4::from_cols_array_2d(&view_projection)
                .inverse()
                .to_cols_array_2d(),
            environment: self.ui.environment,
            panorama: self.ui.skybox_on.then(|| self.ui.skybox_yaw.to_radians()),
        }));
        let panorama_light = self.ui.skybox_light.filter(|_| self.ui.skybox_on);
        renderer.set_environment_light(self.ui.environment_light.then(|| {
            ad_render_vulkan::sky::EnvironmentLight {
                colors: panorama_light.unwrap_or_else(|| self.ui.environment.light_colors()),
                strength: self.ui.environment_strength,
            }
        }));
        renderer.set_camera(view_projection, self.camera.eye(width, height))?;
        let lamp_direction = self.ui.lighting.direction;
        renderer.set_node_preview(object_preview);
        let whole_model = self
            .model_preview
            .filter(|_| self.ui.object_gizmo.is_none());
        renderer.set_model_preview(whole_model.map(|delta| {
            let m = delta.matrix();
            let inverse = m.inverse();
            (
                (glam::Mat4::from_cols_array_2d(&view_projection) * m).to_cols_array_2d(),
                inverse
                    .transform_point3(glam::Vec3::from_array(self.camera.eye(width, height)))
                    .to_array(),
                // The lamp in the previewed model's frame: it does not turn.
                inverse
                    .transform_vector3(glam::Vec3::from_array(lamp_direction))
                    .normalize_or_zero()
                    .to_array(),
            )
        }));
        // Work-Tree: hidden and colour-marked nodes, per draw of the scene
        // (Basic only; Compare clears them in sync_compare_scenes).
        if let Some(asset) = self.current.as_ref().filter(|_| self.parked.is_none()) {
            let key = (
                asset.snapshot().revision,
                asset.document().id(),
                self.ui.tree.rev,
            );
            if self.overrides_key != Some(key) {
                self.overrides_key = Some(key);
                let marks = ui_model::node_marks(asset.document(), &self.ui.tree);
                let overrides = asset
                    .snapshot()
                    .draws
                    .iter()
                    .map(|d| {
                        let (hidden, tint) = marks.get(d.node.0).copied().unwrap_or_default();
                        ad_render_vulkan::renderer::DrawOverride { hidden, tint }
                    })
                    .collect();
                let overrides: Vec<ad_render_vulkan::renderer::DrawOverride> = overrides;
                eprintln!(
                    "work_tree_overrides draws={} hidden={} tinted={}",
                    overrides.len(),
                    overrides.iter().filter(|o| o.hidden).count(),
                    overrides.iter().filter(|o| o.tint.is_some()).count()
                );
                renderer.set_draw_overrides(overrides);
            }
        }
        if self.smoke_select && self.current.is_some() {
            self.smoke_select = false;
            self.ui.tree.selected = Some(ad_document::NodeId(1));
            self.ui.hover_node = Some(ad_document::NodeId(2));
            eprintln!("select_smoke selected=1 hovered=2");
        }
        renderer.set_channel(self.ui.channel);
        renderer.set_wireframe(self.ui.wireframe);
        renderer.set_surface_shading(self.ui.surface);
        self.ui.wireframe_supported = renderer.wireframe_supported();
        renderer.set_textures_enabled(self.ui.textures);
        renderer.set_mr_maps_enabled(self.ui.mr_maps);
        renderer.set_normal_maps_enabled(self.ui.normal_maps);
        renderer.set_occlusion_maps_enabled(self.ui.ao_maps);
        renderer.set_emission_enabled(self.ui.emission);
        renderer.set_lighting(self.ui.lighting)?;
        // ADR-0076 P9.1: vertical sync applies at once (a new swapchain).
        if renderer.vsync() != self.ui.vsync {
            let size = window.inner_size();
            renderer.set_vsync(
                self.ui.vsync,
                SurfaceSize {
                    width: size.width,
                    height: size.height,
                },
            )?;
            eprintln!("graphics vsync={}", self.ui.vsync);
        }
        let result = renderer.draw_ui(&mut frame)?;
        if result == FrameResult::Recreate {
            let size = window.inner_size();
            renderer.recreate(SurfaceSize {
                width: size.width,
                height: size.height,
            })?;
        }
        if actions.skybox_load {
            self.pending_skybox_choose = true;
        }
        if actions.exit {
            self.pending_guard = Some(AfterSave::Close);
        }
        // ADR-0076 P9.1: the settings folder and the reset of the view.
        if actions.agent_disconnect
            && let Some(channel) = self.agent.as_ref()
        {
            channel.kick();
        }
        if actions.open_settings_folder
            && let Some(folder) = self.view_settings_path.as_ref().and_then(|p| p.parent())
            && let Err(error) = std::fs::create_dir_all(folder).and_then(|()| {
                std::process::Command::new("explorer")
                    .arg(folder)
                    .spawn()
                    .map(drop)
            })
        {
            self.ui
                .set_status(format!("Папка настроек не открыта: {error}"), true);
        }
        self.recovery_actions(&actions);
        // ADR-0076 P9.2: a crash report or the logs folder in Windows.
        if let Some(path) = actions.open_path.as_ref()
            && let Err(error) = std::process::Command::new("explorer").arg(path).spawn()
        {
            self.ui
                .set_status(format!("Не открыто: {}: {error}", path.display()), true);
        }
        if actions.reset_view_settings {
            let defaults = viewer_ui::ViewerUi::default().view_settings();
            let mut warnings = Vec::new();
            // Writing the log to a file is switched where it is shown (the
            // log window); a reset does not stop it behind the owner's back.
            let log_to_file = self.ui.log_to_file;
            let skybox = self.ui.apply_view_settings(&defaults, &mut warnings);
            self.ui.log_to_file = log_to_file;
            self.ui.skybox_on = false;
            eprintln!(
                "view_settings_reset warnings={} skybox={}",
                warnings.len(),
                skybox.is_some()
            );
            self.ui.set_status("Настройки вида сброшены", false);
        }
        if actions.update_check {
            self.updates.check(&mut self.ui.update, false);
        }
        if actions.update_cancel {
            self.updates.cancel(&mut self.ui.update);
        }
        if actions.update_install
            && let updates::Phase::Available(release) = self.ui.update.phase.clone()
        {
            if self.is_dirty() {
                self.ui.set_status(
                    "Обновление: сначала сохраните модель или отмените правки",
                    true,
                );
            } else {
                self.updates.install(&mut self.ui.update, release);
            }
        }
        if let Some(controls) = actions.playback {
            self.playback.apply(controls);
        }
        if let Some(preview) = actions.animation_preview {
            self.playback.preview_live(preview);
        }
        // ADR-0070: the morph sliders (preview, never saved).
        if actions.morph_reset {
            self.playback.set_morph(None);
            eprintln!("morph_preview reset");
        } else if let Some((primitive, target, weight)) = actions.morph_weight {
            let mut preview = self
                .playback
                .morph()
                .map(|p| (**p).clone())
                .unwrap_or_default();
            if preview.set(primitive, target, weight) {
                eprintln!(
                    "morph_preview primitive={primitive} target={target} weight={weight:?} moved={}",
                    preview.len()
                );
                self.playback.set_morph(Some(preview));
            }
        }
        if let Some(clip_edit) = actions.clip_edit.take() {
            let frame = self.edit_frame();
            self.request_edit_with_clip(
                EditKind::Animation(edits::AnimationEdit::Clip, frame),
                Some(clip_edit),
            );
        }
        if let Some(key) = actions.animation_key {
            self.request_edit(EditKind::Animation(
                edits::AnimationEdit::Key(key),
                Some((key.clip, key.time)),
            ));
        }
        if actions.fit_search
            && !self.editing
            && let Some(asset) = self.current.as_ref()
        {
            self.fit_worker.request(asset.session.clone());
            self.ui.fit.running = true;
            self.ui.fit.error = None;
        }
        if actions.fit_cancel {
            self.fit_worker.cancel();
            self.ui.fit.running = false;
        }
        if let Some(joint_edit) = actions.joint_edit.take() {
            let frame = self.edit_frame();
            self.request_edit_with(
                EditKind::Animation(edits::AnimationEdit::Joint, frame),
                None,
                Some(joint_edit),
            );
        }
        if let Some(path) = actions.skybox_open.clone() {
            self.skybox_job = Some(skybox::spawn(path, self.skybox_width()));
            self.ui.set_status("Загрузка скайбокса...", false);
        }
        if let Some(node) = actions.delete_object {
            // «Удалить» on a selected object deletes the whole selection.
            if !self.ui.tree.is_selected(node) {
                self.ui.tree.select_only(Some(node));
            }
            self.delete_selected();
        }
        if let Some(view) = actions.camera_view {
            self.camera.set_view(view);
            eprintln!("camera_view view={view:?} ortho={}", self.camera.is_ortho());
        }
        if actions.skybox_folder_choose {
            self.pending_skybox_folder = true;
        }
        // SkyBox quality changed: the shown panorama is prepared again.
        if let Some(path) = actions.skybox_reload.clone() {
            self.skybox_restore_on = Some(self.ui.skybox_on);
            self.skybox_job = Some(skybox::spawn(path, self.skybox_width()));
            self.ui.set_status("Загрузка скайбокса...", false);
        }
        if actions.skybox_remove {
            // A panorama still loading (another file or another quality) must
            // not bring the SkyBox back after «Убрать».
            self.skybox_job = None;
            self.pending_skybox = None;
            self.skybox_restore_on = None;
            self.ui.skybox_name = None;
            self.ui.skybox_path = None;
            self.ui.skybox_light = None;
            self.ui.skybox_on = false;
            if let Some(renderer) = self.renderer.as_mut() {
                renderer.set_environment_map(None)?;
            }
        }
        // Open native dialogs only after the acquired image has been submitted.
        if actions.open {
            self.open_requested();
        }
        if actions.auto_compare_changed {
            let on = self.ui.auto_compare;
            eprintln!("auto_compare {on}");
            self.ui.set_status(
                if on {
                    "Авто-Compare включён: новая модель при открытой уйдёт в Multi Compare"
                } else {
                    "Авто-Compare выключен: новая модель заменит текущую"
                },
                false,
            );
        }
        // Owner 2026-12-01: «Очистить сцену» (confirmed in its dialog); the
        // unsaved guard runs first for the Basic model.
        if actions.clear_scene {
            if self.clear_blocked() {
                self.ui.set_status(
                    "Очистка сцены: дождитесь окончания загрузки, правки или сохранения",
                    true,
                );
            } else {
                self.pending_guard = Some(AfterSave::Clear);
            }
        }
        // ADR-0068 mode switch, slot clicks and the slot menu.
        if actions.compare_toggle {
            self.compare_toggle = true;
        }
        // ADR-0075: a mode button.
        if let Some(mode) = actions.mode {
            self.set_mode(mode);
        }
        if actions.compare_show.is_some() {
            self.compare_show = actions.compare_show;
        }
        if actions.compare_remove.is_some() {
            self.compare_remove = actions.compare_remove;
        }
        if actions.compare_arrangement.is_some() {
            self.compare_arrangement = actions.compare_arrangement;
        }
        if actions.compare_same_height.is_some() {
            self.compare_same_height = actions.compare_same_height;
        }
        if actions.compare_submode.is_some() {
            self.compare_submode = actions.compare_submode;
        }
        if actions.compare_sync.is_some() {
            self.compare_sync = actions.compare_sync;
        }
        if actions.compare_clip.is_some() {
            self.compare_clip = actions.compare_clip;
        }
        if actions.compare_play_all.is_some() {
            self.compare_play_all = actions.compare_play_all;
        }
        if actions.compare_hide.is_some() {
            self.compare_hide = actions.compare_hide;
        }
        if actions.compare_solo.is_some() {
            self.compare_solo = actions.compare_solo;
        }
        self.compare_show_all |= actions.compare_show_all;
        if actions.compare_open_basic.is_some() {
            self.compare_open_basic = actions.compare_open_basic;
        }
        if actions.compare_highlight.is_some() {
            self.compare_highlight = actions.compare_highlight;
        }
        self.compare_free_reset |= actions.compare_free_reset;
        if actions.save {
            self.pending_overwrite = true;
        }
        if actions.history_open {
            self.ui.history.open = true;
            self.load_history();
        }
        if actions.history_clear {
            if let Some(history) = self.history.as_ref()
                && let Err(error) = history.clear()
            {
                self.ui.set_status(error, true);
            }
            self.load_history();
        }
        if actions.queue_start {
            self.pending_queue_start = true;
        }
        if actions.queue_stop {
            self.pending_queue_stop = true;
        }
        if actions.save_copy {
            self.pending_save = true;
        }
        if let Some((mesh, kind)) = actions.preview {
            self.request_edit(EditKind::from_repair(mesh, kind));
        }
        if let Some(key) = actions.show_finding {
            self.show_finding(key);
        }
        if let Some(level) = actions.scan {
            self.start_scan(level);
        }
        if actions.motion_check {
            self.start_motion_check();
        }
        if actions.save_picture {
            self.save_picture();
        }
        if actions.export_cards {
            self.choose_card_export();
        }
        if actions.clear_focus && self.focus.take().is_some() {
            eprintln!("finding_focus cleared");
        }
        if actions.discard_preview && self.pending_preview.take().is_some() {
            self.ui
                .set_status("Предпросмотр закрыт; модель не изменена", false);
        }
        if actions.apply {
            self.apply_preview()?;
        }
        if actions.undo {
            self.request_history(EditKind::Undo);
        }
        if actions.redo {
            self.request_history(EditKind::Redo);
        }
        if actions.cancel_edit {
            self.cancel_edit();
        }
        Ok(())
    }
    fn request_history(&mut self, kind: EditKind) {
        if self.parked.is_some() {
            return;
        }
        let allowed = self.current.as_ref().is_some_and(|asset| match kind {
            EditKind::Undo => asset.session.can_undo(),
            _ => asset.session.can_redo(),
        });
        if allowed {
            let kind = if self
                .current
                .as_ref()
                .is_some_and(|asset| asset.document().is_read_only())
            {
                let action = match kind {
                    EditKind::Undo => edits::AnimationEdit::Undo,
                    _ => edits::AnimationEdit::Redo,
                };
                EditKind::Animation(action, self.edit_frame())
            } else {
                kind
            };
            self.request_edit(kind);
        }
    }
    fn cancel_edit(&mut self) {
        if self.saving {
            self.saves.interrupt();
            self.ui.set_status("Отмена сохранения…", false);
        }
        if self.editing {
            self.edits.cancel();
            self.editing = false;
            self.reset_gizmo_state();
            self.ui
                .set_status("Подготовка правки отменена; модель не изменена", false);
        }
    }
    fn refresh_edit_ui(&mut self) {
        let history = self
            .current
            .as_ref()
            .map(|asset| (asset.session.can_undo(), asset.session.can_redo()));
        let can_save = self.current.is_some();
        self.ui.edit = viewer_ui::EditUi {
            busy: self.editing.then(|| self.edit_busy.clone()),
            preview: self.pending_preview.as_ref().and_then(EditCandidate::info),
            can_undo: history.is_some_and(|h| h.0),
            can_redo: history.is_some_and(|h| h.1),
            can_save,
            can_overwrite: can_save && self.working_path.is_some(),
            queue: self.queue.as_ref().map(|q| viewer_ui::QueueUi {
                running: q.running(),
                done: q
                    .done
                    .iter()
                    .map(|&(m, k)| queue::step_name(m, k))
                    .collect(),
                skipped: q
                    .skipped
                    .iter()
                    .map(|(m, k, r)| format!("{} — {r}", queue::step_name(*m, *k)))
                    .collect(),
                current: q.current.map(|(m, k)| queue::step_name(m, k)),
                stop: q.stop.clone(),
            }),
            dirty: self.is_dirty(),
        };
        if self.saving {
            self.ui.edit.busy = Some("Сохранение и проверка копии…".into());
        }
    }

    fn tick(&mut self, event_loop: &ActiveEventLoop) -> GpuResult<()> {
        if self.closed {
            return Ok(());
        }
        self.poll_import()?;
        // ADR-0083: before any early return, so a finished scan is taken
        // also while an import or an edit runs.
        self.advance_scan();
        self.advance_motion();
        self.agent_tick();
        self.advance_card_export();
        self.advance_picture();
        self.refresh_model_history();
        // ADR-0075: clips play only in the Animation mode (Compare keeps
        // its own clip controls, ADR-0068).
        self.playback.rest_only = matches!(
            self.ui.mode(),
            viewer_ui::Mode::Basic | viewer_ui::Mode::Rig
        );
        if !self.suspended
            && !self.editing
            && let (Some(asset), Some(renderer)) = (&mut self.current, &mut self.renderer)
        {
            match self.playback.tick(asset, renderer) {
                Ok(true) => self.pick_cache = None,
                Ok(false) => {}
                Err(error) => {
                    self.playback.stop_after_error();
                    self.ui.set_status(format!("Анимация: {error}"), true);
                }
            }
        }
        // ADR-0066 smoke: the first GPU-skinned frame is read back and must
        // match the CPU pose of the same moment.
        if (self.smoke.is_some() || self.smoke_import)
            && !self.gpu_skin_checked
            && let (Some(asset), Some(renderer)) = (&self.current, &mut self.renderer)
            && renderer.skin_frames > 0
            && !renderer.skin_pending()
            && let Some((clip, time)) = self.playback.shown_on_gpu()
        {
            self.gpu_skin_checked = true;
            let expected = asset.document().view().animated_snapshot(
                clip,
                time,
                None,
                ad_document::ImportLimits::default(),
                &ad_document::Cancellation::default(),
            )?;
            let got = renderer.scene_positions()?;
            let error = got
                .iter()
                .zip(&expected.positions)
                .flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| (a - b).abs() / (1. + b.abs())))
                .fold(0f32, f32::max);
            let ok = got.len() == expected.positions.len() && error <= 1e-3;
            eprintln!(
                "gpu_skin_check vertices={} max_error={error:.2e} ok={ok}",
                got.len()
            );
            if !ok {
                return Err("GPU skinning differs from the CPU pose".into());
            }
        }
        if let Some(done) = self.fit_worker.poll() {
            match done.result {
                Ok((document, revision, fits)) => {
                    eprintln!("joint_fit_done suggestions={}", fits.len());
                    self.ui.fit.publish(document, revision, fits);
                }
                Err(error) => {
                    self.ui.fit.running = false;
                    self.ui.fit.error = Some(error.to_string());
                }
            }
        }
        self.poll_edit()?;
        self.poll_save(event_loop)?;
        if std::mem::take(&mut self.pending_overwrite) {
            self.start_overwrite();
        }
        self.poll_skybox();
        self.apply_window_mode();
        self.poll_updates();
        if self.exit_for_update {
            self.finish(event_loop);
            return Ok(());
        }
        // The first frame is on screen: tell the updater this version starts.
        if self.renderer.as_ref().is_some_and(|r| r.frames > 0) {
            if let Some(marker) = self.update_ok_file.take() {
                let written = std::fs::write(&marker, env!("CARGO_PKG_VERSION"));
                eprintln!("update_ok_written ok={}", written.is_ok());
            }
            if self.exit_after_start {
                self.finish(event_loop);
                return Ok(());
            }
        }
        self.advance_input_smoke();
        self.save_bindings();
        if std::mem::take(&mut self.pending_save) {
            self.start_save(None);
        }
        if let Some(after) = self.pending_guard.take() {
            self.guarded(after, event_loop);
            if self.closed {
                return Ok(());
            }
        }
        self.process_compare()?;
        let started = Instant::now();
        self.advance_compare_clips()?;
        if let Some(m) = self.measure.as_mut() {
            m.pose_ms.push(started.elapsed().as_secs_f32() * 1000.);
        }
        if self.advance_measure() {
            self.close_requested = true;
            self.finish(event_loop);
            return Ok(());
        }
        self.advance_compare_smoke()?;
        self.advance_edit_smoke()?;
        self.advance_morph_smoke()?;
        self.advance_modes_smoke()?;
        self.advance_pose_smoke()?;
        self.advance_autosave();
        if std::mem::take(&mut self.smoke_recover) && !self.recovery_found.is_empty() {
            let actions = viewer_ui::Actions {
                recover: true,
                ..Default::default()
            };
            self.recovery_actions(&actions);
        }
        // ADR-0076 P9.2 smoke: the main thread panics once the model shows
        // (P9.3: with an edit smoke, once its automatic copy is written).
        if self.smoke_crash
            && self.renderer.as_ref().is_some_and(|r| r.mesh_frames >= 10)
            && (!self.smoke_edit || self.autosaved.is_some())
        {
            panic!("smoke crash: a deliberate main-thread panic (ADR-0076 P9.2)");
        }
        self.advance_clear_smoke()?;
        if self.smoke_queue
            && self.queue.is_none()
            && self.failed_replacement_preserved
            && self.current.is_some()
            && !self.importing
        {
            self.pending_queue_start = true;
        }
        if std::mem::take(&mut self.pending_queue_stop) {
            self.stop_queue("остановлено пользователем");
        }
        if std::mem::take(&mut self.pending_queue_start) {
            self.start_queue();
        }
        self.advance_queue();
        if self.smoke_import
            && matches!(self.smoke, Some(SmokeStage::Initial))
            && self.current.is_some()
            && !self.importing
            && let Some(path) = self.smoke_bad.take()
        {
            self.expected_tag = self.renderer.as_ref().and_then(Renderer::scene_tag);
            self.start_import(path);
            return Ok(());
        }
        if self.failed_replacement_preserved
            && !self.importing
            && let Some(fault) = self.smoke_gpu_fault
            && let Some(path) = self.smoke_good.take()
            && let Some(renderer) = self.renderer.as_mut()
        {
            self.expected_tag = renderer.scene_tag();
            renderer.inject_scene_fault(Some(fault));
            self.gpu_fault_armed = true;
            self.start_import(path);
            return Ok(());
        }
        let gpu_skin_wait = self.gpu_skin_expected();
        let Some(window) = self.window.as_ref() else {
            return Ok(());
        };
        let Some(renderer) = self.renderer.as_mut() else {
            return Ok(());
        };
        let minimized = window.is_minimized().unwrap_or(false);
        if minimized && !self.suspended {
            renderer.recreate(SurfaceSize {
                width: 0,
                height: 0,
            })?;
            self.suspended = true;
            self.saw_minimized = true;
            self.minimized_frame_baseline = Some(renderer.frames);
            eprintln!("native_minimized frames={}", renderer.frames);
        } else if !minimized && self.suspended {
            let size = window.inner_size();
            if size.width > 0 && size.height > 0 {
                renderer.recreate(SurfaceSize {
                    width: size.width,
                    height: size.height,
                })?;
                self.suspended = false;
                self.saw_restore = true;
                eprintln!("native_restored frames={}", renderer.frames);
            }
        }
        if self.smoke_import
            && ((self.current.is_none() && self.smoke_clear != Some(3))
                || self.smoke_clear.is_some_and(|s| s < 3)
                || self.importing
                || !self.failed_replacement_preserved
                || (self.smoke_gpu_fault.is_some() && !self.gpu_fault_preserved)
                || (self.smoke_edit && !self.edit_smoke_done)
                || (self.smoke_queue && !self.queue_smoke_done)
                // A skybox restored from the view settings loads in the
                // background; the smoke waits for it.
                || self.skybox_job.is_some()
                || self.pending_skybox.is_some()
                // ADR-0068: the Compare smoke finishes back in Basic.
                || (!self.smoke_compare.is_empty() && self.compare_smoke != Some(9))
                // ADR-0066: a playing clip is checked once on the GPU.
                || gpu_skin_wait)
        {
            if self.started.elapsed() > Duration::from_secs(20) {
                return Err("Import smoke timed out".into());
            }
        } else if let Some(stage) = self.smoke.as_mut() {
            if self.started.elapsed() > self.smoke_budget {
                return Err(format!("Native smoke timed out at {stage:?}").into());
            }
            // After «Очистить сцену» no mesh is drawn: count every frame.
            let frames = if self.smoke_import && self.smoke_clear.is_none() {
                renderer.mesh_frames
            } else {
                renderer.frames
            };
            match stage {
                SmokeStage::Initial if frames >= 5 => {
                    self.camera.orbit(40., -20.);
                    self.camera.pan(10., 5., window.inner_size().height as f32);
                    self.camera.zoom(1.);
                    eprintln!("camera_smoke orbit=true pan=true zoom=true");
                    let _ = window.request_inner_size(PhysicalSize::new(960, 600));
                    *stage = SmokeStage::Resizing(frames);
                    eprintln!("smoke_request_resize");
                }
                SmokeStage::Resizing(before)
                    if self.saw_resize && frames >= *before + 5 && self.smoke_move.is_some() =>
                {
                    let (x, y) = self.smoke_move.take().expect("checked");
                    eprintln!(
                        "smoke_request_move to={x},{y} scale={}",
                        window.scale_factor()
                    );
                    window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
                    *stage = SmokeStage::Moving(frames, Instant::now());
                }
                SmokeStage::Moving(before, at)
                    if frames >= *before + 5
                        && (self.scale_changes > 0 || at.elapsed() > Duration::from_secs(3)) =>
                {
                    let size = window.inner_size();
                    eprintln!(
                        "move_smoke scale={} changes={} pixels_per_point={} ui_scale={} size={}x{}",
                        window.scale_factor(),
                        self.scale_changes,
                        self.ui.context.pixels_per_point(),
                        self.ui.ui_scale,
                        size.width,
                        size.height
                    );
                    window.set_minimized(true);
                    *stage = SmokeStage::Minimizing(Instant::now());
                    eprintln!("smoke_request_minimize");
                }
                SmokeStage::Resizing(before) if self.saw_resize && frames >= *before + 5 => {
                    window.set_minimized(true);
                    *stage = SmokeStage::Minimizing(Instant::now());
                    eprintln!("smoke_request_minimize");
                }
                SmokeStage::Minimizing(at)
                    if self.saw_minimized && at.elapsed() > Duration::from_millis(500) =>
                {
                    if self.minimized_frame_baseline != Some(renderer.frames) {
                        return Err("Frames were submitted while minimized".into());
                    }
                    window.set_minimized(false);
                    *stage = SmokeStage::Restoring(frames);
                    eprintln!("smoke_request_restore");
                }
                SmokeStage::Restoring(before)
                    if self.saw_restore && frames >= *before + 5 && self.restore_cycles > 0 =>
                {
                    self.restore_cycles -= 1;
                    self.saw_minimized = false;
                    self.saw_restore = false;
                    window.set_minimized(true);
                    *stage = SmokeStage::Minimizing(Instant::now());
                    eprintln!("smoke_cycle left={}", self.restore_cycles);
                }
                // ADR-0076 P9.2/P9.3: a crash smoke ends by its panic, and a
                // recover smoke closes once the restored model is copied.
                SmokeStage::Restoring(before)
                    if self.saw_restore
                        && frames >= *before + 5
                        && !self.smoke_crash
                        && self.restored_from.is_none()
                        && !matches!(self.smoke_scan, 1 | 2)
                        && !matches!(self.smoke_cards, 1..=3)
                        && !self.smoke_agent_wanted
                        && !(self.smoke_pose && self.pose_smoke.is_none_or(|s| s.0 != 4))
                        && self.recovering.is_none() =>
                {
                    native::request_close(window)?;
                    *stage = SmokeStage::Closing;
                    eprintln!("smoke_post_native_close");
                }
                _ => (),
            }
        }
        if !self.suspended {
            window.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(16),
        ));
        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none()
            && let Err(error) = self.create(event_loop)
        {
            self.fail(event_loop, error);
        }
        if self.renderer.is_some() {
            if let Some(path) = self.initial_path.take() {
                self.start_import(path);
            } else {
                self.title();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let consumed = self
            .window
            .as_ref()
            .is_some_and(|window| self.ui.on_event(window, &event));
        let result: GpuResult<()> = match event {
            WindowEvent::Focused(false) => {
                self.mouse = None;
                self.mouse_drag = None;
                self.cursor = None;
                // R11: a double click does not span a focus change.
                self.compare_last_click = None;
                self.modifiers = ModifiersState::default();
                Ok(())
            }
            WindowEvent::DroppedFile(path) => {
                // ADR-0068: files dropped together are routed together in tick.
                self.pending_drops.push(path);
                Ok(())
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let ctrl = self.modifiers.control_key();
                self.modifiers = modifiers.state();
                // Owner 2026-12-01: the Compare highlight follows Ctrl.
                if self.parked.is_some() && ctrl != self.modifiers.control_key() {
                    eprintln!("compare_highlight_held {}", self.modifiers.control_key());
                    if let Some(window) = self.window.as_ref() {
                        window.request_redraw();
                    }
                }
                Ok(())
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                // ADR-0043: every key goes through the owner's bindings.
                if let PhysicalKey::Code(code) = event.physical_key {
                    let chord = input::Chord::key(code, self.mods());
                    if self.ui.input_capture.is_some() {
                        self.capture_chord(
                            chord,
                            code == KeyCode::Escape,
                            input::is_modifier(code),
                        );
                    } else if let Some(action) = self.ui.bindings.command(chord)
                        && (!self.ui.context.text_edit_focused()
                            || chord.mods.ctrl
                            || chord.mods.alt
                            || action == input::Action::Cancel)
                    {
                        self.run_command(action);
                    }
                }
                Ok(())
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let chord = input::Chord {
                    input: input::Input::Mouse(button),
                    mods: self.mods(),
                };
                let inside = self.cursor.is_some_and(|(x, y)| self.ui.camera_at(x, y));
                if state == ElementState::Pressed && self.ui.input_capture.is_some() {
                    self.capture_chord(chord, false, false);
                } else if state == ElementState::Pressed
                    && matches!(button, MouseButton::Left | MouseButton::Right)
                    && self.object_drag.as_ref().is_some_and(|d| d.grab)
                {
                    // A grab: left puts the objects down, right cancels.
                    let drag = self.object_drag.take().expect("grab checked");
                    if button == MouseButton::Left {
                        self.finish_object_drag(drag);
                    } else {
                        self.ui.set_status("Захват отменён", false);
                    }
                } else if state == ElementState::Pressed && !consumed {
                    // Over a gizmo ring or handle, the lamp or a joint the
                    // left button only drives that (egui may get the area a
                    // frame late, so its press is not always "consumed").
                    let on_gizmo = button == MouseButton::Left && self.ui.pointer_on_gizmo;
                    if button == MouseButton::Left && inside && !on_gizmo {
                        // Shift / Ctrl + click add to / remove from the
                        // selection (Shift + drag still turns the camera).
                        self.press = self.cursor;
                        self.press_mods = chord.mods;
                    }
                    if let Some(action) = self.ui.bindings.command(chord) {
                        self.run_command(action);
                    } else if inside && let Some(drag) = self.ui.bindings.drag(button, chord.mods) {
                        self.mouse = Some(button);
                        self.mouse_drag = Some(drag);
                        self.compare_drag_slot =
                            self.cursor.and_then(|(x, y)| self.viewport_slot_at(x, y));
                    } else if inside && button == MouseButton::Left && !on_gizmo {
                        // The left button is the cursor: a click selects, a
                        // drag on an object moves it (the whole selection
                        // when the object is part of it), a drag on empty
                        // space draws a selection box (ADR-0048).
                        let plain = !chord.mods.ctrl && !chord.mods.shift;
                        let hit = self
                            .cursor
                            .filter(|_| !self.model_pending && !self.editing)
                            .and_then(|(x, y)| self.pick_hit(x, y).map(|h| (h, (x, y))));
                        match hit {
                            Some(((node, hit), start)) if plain => {
                                let nodes = if self.ui.tree.is_selected(node) {
                                    self.top_level(self.ui.tree.all_selected())
                                } else {
                                    vec![node]
                                };
                                self.object_drag = Some(ObjectDrag {
                                    node,
                                    nodes,
                                    grab: false,
                                    hit,
                                    offset: glam::Vec3::ZERO,
                                    start,
                                    active: false,
                                });
                            }
                            // Ctrl on an object or anything on empty space: a
                            // click changes the selection, a drag draws a box.
                            _ => {
                                if let Some(start) = self.cursor.filter(|_| {
                                    self.parked.is_none()
                                        && !self.ui.selection_frozen
                                        && self.ui.work == viewer_ui::Mode::Basic
                                }) {
                                    self.marquee = Some(Marquee {
                                        start,
                                        now: start,
                                        remove: chord.mods.ctrl,
                                        active: false,
                                    });
                                }
                            }
                        }
                    } else if inside && button == MouseButton::Right {
                        self.press_right = self.cursor;
                    }
                } else if state == ElementState::Released && self.mouse == Some(button) {
                    self.mouse = None;
                    self.mouse_drag = None;
                    if button == MouseButton::Left
                        && let (Some((px, py)), Some((x, y))) = (self.press.take(), self.cursor)
                        && (px - x).hypot(py - y) < 5.
                    {
                        self.modified_click(x, y);
                    }
                } else if state == ElementState::Released && button == MouseButton::Left {
                    let drag = self.object_drag.take();
                    let marquee = self.marquee.take();
                    self.ui.marquee = None;
                    if let Some(drag) = drag.filter(|d| d.active) {
                        self.press = None;
                        self.finish_object_drag(drag);
                    } else if let Some(m) = marquee.filter(|m| m.active) {
                        self.press = None;
                        let nodes = self.nodes_in_box(m.start, m.now);
                        if m.remove {
                            for node in nodes {
                                self.ui.tree.select_remove(node);
                            }
                        } else {
                            self.ui.tree.select_many(nodes);
                        }
                        let count = self.ui.tree.all_selected().len();
                        eprintln!("select_box remove={} selected={count}", m.remove);
                        self.ui
                            .set_status(format!("Выбрано объектов: {count}"), false);
                    } else if let (Some((px, py)), Some((x, y))) = (self.press.take(), self.cursor)
                        && (px - x).hypot(py - y) < 5.
                    {
                        if self.parked.is_some() {
                            // ADR-0068: a click on a model chooses it.
                            self.compare_click(x, y);
                        } else if self.ui.work != viewer_ui::Mode::Basic {
                            self.pose_click(x, y);
                        } else if self.press_mods.ctrl || self.press_mods.shift {
                            self.modified_click(x, y);
                        } else if !self.selection_frozen_notice() {
                            let picked = self.pick_at(x, y);
                            self.select(picked);
                        }
                    }
                } else if state == ElementState::Released
                    && button == MouseButton::Right
                    && let (Some((px, py)), Some((x, y))) = (self.press_right.take(), self.cursor)
                    && (px - x).hypot(py - y) < 5.
                {
                    // Context menu on the object under the pointer (or the scene).
                    let picked = self.pick_at(x, y);
                    if let Some(node) = picked
                        && !self.ui.tree.is_selected(node)
                        && !self.ui.selection_frozen
                    {
                        self.ui.tree.select_only(Some(node));
                    }
                    self.ui.open_context_menu(x, y, picked);
                }
                Ok(())
            }
            WindowEvent::CursorMoved { position, .. } => {
                // R11: a drag (camera, gizmo) between two clicks breaks the
                // double click.
                if self.mouse_drag.is_some()
                    || self
                        .press
                        .is_some_and(|(px, py)| (px - position.x).hypot(py - position.y) >= 5.)
                {
                    self.compare_last_click = None;
                }
                if let Some((x, y)) = self.cursor {
                    let dx = (position.x - x) as f32;
                    let dy = (position.y - y) as f32;
                    match self.mouse_drag {
                        Some(input::Action::Orbit) if self.in_viewports() => {
                            self.move_viewport_cameras(|camera, _| camera.orbit(dx, dy));
                        }
                        Some(input::Action::Pan) if self.in_viewports() => {
                            self.move_viewport_cameras(|camera, height| camera.pan(dx, dy, height));
                        }
                        Some(input::Action::Orbit) => self.camera.orbit(dx, dy),
                        Some(input::Action::Pan) => {
                            self.camera.pan(dx, dy, self.ui.camera_height())
                        }
                        _ => (),
                    }
                }
                self.cursor = Some((position.x, position.y));
                // Hover outline: the object under the pointer (not over UI,
                // not while the camera moves).
                if let Some(drag) = self.object_drag.as_mut()
                    && !drag.active
                    && (drag.start.0 - position.x).hypot(drag.start.1 - position.y) >= 5.
                {
                    drag.active = true;
                    if !self.ui.tree.is_selected(drag.node) {
                        self.ui.tree.select_only(Some(drag.node));
                    }
                }
                if let Some(m) = self.marquee.as_mut() {
                    m.now = (position.x, position.y);
                    m.active |= (m.start.0 - m.now.0).hypot(m.start.1 - m.now.1) >= 5.;
                    if m.active {
                        self.ui.marquee = self
                            .ui
                            .viewport_uv_unclamped(m.start.0, m.start.1)
                            .zip(self.ui.viewport_uv_unclamped(m.now.0, m.now.1))
                            .map(|(a, b)| (a, b, m.remove));
                    }
                }
                if self.object_drag.as_ref().is_some_and(|d| d.active) {
                    self.drag_object(position.x, position.y);
                }
                // The pick itself waits for the frame (see `update_hover`).
                if self.mouse_drag.is_none()
                    && self.object_drag.is_none()
                    && self.marquee.as_ref().is_none_or(|m| !m.active)
                    && !consumed
                {
                    self.hover_request = Some((position.x, position.y));
                } else {
                    self.hover_request = None;
                    self.ui.hover_node = None;
                }
                Ok(())
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor = None;
                Ok(())
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 80.0,
                };
                let inside = self.cursor.is_some_and(|(x, y)| self.ui.camera_at(x, y));
                let steps = if self.ui.bindings.invert_zoom {
                    -steps
                } else {
                    steps
                };
                if !consumed && inside && self.in_viewports() {
                    self.compare_drag_slot =
                        self.cursor.and_then(|(x, y)| self.viewport_slot_at(x, y));
                    self.move_viewport_cameras(|camera, _| camera.zoom(steps));
                    self.compare_drag_slot = None;
                } else if !consumed && inside {
                    self.camera.zoom(steps);
                }
                Ok(())
            }
            WindowEvent::Moved(_) => {
                self.remember_window_place();
                Ok(())
            }
            // ADR-0076 P9.6: a monitor of another scale (or a changed
            // Windows scale). egui takes the new scale from this event; the
            // size Windows proposes arrives as `Resized` and rebuilds the
            // swapchain there.
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_changes += 1;
                eprintln!("scale_changed to={scale_factor}");
                self.remember_window_place();
                Ok(())
            }
            WindowEvent::CloseRequested => {
                self.remember_window_place();
                eprintln!("native_close_requested");
                if self.smoke.is_some() && self.smoke_guard == 0 {
                    self.close_requested = true;
                    self.finish(event_loop);
                } else {
                    self.pending_guard = Some(AfterSave::Close);
                }
                Ok(())
            }
            WindowEvent::Resized(size) => {
                self.remember_window_place();
                self.resize_events += 1;
                self.saw_resize |= size == PhysicalSize::new(960, 600);
                // While minimized the swapchain stays released; the restore
                // in `tick` creates it once, so a resize arriving with the
                // restore does not build a swapchain only to drop it.
                if self.suspended {
                    Ok(())
                } else if let Some(renderer) = self.renderer.as_mut() {
                    renderer.recreate(SurfaceSize {
                        width: size.width,
                        height: size.height,
                    })
                } else {
                    Ok(())
                }
            }
            WindowEvent::RedrawRequested
                if !self.suspended
                    && self
                        .window
                        .as_ref()
                        .is_some_and(|window| window.is_minimized() != Some(true)) =>
            {
                let started = Instant::now();
                let result = self.redraw();
                if let Some(m) = self.measure.as_mut() {
                    m.redraw_ms.push(started.elapsed().as_secs_f32() * 1000.);
                }
                result
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            self.fail(event_loop, error);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Err(error) = self.tick(event_loop) {
            self.fail(event_loop, error);
        }
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.finish(event_loop);
    }
}

/// A left-button drag of one object.
struct ObjectDrag {
    node: ad_document::NodeId,
    /// Every object the drag moves (the grabbed one, or the whole
    /// selection when it was part of it), without nodes under another one.
    nodes: Vec<ad_document::NodeId>,
    /// Middle-button grab: follows the pointer without a held button until
    /// a left / middle click puts it down (right click or Esc cancels).
    grab: bool,
    /// Grabbed world point and how far it moved.
    hit: glam::Vec3,
    offset: glam::Vec3,
    start: (f64, f64),
    active: bool,
}

/// Selection box: left drag that starts on empty space (Ctrl: removes).
struct Marquee {
    start: (f64, f64),
    now: (f64, f64),
    remove: bool,
    active: bool,
}

use std::io::{Read as _, Write as _};
/// --smoke-agent: the test client over the real pipe.
struct Client {
    pipe: std::fs::File,
    reader: ad_agent::framing::FrameReader,
    buffer: Vec<u8>,
    id: i64,
    notifications: Vec<serde_json::Value>,
}
impl Client {
    fn next(&mut self) -> Result<serde_json::Value, String> {
        loop {
            if let Some(frame) = self.reader.next_frame() {
                return frame
                    .map_err(|e| format!("{e:?}"))?
                    .map_err(|e| format!("bad JSON from AD: {e}"));
            }
            let n = self
                .pipe
                .read(&mut self.buffer)
                .map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("AD closed the pipe".into());
            }
            self.reader.push(&self.buffer[..n]);
        }
    }
    /// The answer with our id; notifications on the way are kept.
    fn ask(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.id += 1;
        let message = serde_json::json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        self.pipe
            .write_all(&ad_agent::framing::encode(&message))
            .map_err(|e| e.to_string())?;
        loop {
            let answer = self.next()?;
            if answer.get("id") == Some(&serde_json::json!(self.id)) {
                return Ok(answer);
            }
            self.notifications.push(answer);
        }
    }
    fn notification(&mut self, method: &str) -> Result<serde_json::Value, String> {
        if let Some(i) = self
            .notifications
            .iter()
            .position(|n| n["method"] == method)
        {
            return Ok(self.notifications.remove(i));
        }
        loop {
            let message = self.next()?;
            if message["method"] == method {
                return Ok(message);
            }
        }
    }
}

/// --smoke-agent: the test client — initialize, tools/list, the read tools,
/// a refused call, a scan with its task/finished; one summary line.
fn agent_smoke_client(name: &str) -> Result<String, String> {
    use serde_json::{Value, json};
    let pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .map_err(|e| format!("open {name}: {e}"))?;
    let mut client = Client {
        pipe,
        reader: ad_agent::framing::FrameReader::new(),
        buffer: vec![0u8; 64 << 10],
        id: 0,
        notifications: Vec::new(),
    };
    let init = client.ask(
        "initialize",
        json!({"protocol": "ad.agent/1", "client": {"name": "smoke-diagnostician", "version": "1"}}),
    )?;
    let tools = client.ask("tools/list", json!({}))?["result"]["tools"]
        .as_array()
        .map_or(0, Vec::len);
    let call = |name: &str, arguments: Value| json!({"name": name, "arguments": arguments});
    let summary = client.ask("tools/call", call("model_summary", json!({})))?;
    let triangles = summary["result"]["content"]["triangles"]
        .as_u64()
        .unwrap_or(0);
    let revision = summary["result"]["revision"].as_u64();
    let findings = client.ask("tools/call", call("findings_list", json!({"limit": 5})))?;
    let total = findings["result"]["content"]["total"].as_u64().unwrap_or(0);
    let card = if total > 0 {
        let card = client.ask("tools/call", call("finding_card", json!({"index": 0})))?;
        card["result"]["content"]["card"]["schema"] == "ad.card/1"
    } else {
        true
    };
    let models =
        client.ask("tools/call", call("model_list", json!({})))?["result"]["content"]["models"]
            .as_array()
            .map_or(0, Vec::len);
    let unknown =
        client.ask("tools/call", call("no_such_tool", json!({})))?["error"]["data"]["reason"]
            .as_str()
            .unwrap_or("")
            .to_owned();
    let scan = client.ask("tools/call", call("scan_run", json!({"level": "deep"})))?;
    let task = scan["result"]["content"]["task"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let finished = client.notification("task/finished")?;
    let deep =
        client.ask("tools/call", call("scan_cards", json!({})))?["result"]["content"]["cards"]
            .as_array()
            .map_or(0, Vec::len);
    let edits = agent_smoke_edits(&mut client)?;
    let ok = init["result"]["protocol"] == "ad.agent/1"
        && tools >= 17
        && triangles > 0
        && revision.is_some()
        && card
        && models >= 1
        && unknown == "unknown_tool"
        && !task.is_empty()
        && finished["params"]["task"] == task.as_str()
        && finished["params"]["ok"] == true
        && deep > 0;
    if !ok {
        return Err(format!(
            "tools={tools} triangles={triangles} findings={total} card={card} models={models} unknown={unknown} task={task:?} finished={finished} deep_cards={deep}"
        ));
    }
    Ok(format!(
        "tools={tools} triangles={triangles} findings={total} card={card} models={models} refused={unknown} scan={task} deep_cards={deep} edits={edits}"
    ))
}
/// The edit tools, the owner's path: preview, apply (keyed, twice),
/// Undo, Redo, the history line, a finding for the Surgeon, a stale
/// revision, the queue.
fn agent_smoke_edits(client: &mut Client) -> Result<String, String> {
    use serde_json::{Value, json};
    let call = |name: &str, arguments: Value| json!({"name": name, "arguments": arguments});
    let mut passed = Vec::new();
    let list = client.ask(
        "tools/call",
        call("findings_list", json!({"repairable": true, "limit": 1})),
    )?;
    let index = list["result"]["content"]["items"][0]["index"]
        .as_u64()
        .ok_or_else(|| format!("no repairable finding: {list}"))?;
    let preview = client.ask(
        "tools/call",
        call("repair_preview", json!({"index": index})),
    )?;
    let id = preview["result"]["content"]["preview"]
        .as_str()
        .ok_or_else(|| format!("no preview: {preview}"))?
        .to_owned();
    let revision = preview["result"]["revision"].as_u64().unwrap_or(0);
    passed.push("preview");
    let apply = json!({"name": "repair_apply", "arguments": {"preview": id}, "expected_revision": revision, "key": "smoke-1"});
    let applied = client.ask("tools/call", apply.clone())?;
    let after = applied["result"]["content"]["revision"]
        .as_u64()
        .unwrap_or(0);
    if applied["result"]["content"]["ok"] != true || after <= revision {
        return Err(format!("apply: {applied}"));
    }
    passed.push("apply");
    let again = client.ask("tools/call", apply)?;
    if again["result"]["content"]["revision"].as_u64() != Some(after)
        || !again["result"]["warnings"]
            .to_string()
            .contains("key was used before")
    {
        return Err(format!("repeat: {again}"));
    }
    passed.push("repeat");
    let undo = client.ask("tools/call", call("edit_undo", json!({})))?;
    if undo["result"]["content"]["ok"] != true {
        return Err(format!("undo: {undo}"));
    }
    passed.push("undo");
    let redo = client.ask("tools/call", call("edit_redo", json!({})))?;
    if redo["result"]["content"]["ok"] != true {
        return Err(format!("redo: {redo}"));
    }
    passed.push("redo");
    let history = client.ask("tools/call", call("history_list", json!({"limit": 3})))?;
    let actors = history["result"]["content"]["records"].to_string();
    if !actors.contains("agent:smoke-diagnostician") {
        return Err(format!("history: {history}"));
    }
    passed.push("history");
    let other = client.ask(
        "tools/call",
        call("findings_list", json!({"repairable": false, "limit": 1})),
    )?;
    if let Some(i) = other["result"]["content"]["items"][0]["index"].as_u64() {
        let surgeon = client.ask("tools/call", call("repair_preview", json!({"index": i})))?;
        if surgeon["result"]["content"]["surgeon"] != true {
            return Err(format!("surgeon: {surgeon}"));
        }
    }
    passed.push("surgeon");
    let stale = client.ask(
        "tools/call",
        json!({"name": "repair_preview", "arguments": {"index": 0}, "expected_revision": revision}),
    )?;
    if stale["error"]["data"]["reason"] != "stale_revision" {
        return Err(format!("stale: {stale}"));
    }
    passed.push("stale");
    let queue = client.ask("tools/call", call("queue_apply", json!({})))?;
    let task = queue["result"]["content"]["task"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let finished = client.notification("task/finished")?;
    if task.is_empty()
        || finished["params"]["task"] != task.as_str()
        || finished["params"]["queue"].is_null()
    {
        return Err(format!("queue: {queue} {finished}"));
    }
    passed.push("queue");
    let handoff = client.ask(
        "tools/call",
        call(
            "surgeon_handoff",
            json!({"note": "smoke: what AD cannot repair", "pictures": 2}),
        ),
    )?;
    let task = handoff["result"]["content"]["task"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let ready = client.notification("handoff/ready")?;
    let manifest = ready["params"]["manifest"].as_str().unwrap_or("");
    let manifest: Value = std::fs::read(manifest)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| format!("no manifest: {ready}"))?;
    let folder = std::path::PathBuf::from(ready["params"]["folder"].as_str().unwrap_or(""));
    let model = folder.join(manifest["model"]["file"].as_str().unwrap_or("-"));
    if task.is_empty()
        || manifest["schema"] != "ad.handoff/1"
        || manifest["model"]["exported"] != true
        || !model.exists()
        || !folder.join("cards.jsonl").exists()
        || ready["params"]["pictures"].as_u64().unwrap_or(0) == 0
    {
        return Err(format!("handoff: {handoff} {ready}"));
    }
    eprintln!(
        "handoff_smoke findings={} pictures={} model_bytes={}",
        ready["params"]["findings"],
        ready["params"]["pictures"],
        std::fs::metadata(&model).map_or(0, |m| m.len())
    );
    passed.push("handoff");
    if !client
        .notifications
        .iter()
        .any(|n| n["method"] == "document/changed")
    {
        return Err("no document/changed after the edits".into());
    }
    Ok(passed.join(","))
}

/// Window title prefix with the program version (Cargo workspace version).
pub(crate) const APP_TITLE: &str = concat!("Asset Doctor RT-PT v", env!("CARGO_PKG_VERSION"));

/// Picking data of one snapshot.
struct PickCache {
    key: (u64, ad_document::DocumentId),
    data: picking::PickData,
    parents: Vec<Option<usize>>,
}

fn edit_name(kind: &EditKind) -> &'static str {
    match kind {
        EditKind::RemoveDuplicates(_)
        | EditKind::RemoveDegenerate(_)
        | EditKind::RemoveUnused(_)
        | EditKind::MergeVertices(_)
        | EditKind::CreateNormals(_)
        | EditKind::FixNormals(_) => "remove",
        EditKind::Place(_) => "place",
        EditKind::Node(ad_document::NodeOp::Local(..)) => "move_object",
        EditKind::Node(ad_document::NodeOp::Detach(_)) => "delete_object",
        EditKind::Node(ad_document::NodeOp::Many(ops))
            if ops
                .iter()
                .all(|op| matches!(op, ad_document::NodeOp::Detach(_))) =>
        {
            "delete_objects"
        }
        EditKind::Node(ad_document::NodeOp::Many(_)) => "move_objects",
        EditKind::Animation(edits::AnimationEdit::Key(key), _) if key.remove => "delete_key",
        EditKind::Animation(edits::AnimationEdit::Key(_), _) => "set_key",
        EditKind::Animation(edits::AnimationEdit::Clip, _) => "edit_clip",
        EditKind::Animation(edits::AnimationEdit::Joint, _) => "edit_joint",
        EditKind::Undo | EditKind::Animation(edits::AnimationEdit::Undo, _) => "undo",
        EditKind::Redo | EditKind::Animation(edits::AnimationEdit::Redo, _) => "redo",
    }
}

fn run() -> GpuResult<()> {
    let mut validation = false;
    let mut smoke = false;
    let mut initial_path = None;
    let mut smoke_import = false;
    let mut smoke_bad = None;
    let mut smoke_gpu_fault = None;
    let mut smoke_edit = false;
    let mut smoke_morph = false;
    let mut smoke_modes = false;
    let mut smoke_pose = false;
    let mut smoke_move = None;
    let mut smoke_focus = false;
    let mut smoke_scan = false;
    let mut smoke_cards = false;
    let mut smoke_crash = false;
    let mut smoke_recover = false;
    let mut vsync_arg = None;
    let mut card_arg = None;
    let mut start_mode = None;
    let mut smoke_clear = false;
    let mut smoke_clear_fault = false;
    let mut smoke_save = None;
    let mut smoke_guard = 0u8;
    let mut smoke_overwrite = false;
    let mut smoke_queue = false;
    let mut smoke_place = false;
    let mut smoke_compare = Vec::new();
    let mut measure_paths = Vec::new();
    let mut smoke_object = false;
    let mut smoke_input = false;
    let mut bindings_arg: Option<PathBuf> = None;
    let mut pending_skybox = None;
    let mut history_path = None;
    let mut smoke_repair = ad_heal::RepairKind::DuplicateTriangles;
    let mut ui = viewer_ui::ViewerUi::default();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    // View settings first, so command-line options still win. Smoke runs
    // never read or write the owner's file (only --view-settings).
    let smoke_run = argv.iter().any(|a| a.starts_with("--smoke"));
    // ADR-0076 P9.2: a smoke's own data folder (crash report, session).
    if let Some(i) = argv.iter().position(|a| a == "--data-folder") {
        data_dir::choose(PathBuf::from(
            argv.get(i + 1).ok_or("--data-folder needs a folder")?,
        ));
    }
    // ADR-0076 P9.2: logs kept within 20 files / 50 MB, a crash report on a
    // main-thread panic, and a session marker that tells the next start this
    // run did not exit (not in smoke runs unless they chose a data folder).
    let mut session = None;
    let mut previous_crash = None;
    let mut recovery_found = Vec::new();
    let mut autosave_folder = None;
    if (!smoke_run || data_dir::chosen())
        && let Some(data) = data_dir::root()
    {
        let logs = data.join("logs");
        let _ = std::fs::create_dir_all(&logs);
        match log::prune(&logs, 20, 50 << 20) {
            Ok(0) => {}
            Ok(removed) => eprintln!("logs_pruned removed={removed}"),
            Err(error) => eprintln!("logs_prune_failed error={error}"),
        }
        crash::install(logs.clone());
        let (marker, previous) = crash::begin(&data, &logs);
        session = marker;
        previous_crash = previous;
        // ADR-0076 P9.3: copies of unsaved edits left by runs that did not
        // exit (their session marker is gone), and this run's own folder.
        let root = data.join("recovery");
        let own = recovery::session_folder(&root);
        recovery_found = recovery::find(&root, &own, |pid| {
            data.join(format!("session-{pid}.lock")).exists()
        });
        if let Some(found) = recovery_found.first() {
            eprintln!(
                "recovery_found copies={} newest={} revision={}",
                recovery_found.len(),
                found.manifest.name,
                found.manifest.revision
            );
        }
        autosave_folder = Some(own);
    }
    // ADR-0076 P9.1: the program's files move from the system disk to
    // `data\` next to the program, once (not in smoke runs).
    let mut data_moved = None;
    if !smoke_run
        && let (Some(old), Some(new)) = (data_dir::legacy(), data_dir::root())
        && old != new
    {
        match data_dir::migrate(&old, &new) {
            Ok(0) => {}
            Ok(moved) => {
                eprintln!("data_moved files={moved} to={}", new.display());
                data_moved = Some(new);
            }
            Err(error) => eprintln!("data_move_failed error={error}"),
        }
    }
    let view_settings_path = argv
        .iter()
        .position(|a| a == "--view-settings")
        .map(|i| {
            argv.get(i + 1)
                .map(PathBuf::from)
                .ok_or("--view-settings needs a file path")
        })
        .transpose()?
        .or_else(|| {
            if smoke_run {
                None
            } else {
                viewer_ui::view_settings::default_path()
            }
        });
    let mut view_warnings = Vec::new();
    let mut restore_skybox = None;
    if let Some(path) = view_settings_path.as_ref() {
        let (value, warnings) = viewer_ui::view_settings::load(path);
        view_warnings.extend(warnings);
        if let Some(value) = value {
            restore_skybox = ui.apply_view_settings(&value, &mut view_warnings);
        }
        eprintln!(
            "view_settings_loaded warnings={} floor={:?} environment={} wireframe={} tab={:?} skybox={}",
            view_warnings.len(),
            ui.floor.map(|f| f.label()),
            ui.environment.label(),
            ui.wireframe,
            ui.tab,
            restore_skybox.is_some()
        );
    }
    let mut smoke_view_change = false;
    let mut initial_view = None;
    let mut smoke_work_tree = false;
    let mut smoke_select = false;
    let mut smoke_freeze = false;
    let mut smoke_agent = false;
    let mut smoke_motion = false;
    // ADR-0049 updates. The updater passes these on to the restarted
    // program so that a smoke run keeps using its own files.
    let mut updates = updates::Updates::default();
    let mut smoke_update = false;
    let mut update_ok_file = None;
    let mut exit_after_start = false;
    let mut updated = (None, None);
    let mut update_failed = None;
    for key in [
        "--view-settings",
        "--history",
        "--bindings",
        "--updates-root",
    ] {
        if let Some(i) = argv.iter().position(|a| a == key)
            && let Some(value) = argv.get(i + 1)
        {
            updates.restart_args.extend([key.to_owned(), value.clone()]);
        }
    }
    let mut restore_cycles = 0u32;
    let mut args = argv.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--require-validation" => validation = true,
            "--pbr" => ui.lighting.mode = ad_render_vulkan::lighting::ShadingMode::DirectPbr,
            "--no-mr-maps" => ui.mr_maps = false,
            "--no-normal-maps" => ui.normal_maps = false,
            "--no-ao-maps" => ui.ao_maps = false,
            "--no-emission" => ui.emission = false,
            "--smoke" => {
                smoke = true;
                validation = true;
            }
            "--smoke-cycles" => {
                restore_cycles = args
                    .next()
                    .and_then(|n| n.parse::<u32>().ok())
                    .filter(|n| (1..=50).contains(n))
                    .ok_or("--smoke-cycles needs a number from 1 to 50")?;
            }
            "--open" => {
                initial_path = Some(PathBuf::from(args.next().ok_or("--open needs a GLB path")?))
            }
            "--smoke-import" => {
                initial_path = Some(PathBuf::from(
                    args.next().ok_or("--smoke-import needs a GLB path")?,
                ));
                smoke_import = true;
                smoke = true;
                validation = true;
            }
            "--smoke-bad" => {
                smoke_bad = Some(PathBuf::from(
                    args.next().ok_or("--smoke-bad needs a damaged GLB path")?,
                ))
            }
            "--smoke-edit" => smoke_edit = true,
            "--smoke-morph" => smoke_morph = true,
            "--smoke-modes" => smoke_modes = true,
            "--smoke-pose" => smoke_pose = true,
            "--smoke-focus" => smoke_focus = true,
            "--smoke-scan" => smoke_scan = true,
            "--smoke-cards" => smoke_cards = true,
            "--smoke-move-to" => {
                let value = args.next().ok_or("--smoke-move-to needs X,Y")?;
                let (x, y) = value.split_once(',').ok_or("--smoke-move-to needs X,Y")?;
                smoke_move = Some((
                    x.trim()
                        .parse::<i32>()
                        .map_err(|_| "--smoke-move-to needs X,Y")?,
                    y.trim()
                        .parse::<i32>()
                        .map_err(|_| "--smoke-move-to needs X,Y")?,
                ));
            }
            // ADR-0076 P9.1: graphics choices for one run (not saved).
            "--vsync" => {
                let value = args.next().ok_or("--vsync needs on or off")?;
                vsync_arg = Some(match value.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err("--vsync needs on or off".into()),
                });
            }
            "--card" => {
                let value = args
                    .next()
                    .ok_or("--card needs discrete, integrated or a name")?;
                card_arg = Some(match value.as_str() {
                    "discrete" => ad_render_vulkan::presentation::CardChoice::Discrete,
                    "integrated" => ad_render_vulkan::presentation::CardChoice::Integrated,
                    name => ad_render_vulkan::presentation::CardChoice::Named(name.to_owned()),
                });
            }
            // ADR-0075: open in a mode (smoke runs of animated scenes).
            "--mode" => {
                let name = args.next().ok_or("--mode needs basic, rig or animation")?;
                start_mode = Some(
                    viewer_ui::Mode::ALL
                        .into_iter()
                        .filter(|m| *m != viewer_ui::Mode::Compare)
                        .find(|m| m.key() == name)
                        .ok_or("--mode needs basic, rig or animation")?,
                );
            }
            "--smoke-clear" => smoke_clear = true,
            "--smoke-clear-fault" => smoke_clear_fault = true,
            "--smoke-place" => {
                smoke_edit = true;
                smoke_place = true;
            }
            "--smoke-object" => {
                smoke_edit = true;
                smoke_object = true;
            }
            "--measure-compare-add" => measure_paths.push(PathBuf::from(
                args.next()
                    .ok_or("--measure-compare-add needs a GLB path")?,
            )),
            "--smoke-compare-add" => smoke_compare.push(PathBuf::from(
                args.next().ok_or("--smoke-compare-add needs a GLB path")?,
            )),
            "--smoke-guard" => smoke_guard = 1,
            "--smoke-overwrite" => smoke_overwrite = true,
            "--smoke-queue" => smoke_queue = true,
            "--environment-light" => {
                ui.environment_light = true;
                ui.environment_strength = args
                    .next()
                    .and_then(|n| n.parse::<f32>().ok())
                    .filter(|s| {
                        ad_render_vulkan::sky::EnvironmentLight::preset(ui.environment, *s).valid()
                    })
                    .ok_or("--environment-light needs a strength from 0 to 2")?;
            }
            "--lamp-off" => ui.lighting.enabled = false,
            "--bindings" => {
                bindings_arg = Some(PathBuf::from(
                    args.next().ok_or("--bindings needs a file path")?,
                ))
            }
            "--smoke-input" => smoke_input = true,
            "--data-folder" => {
                args.next();
            }
            "--smoke-crash" => smoke_crash = true,
            "--smoke-recover" => smoke_recover = true,
            "--view-settings" => {
                args.next();
            }
            "--smoke-view-change" => smoke_view_change = true,
            "--smoke-work-tree" => smoke_work_tree = true,
            "--smoke-select" => smoke_select = true,
            "--smoke-freeze" => smoke_freeze = true,
            "--smoke-agent" => smoke_agent = true,
            "--smoke-motion" => smoke_motion = true,
            "--channel" => {
                ui.channel = args
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .and_then(|i| ad_render_vulkan::lighting::Channel::ALL.get(i).copied())
                    .ok_or("--channel needs a channel number from 0")?;
            }
            "--wireframe" => ui.wireframe = true,
            "--no-shadows" => ui.shadows = false,
            "--helpers" => {
                ui.show_axes = true;
                ui.show_bounds = true;
            }
            "--light-preset" => {
                let preset = args
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .and_then(|i| lamp::LightPreset::ALL.get(i).copied())
                    .ok_or("--light-preset needs a preset number from 0")?;
                preset.apply(&mut ui.lighting);
            }
            "--lamp" => {
                // AZIMUTH,ELEVATION[,R,G,B] in degrees and 0..1 colour.
                let value = args
                    .next()
                    .ok_or("--lamp needs AZIMUTH,ELEVATION[,R,G,B]")?;
                let parts: Vec<f32> = value
                    .split(',')
                    .map(|p| p.trim().parse::<f32>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| "--lamp needs numbers")?;
                let (Some(&azimuth), Some(&elevation)) = (parts.first(), parts.get(1)) else {
                    return Err("--lamp needs AZIMUTH,ELEVATION[,R,G,B]".into());
                };
                ui.lighting.direction = lamp::from_angles(azimuth, elevation);
                if let [_, _, r, g, b] = parts[..] {
                    ui.lighting.color = [r, g, b];
                }
                if !ui.lighting.valid() {
                    return Err("--lamp values out of range".into());
                }
            }
            "--skybox" => {
                let path = args
                    .next()
                    .ok_or("--skybox needs a PNG/JPEG panorama path")?;
                pending_skybox = Some(skybox::load(std::path::Path::new(&path), ui.skybox_width)?);
            }
            "--camera-view" => {
                let name = args.next().ok_or("--camera-view needs a view name")?;
                initial_view = Some(
                    camera::View::ALL
                        .into_iter()
                        .find(|v| v.label().eq_ignore_ascii_case(&name))
                        .ok_or(
                            "--camera-view needs Front, Back, Left, Right, Top, Bottom or 3/4",
                        )?,
                );
            }
            "--skybox-width" => {
                ui.skybox_width = args
                    .next()
                    .and_then(|n| n.parse::<u32>().ok())
                    .filter(|w| ad_render_vulkan::ibl::WIDTHS.contains(w))
                    .ok_or("--skybox-width needs 2048, 4096 or 8192")?;
            }
            "--environment" => {
                ui.environment = args
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .and_then(|i| ad_render_vulkan::sky::Environment::ALL.get(i).copied())
                    .ok_or("--environment needs a preset number from 0")?;
            }
            "--floor-theme" => {
                let value = args
                    .next()
                    .ok_or("--floor-theme needs a theme number or none")?;
                ui.floor = match value.as_str() {
                    "none" => None,
                    n => Some(
                        n.parse::<usize>()
                            .ok()
                            .and_then(|i| ad_render_vulkan::grid::FloorTheme::ALL.get(i).copied())
                            .ok_or("--floor-theme needs a theme number from 0 or none")?,
                    ),
                };
            }
            "--history" => {
                history_path = Some(PathBuf::from(
                    args.next().ok_or("--history needs a file path")?,
                ))
            }
            "--update-feed" => {
                updates.feed = ad_update::Feed::Local(PathBuf::from(
                    args.next().ok_or("--update-feed needs a folder")?,
                ))
            }
            "--updates-root" => {
                updates.root = Some(PathBuf::from(
                    args.next().ok_or("--updates-root needs a folder")?,
                ))
            }
            "--smoke-update" => smoke_update = true,
            "--update-ok-file" => {
                update_ok_file = Some(PathBuf::from(
                    args.next().ok_or("--update-ok-file needs a path")?,
                ))
            }
            "--updated-from" => updated.0 = args.next(),
            "--updated-to" => updated.1 = args.next(),
            "--update-failed" => update_failed = args.next(),
            "--exit-after-start" => exit_after_start = true,
            "--smoke-repair" => {
                smoke_repair = match args.next().as_deref() {
                    Some("g001") => ad_heal::RepairKind::DegenerateTriangles,
                    Some("g002") => ad_heal::RepairKind::DuplicateTriangles,
                    Some("g003") => ad_heal::RepairKind::UnusedVertices,
                    Some("g012") => ad_heal::RepairKind::DuplicateVertices,
                    Some("g004") => ad_heal::RepairKind::MissingNormals,
                    Some("g005") => ad_heal::RepairKind::ZeroNormals,
                    _ => {
                        return Err(
                            "--smoke-repair needs g001, g002, g003, g004, g005 or g012".into()
                        );
                    }
                }
            }
            "--smoke-save" => {
                smoke_save = Some(PathBuf::from(
                    args.next()
                        .ok_or("--smoke-save needs an owned output directory")?,
                ))
            }
            "--smoke-gpu-fault" => {
                smoke_gpu_fault = Some(
                    args.next()
                        .ok_or("--smoke-gpu-fault needs upload or wait")?
                        .parse::<SceneFault>()?,
                )
            }
            "--help" => {
                println!(
                    "AssetDoctorRTPT [--require-validation] [--pbr] [--no-mr-maps] [--no-normal-maps] [--no-ao-maps] [--no-emission] [--open model.glb] [--smoke] [--smoke-import model.glb --smoke-bad bad.glb [--smoke-edit [--smoke-save dir]] [--smoke-gpu-fault upload|wait]]"
                );
                return Ok(());
            }
            _ => return Err(format!("Unknown argument: {arg}").into()),
        }
    }
    if smoke_guard > 0 && (!smoke_edit || smoke_save.is_some()) {
        return Err("--smoke-guard requires --smoke-edit without --smoke-save".into());
    }
    if smoke_save.is_some() && !smoke_edit {
        return Err("--smoke-save requires --smoke-edit".into());
    }
    if (smoke_gpu_fault.is_some() || smoke_edit) && (!smoke_import || smoke_bad.is_none()) {
        return Err("--smoke-gpu-fault/--smoke-edit require --smoke-import and --smoke-bad".into());
    }
    // With --smoke-edit the injected GPU failure targets the first edit, not a re-import.
    let (smoke_gpu_fault, edit_fault) = if smoke_edit {
        (None, smoke_gpu_fault)
    } else {
        (smoke_gpu_fault, None)
    };
    let smoke_good = smoke_gpu_fault.and(initial_path.clone());
    let event_loop = EventLoop::new()?;
    // ADR-0043: smoke runs never read or write the owner's bindings file.
    let bindings_path = bindings_arg.or_else(|| if smoke { None } else { input::default_path() });
    if let Some(path) = bindings_path.as_ref() {
        let (bindings, warnings) = input::load(path);
        eprintln!(
            "input_loaded warnings={} toggle_floor={} orbit={}",
            warnings.len(),
            bindings.describe(input::Action::ToggleFloor),
            bindings.describe(input::Action::Orbit)
        );
        if !warnings.is_empty() {
            ui.set_status(format!("Управление: {}", warnings.join("; ")), true);
        }
        // An older file moved to the new mouse layout: write it back.
        ui.bindings_changed = bindings.migrated;
        ui.bindings = bindings;
    }
    // Program log file, when the owner turned it on (never in smoke runs).
    if ui.log_to_file && view_settings_path.is_some() {
        match log::write_to(log::default_folder()) {
            Ok(path) => eprintln!("log_file path_set={}", path.is_some()),
            Err(error) => view_warnings.push(format!("журнал не пишется в файл: {error}")),
        }
    } else {
        ui.log_to_file = false;
    }
    if !view_warnings.is_empty() {
        ui.set_status(
            format!("Настройки вида: {}", view_warnings.join("; ")),
            true,
        );
    }
    let view_saved = ui.view_settings();
    let (skybox_job, skybox_restore_on) = match restore_skybox {
        Some((path, on)) if pending_skybox.is_none() => {
            (Some(skybox::spawn(path, ui.skybox_width)), Some(on))
        }
        _ => (None, None),
    };
    // ADR-0076 P9.1: downloaded updates go to `data\updates` too.
    if updates.root.is_none() && !smoke_run {
        updates.root = data_dir::root().map(|root| root.join("updates"));
    }
    if let Some(previous) = previous_crash {
        ui.previous_crash = Some(previous.report);
    }
    if let Some(found) = recovery_found.first() {
        ui.recovery = Some(viewer_ui::RecoveryOffer::of(found));
    }
    if let Some(folder) = data_moved {
        ui.set_status(
            format!("Настройки и журналы перенесены в {}", folder.display()),
            false,
        );
    }
    // ADR-0075: `--mode` wins over the saved mode.
    if let Some(mode) = start_mode {
        ui.work = mode;
    }
    if let Some(vsync) = vsync_arg {
        ui.vsync = vsync;
    }
    if let Some(card) = card_arg {
        ui.card = card;
    }
    let mut app = App {
        renderer: None,
        window: None,
        error: None,
        validation,
        smoke: smoke.then_some(SmokeStage::Initial),
        started: Instant::now(),
        resize_events: 0,
        saw_resize: false,
        saw_minimized: false,
        saw_restore: false,
        gpu_skin_checked: false,
        restore_cycles,
        smoke_budget: Duration::from_secs(20 + 2 * u64::from(restore_cycles)),
        minimized_frame_baseline: None,
        close_requested: false,
        suspended: false,
        closed: false,
        imports: new_imports(),
        importing: false,
        current: None,
        playback: rig_playback::Playback::new(),
        fit_worker: joint_fit::new_worker(),
        camera: Camera::default(),
        mouse: None,
        mouse_drag: None,
        bindings_path,
        view_settings_path,
        view_saved,
        view_pending: None,
        skybox_restore_on,
        smoke_view_change,
        overrides_key: None,
        smoke_work_tree,
        object_drag: None,
        press_right: None,
        pick_cache: None,
        applied_window_mode: (viewer_ui::WindowMode::Normal, false),
        updates,
        update_ok_file,
        exit_after_start,
        exit_for_update: false,
        hover_request: None,
        press: None,
        press_mods: input::Mods::NONE,
        marquee: None,
        frozen_on: None,
        smoke_freeze,
        agent: None,
        agent_registry: std::sync::Arc::new(agent::registry()),
        agent_endpoint: None,
        agent_conn: None,
        agent_tasks: Vec::new(),
        agent_task_seq: 0,
        smoke_agent: None,
        smoke_agent_wanted: smoke_agent,
        edit_actor: history::Actor::Owner,
        edit_note: None,
        last_publish: None,
        agent_edit: None,
        agent_preview: None,
        agent_keys: std::collections::VecDeque::new(),
        agent_queue: None,
        agent_seen: None,
        agent_preview_seq: 0,
        agent_handoff: None,
        bone_map_key: None,
        motions: motion_ui::new_motions(),
        motion: None,
        motion_running: false,
        agent_motion: None,
        smoke_motion: u8::from(smoke_motion),
        smoke_select,
        initial_view,
        smoke_input,
        input_smoke_done: false,
        cursor: None,
        modifiers: ModifiersState::default(),
        initial_path,
        smoke_import,
        smoke_bad,
        expected_tag: None,
        compare: compare::Compare::new(),
        parked: None,
        compare_toggle: false,
        compare_show: None,
        compare_remove: None,
        pending_drops: Vec::new(),
        pending_add_dialog: false,
        compare_arrangement: None,
        compare_same_height: None,
        compare_fit: false,
        compare_cameras: (0..compare::SLOTS).map(|_| Camera::default()).collect(),
        compare_submode: None,
        compare_sync: None,
        compare_drag_slot: None,
        compare_cells: Vec::new(),
        free_preview: None,
        free_turning: None,
        compare_free_reset: false,
        compare_picks: std::collections::HashMap::new(),
        compare_pose_picks: std::collections::HashMap::new(),
        compare_clips: (0..compare::SLOTS)
            .map(|_| CompareClip::default())
            .collect(),
        compare_clip: None,
        compare_play_all: None,
        compare_hide: None,
        compare_solo: None,
        compare_show_all: false,
        compare_open_basic: None,
        compare_highlight: None,
        basic_posed: false,
        compare_shown_pose: vec![None; compare::SLOTS],
        smoke_compare,
        compare_smoke: None,
        smoke_morph,
        morph_smoke: None,
        smoke_modes,
        smoke_move,
        scale_changes: 0,
        modes_smoke: None,
        smoke_pose,
        pose_smoke: None,
        smoke_crash,
        session,
        autosaves: recovery::new_autosaves(),
        scan: None,
        scans: scan::new_scans(),
        scan_running: None,
        smoke_scan: u8::from(smoke_scan),
        exports: card_export::new_exports(),
        exporting: false,
        smoke_cards: u8::from(smoke_cards),
        pictures: snapshot::new_pictures(),
        picture_asked: None,
        picture_last: None,
        history_appended: 0,
        model_history_for: None,
        autosave_folder,
        autosaved: None,
        autosave_seen: None,
        autosave_last: None,
        recovery_found,
        recovering: None,
        restored_from: None,
        smoke_recover,
        smoke_clear: smoke_clear.then_some(0),
        smoke_clear_fault,
        measure: (!measure_paths.is_empty()).then(|| measure::Measure::new(measure_paths)),
        measure_status: None,
        stats_cache: Default::default(),
        compare_last_click: None,
        pose_empty_click: None,
        scale_wheel_until: None,
        failed_replacement_preserved: false,
        smoke_gpu_fault,
        smoke_good,
        gpu_fault_armed: false,
        gpu_fault_preserved: false,
        edits: new_edits(),
        editing: false,
        edit_busy: String::new(),
        edit_started: Instant::now(),
        pending_guard: None,
        pending_save: false,
        pending_overwrite: false,
        pending_skybox_choose: false,
        pending_skybox_folder: false,
        last_view: (1, 1),
        model_preview: None,
        focus: None,
        smoke_focus: u8::from(smoke_focus),
        model_pending: false,
        model_turning: None,
        smoke_place,
        smoke_object,
        place_smoke_done: false,
        skybox_job,
        pending_skybox,
        working_path: None,
        pending_path: None,
        overwrite_confirmed: None,
        queue: None,
        pending_queue_start: false,
        pending_queue_stop: false,
        smoke_queue,
        queue_smoke_done: false,
        history: history_path
            .or_else(|| {
                if smoke {
                    None
                } else {
                    history::History::default_path()
                }
            })
            .map(|path| {
                let session = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos() as u64);
                history::History::at(path, session)
            }),
        pending_preview: None,
        smoke_edit,
        edit_fault,
        edit_queue: VecDeque::new(),
        edit_mesh: None,
        edit_fault_expected: false,
        edit_smoke_done: false,
        saves: new_saves(),
        saving: false,
        confirmed: None,
        after_save: None,
        save_smoke: smoke_save.map(|dir| (dir, 0)),
        overwrite_smoke: smoke_overwrite.then_some(0),
        smoke_guard,
        smoke_repair,
        ui,
    };
    app.start_updates(smoke_update, updated, update_failed, smoke_run);
    event_loop.run_app(&mut app)?;
    if let Some(error) = app.error {
        return Err(error.into());
    }
    // R3/R13: automation reads a measurement that did not pass — or never
    // wrote its result — as a failure.
    let status = app
        .measure_status
        .or(app.measure.as_ref().map(|_| measure::Status::Incomplete));
    if let Some(status) = status
        && status != measure::Status::Passed
    {
        return Err(format!("Compare measurement result: {status:?}").into());
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Asset Doctor startup/runtime error: {error}");
        if !std::env::args().any(|arg| {
            matches!(
                arg.as_str(),
                "--smoke" | "--smoke-import" | "--measure-compare-add"
            )
        }) {
            native::show_error(&error.to_string());
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod route_tests {
    use super::opens_in_basic;

    #[test]
    fn a_single_model_replaces_unless_auto_compare_is_on() {
        // Nothing open: Basic either way.
        assert!(opens_in_basic(false, false, 1, false, false));
        assert!(opens_in_basic(false, false, 1, false, true));
        // A model open: replaced with «авто-Compare» off, to Compare with it on.
        assert!(opens_in_basic(false, true, 1, false, false));
        assert!(!opens_in_basic(false, true, 1, false, true));
        // Several files, Compare open or a load running: Compare / queue.
        assert!(!opens_in_basic(false, true, 2, false, false));
        assert!(!opens_in_basic(true, true, 1, false, false));
        assert!(!opens_in_basic(false, false, 1, true, false));
    }
}
