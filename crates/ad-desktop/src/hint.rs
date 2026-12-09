//! Hover hints (owner 2026-11-29): a little bolder than the interface text
//! and shown 0.1 s after the pointer stops (owner 2026-12-09; was 0.5 s).
//!
//! The bolder face is Windows' own Segoe UI Semibold, read from the system
//! fonts folder at start (never bundled or downloaded). Without it the hint
//! uses the interface font, only brighter.
use egui::{FontFamily, RichText, WidgetText};

/// Font family of the hints.
const FAMILY: &str = "hint";
const SEMIBOLD: &str = "segoe-ui-semibold";
/// Largest system font file read (Segoe UI Semibold is about 1 MB).
const MAX_FONT_BYTES: u64 = 16 << 20;
/// Hint text size, in points.
const SIZE: f32 = 14.5;

/// Installs the hint font family and the tooltip timing.
pub fn install(context: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut family = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    match semibold() {
        Some(bytes) => {
            fonts.font_data.insert(
                SEMIBOLD.to_owned(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
            family.insert(0, SEMIBOLD.to_owned());
        }
        None => eprintln!("hint_font fallback=interface"),
    }
    fonts
        .families
        .insert(FontFamily::Name(FAMILY.into()), family);
    context.set_fonts(fonts);
    context.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.1;
        style.interaction.tooltip_grace_time = 0.2;
    });
}

fn semibold() -> Option<Vec<u8>> {
    let windows = std::env::var_os("WINDIR")?;
    let path = std::path::Path::new(&windows)
        .join("Fonts")
        .join("seguisb.ttf");
    let size = std::fs::metadata(&path).ok()?.len();
    if size == 0 || size > MAX_FONT_BYTES {
        return None;
    }
    std::fs::read(path).ok()
}

/// The hint text: the bolder family, slightly larger, bright.
pub fn text(text: impl ToString) -> WidgetText {
    RichText::new(text.to_string())
        .family(FontFamily::Name(FAMILY.into()))
        .size(SIZE)
        .color(egui::Color32::from_rgb(244, 246, 250))
        .into()
}

/// `.hint(...)` / `.disabled_hint(...)` in place of egui's hover texts.
pub trait Hint {
    fn hint(self, text: impl ToString) -> Self;
    fn disabled_hint(self, text: impl ToString) -> Self;
}
impl Hint for egui::Response {
    fn hint(self, value: impl ToString) -> Self {
        self.on_hover_text(text(value))
    }
    fn disabled_hint(self, value: impl ToString) -> Self {
        self.on_disabled_hover_text(text(value))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hints_wait_a_tenth_of_a_second_and_use_their_own_family() {
        let context = egui::Context::default();
        super::install(&context);
        assert_eq!(context.global_style().interaction.tooltip_delay, 0.1);
        let out = context.run_ui(egui::RawInput::default(), |_| {});
        out.drop_without_applying_deltas();
        assert!(context.fonts(|f| {
            f.families()
                .contains(&egui::FontFamily::Name(super::FAMILY.into()))
        }));
    }
}
