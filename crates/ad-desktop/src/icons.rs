//! The owner's UI icons (ADR-0068 §7): 96×96 RGBA PNGs bundled in the
//! executable, decoded once into egui textures. A bad bundle never stops the
//! program: the button falls back to its text.
use std::io::Cursor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// «Basic» mode (owner 2026-11-29: basic.png).
    Basic,
    Import,
    /// «Сохранить копию…» (owner 2026-11-29: the floppy disk).
    Export,
    /// «Multi Compare» mode (owner 2026-11-29: group-objects.png).
    Compare,
    /// The lamp switch and the lamp in the scene (owner 2026-11-29).
    Sun,
    /// «Лампа» menu.
    Lighting,
    /// Program mark at the top-left (owner 2026-11-29: energy-shield.png).
    Shield,
    /// «Сохранить» (owner 2026-11-29: database.png).
    Save,
    /// «Очередь ремонтов…» (owner 2026-11-29: modifier-tools.png).
    Queue,
    /// «Окружение» menu (lighting and environment together).
    Environment,
    /// «Сцена» menu.
    GridFloor,
    /// «Экспозиция» menu.
    Exposure,
    /// «SkyBox» button.
    Skybox,
    /// «Шейдинг» menu.
    Shading,
    /// «Настройки» menu.
    Settings,
    /// «Модель» menu.
    Model,
    /// Object outline switch (formerly the amoeba).
    Outline,
    /// «Вид» menu.
    View,
    /// Fixed views (front, top…) in the viewport corner.
    Views,
    /// A hidden node in Work-Tree.
    Hide,
    /// Findings in «Здоровье».
    Warning,
    /// No findings in «Здоровье».
    Ok,
    /// Program log (status bar).
    Log,
    Camera,
    Radar,
    Waypoint,
    Retopology,
    AnimationTimeline,
    Skeleton,
    Health,
    Info,
    CommandTerminal,
    Diagnostics,
    Tools,
    VersionControl,
    /// Owner 2026-12-09: «авто-Compare» switch (refresh.png from the
    /// Crimson_Minimal_Style set).
    AutoCompare,
    /// Owner 13.12: the lamp's switch in the Basic bar (26_studio_light.png
    /// from the Crimson_Minimal_Style set).
    StudioLight,
    /// Owner 14.12: the back of a finding card and the details of a repair
    /// preview (info_2.png from the Crimson_Minimal_Style set).
    Details,
    /// Owner 14.12: the mini icon of «Объём проверок» (service_log.png from
    /// the Crimson_Minimal_Neon set).
    ServiceLog,
    /// Owner 14.12: findings of every part / of the selected part only
    /// (diagnose_all_parts.png, diagnose_selected_part.png from the
    /// Crimson_Minimal_Style set).
    AllParts,
    SelectedPart,
    /// Owner 2026-12-16: freezes the selection (freeze_31_cube_select.png
    /// from the Crimson_Minimal_Neon set).
    FreezeSelection,
    /// Owner 2026-12-16: show / hide the joint gizmo (transform-gizmo.png
    /// from the Crimson_Minimal_Style set).
    TransformGizmo,
    /// Owner 2026-12-16 («иконки активней»): the motion check
    /// (animation_validation.png, Crimson_Minimal_Neon), the bone map
    /// (bone-chain.png), the scale (uniform_scale.png), clearing a
    /// selection (clear_selection.png, all Crimson_Minimal_Style) and the
    /// agents (agent_exchange.png, Crimson_Minimal_Neon).
    MotionCheck,
    BoneChain,
    UniformScale,
    ClearSelection,
    Agents,
}

const ALL: [(Icon, &str, &[u8]); 48] = [
    (
        Icon::Basic,
        "basic",
        include_bytes!("../../../assets/icons/basic.png"),
    ),
    (
        Icon::Import,
        "import",
        include_bytes!("../../../assets/icons/import.png"),
    ),
    (
        Icon::Export,
        "export",
        include_bytes!("../../../assets/icons/export.png"),
    ),
    (
        Icon::Compare,
        "group-objects",
        include_bytes!("../../../assets/icons/group-objects.png"),
    ),
    (
        Icon::Sun,
        "sun",
        include_bytes!("../../../assets/icons/sun.png"),
    ),
    (
        Icon::Lighting,
        "lighting",
        include_bytes!("../../../assets/icons/lighting.png"),
    ),
    (
        Icon::Shield,
        "energy-shield",
        include_bytes!("../../../assets/icons/energy-shield.png"),
    ),
    (
        Icon::Save,
        "database",
        include_bytes!("../../../assets/icons/database.png"),
    ),
    (
        Icon::Queue,
        "modifier-tools",
        include_bytes!("../../../assets/icons/modifier-tools.png"),
    ),
    (
        Icon::Environment,
        "environment",
        include_bytes!("../../../assets/icons/environment.png"),
    ),
    (
        Icon::GridFloor,
        "grid-floor",
        include_bytes!("../../../assets/icons/grid-floor.png"),
    ),
    (
        Icon::Exposure,
        "exposure",
        include_bytes!("../../../assets/icons/exposure.png"),
    ),
    (
        Icon::Skybox,
        "skybox",
        include_bytes!("../../../assets/icons/skybox.png"),
    ),
    (
        Icon::Shading,
        "shading",
        include_bytes!("../../../assets/icons/shading.png"),
    ),
    (
        Icon::Settings,
        "settings",
        include_bytes!("../../../assets/icons/settings.png"),
    ),
    (
        Icon::Model,
        "model",
        include_bytes!("../../../assets/icons/model.png"),
    ),
    (
        Icon::Outline,
        "outline",
        include_bytes!("../../../assets/icons/outline.png"),
    ),
    (
        Icon::View,
        "view",
        include_bytes!("../../../assets/icons/view.png"),
    ),
    (
        Icon::Views,
        "views",
        include_bytes!("../../../assets/icons/views.png"),
    ),
    (
        Icon::Hide,
        "hide",
        include_bytes!("../../../assets/icons/hide.png"),
    ),
    (
        Icon::Warning,
        "warning",
        include_bytes!("../../../assets/icons/warning.png"),
    ),
    (
        Icon::Ok,
        "ok",
        include_bytes!("../../../assets/icons/ok.png"),
    ),
    (
        Icon::Log,
        "log",
        include_bytes!("../../../assets/icons/log.png"),
    ),
    (
        Icon::Camera,
        "camera",
        include_bytes!("../../../assets/icons/camera.png"),
    ),
    (
        Icon::Radar,
        "radar",
        include_bytes!("../../../assets/icons/radar.png"),
    ),
    (
        Icon::Waypoint,
        "waypoint",
        include_bytes!("../../../assets/icons/waypoint.png"),
    ),
    (
        Icon::Retopology,
        "retopology",
        include_bytes!("../../../assets/icons/retopology.png"),
    ),
    (
        Icon::AnimationTimeline,
        "animation_timeline",
        include_bytes!("../../../assets/icons/animation_timeline.png"),
    ),
    (
        Icon::Skeleton,
        "skeleton",
        include_bytes!("../../../assets/icons/skeleton.png"),
    ),
    (
        Icon::Health,
        "health",
        include_bytes!("../../../assets/icons/health.png"),
    ),
    (
        Icon::Info,
        "info",
        include_bytes!("../../../assets/icons/info.png"),
    ),
    (
        Icon::CommandTerminal,
        "command-terminal",
        include_bytes!("../../../assets/icons/command-terminal.png"),
    ),
    (
        Icon::Diagnostics,
        "diagnostics",
        include_bytes!("../../../assets/icons/diagnostics.png"),
    ),
    (
        Icon::Tools,
        "tools",
        include_bytes!("../../../assets/icons/tools.png"),
    ),
    (
        Icon::VersionControl,
        "version-control",
        include_bytes!("../../../assets/icons/version-control.png"),
    ),
    (
        Icon::AutoCompare,
        "refresh",
        include_bytes!("../../../assets/icons/refresh.png"),
    ),
    (
        Icon::StudioLight,
        "studio-light",
        include_bytes!("../../../assets/icons/studio-light.png"),
    ),
    (
        Icon::Details,
        "details",
        include_bytes!("../../../assets/icons/details.png"),
    ),
    (
        Icon::ServiceLog,
        "service-log",
        include_bytes!("../../../assets/icons/service-log.png"),
    ),
    (
        Icon::AllParts,
        "all-parts",
        include_bytes!("../../../assets/icons/all-parts.png"),
    ),
    (
        Icon::SelectedPart,
        "selected-part",
        include_bytes!("../../../assets/icons/selected-part.png"),
    ),
    (
        Icon::FreezeSelection,
        "freeze-selection",
        include_bytes!("../../../assets/icons/freeze-selection.png"),
    ),
    (
        Icon::TransformGizmo,
        "transform-gizmo",
        include_bytes!("../../../assets/icons/transform-gizmo.png"),
    ),
    (
        Icon::MotionCheck,
        "motion-check",
        include_bytes!("../../../assets/icons/motion-check.png"),
    ),
    (
        Icon::BoneChain,
        "bone-chain",
        include_bytes!("../../../assets/icons/bone-chain.png"),
    ),
    (
        Icon::UniformScale,
        "uniform-scale",
        include_bytes!("../../../assets/icons/uniform-scale.png"),
    ),
    (
        Icon::ClearSelection,
        "clear-selection",
        include_bytes!("../../../assets/icons/clear-selection.png"),
    ),
    (
        Icon::Agents,
        "agents",
        include_bytes!("../../../assets/icons/agents.png"),
    ),
];

/// Decoded icon textures, in `ALL` order (None if one failed to decode),
/// and the same icons in black and white (a switched-off state).
#[derive(Clone)]
pub struct Icons {
    textures: Vec<Option<egui::TextureHandle>>,
    greys: Vec<Option<egui::TextureHandle>>,
}

impl Icons {
    pub fn load(context: &egui::Context) -> Self {
        let mut textures = Vec::with_capacity(ALL.len());
        let mut greys = Vec::with_capacity(ALL.len());
        for (_, name, bytes) in ALL {
            match decode(bytes) {
                Ok(image) => {
                    let grey = grey(&image);
                    textures.push(Some(context.load_texture(
                        format!("icon_{name}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    )));
                    greys.push(Some(context.load_texture(
                        format!("icon_{name}_grey"),
                        grey,
                        egui::TextureOptions::LINEAR,
                    )));
                }
                Err(error) => {
                    eprintln!("icon_failed name={name} error={error}");
                    textures.push(None);
                    greys.push(None);
                }
            }
        }
        Self { textures, greys }
    }
    /// The icon in black and white, `side` points (a switched-off state).
    pub fn image_grey(&self, icon: Icon, side: f32) -> Option<egui::Image<'static>> {
        let index = ALL.iter().position(|(i, _, _)| *i == icon)?;
        self.greys.get(index)?.as_ref().map(|t| {
            egui::Image::new(egui::load::SizedTexture::new(
                t.id(),
                egui::vec2(side, side),
            ))
        })
    }
    pub fn texture(&self, icon: Icon) -> Option<egui::TextureId> {
        let index = ALL.iter().position(|(i, _, _)| *i == icon)?;
        self.textures
            .get(index)?
            .as_ref()
            .map(egui::TextureHandle::id)
    }
    /// The icon as an image of `side` points, if it decoded.
    pub fn image(&self, icon: Icon, side: f32) -> Option<egui::Image<'static>> {
        self.texture(icon)
            .map(|id| egui::Image::new(egui::load::SizedTexture::new(id, egui::vec2(side, side))))
    }
    /// A button with the icon and the text (text only if the icon is
    /// missing).
    pub fn button<'a>(
        &self,
        icon: Icon,
        side: f32,
        text: impl Into<egui::WidgetText>,
    ) -> egui::Button<'a> {
        match self.image(icon, side) {
            Some(image) => egui::Button::image_and_text(image, text),
            None => egui::Button::new(text),
        }
    }
    /// Number of icons that decoded (smoke and tests).
    pub fn loaded(&self) -> usize {
        self.textures.iter().flatten().count()
    }
}

/// The image in shades of grey (Rec. 709 luma), alpha kept.
fn grey(image: &egui::ColorImage) -> egui::ColorImage {
    let mut out = image.clone();
    for pixel in &mut out.pixels {
        let [r, g, b, a] = pixel.to_srgba_unmultiplied();
        let y = (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b))
            .round()
            .clamp(0., 255.) as u8;
        *pixel = egui::Color32::from_rgba_unmultiplied(y, y, y, a);
    }
    out
}

fn decode(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let size = reader
        .output_buffer_size()
        .ok_or("icon output size overflow")?;
    let mut pixels = vec![0; size];
    let info = reader.next_frame(&mut pixels).map_err(|e| e.to_string())?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err("icon must be 8-bit RGBA PNG".into());
    }
    pixels.truncate(info.buffer_size());
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [info.width as usize, info.height as usize],
        &pixels,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_icon_decodes_as_96px_rgba() {
        for (icon, name, bytes) in ALL {
            let image = decode(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(image.size, [96, 96], "{icon:?}");
            // Transparent corners: the icons sit on any background.
            assert_eq!(image.pixels[0].a(), 0, "{icon:?}");
        }
        let context = egui::Context::default();
        let icons = Icons::load(&context);
        assert_eq!(icons.loaded(), ALL.len());
        assert!(icons.texture(Icon::VersionControl).is_some());
        assert!(icons.image_grey(Icon::Compare, 40.).is_some());
        // Black and white: every pixel's channels are equal.
        let compare =
            decode(ALL[ALL.iter().position(|e| e.0 == Icon::Compare).unwrap()].2).unwrap();
        assert!(grey(&compare).pixels.iter().all(|p| {
            let [r, g, b, _] = p.to_srgba_unmultiplied();
            r == g && g == b
        }));
    }
}
