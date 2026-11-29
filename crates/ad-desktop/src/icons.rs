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
}

const ALL: [(Icon, &str, &[u8]); 35] = [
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
];

/// Decoded icon textures, in `ALL` order (None if one failed to decode).
#[derive(Clone)]
pub struct Icons {
    textures: Vec<Option<egui::TextureHandle>>,
}

impl Icons {
    pub fn load(context: &egui::Context) -> Self {
        let textures = ALL
            .iter()
            .map(|(_, name, bytes)| match decode(bytes) {
                Ok(image) => Some(context.load_texture(
                    format!("icon_{name}"),
                    image,
                    egui::TextureOptions::LINEAR,
                )),
                Err(error) => {
                    eprintln!("icon_failed name={name} error={error}");
                    None
                }
            })
            .collect();
        Self { textures }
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
    }
}
