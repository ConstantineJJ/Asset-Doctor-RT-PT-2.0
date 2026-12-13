//! ADR-0076 P9.6: where and how large the window opens, given the monitors
//! connected now. Pure arithmetic on physical pixels, so it is tested
//! without a window.
use crate::viewer_ui::WindowPlace;

/// The first-start size in logical pixels (physical = this × the monitor's
/// scale), as the window had at 100 % before.
pub const DEFAULT_LOGICAL: (f64, f64) = (1200., 760.);
/// The smallest window in logical pixels.
pub const MIN_LOGICAL: (f64, f64) = (320., 240.);

/// One connected monitor: its place on the desktop and size in physical
/// pixels and its scale (1.0 = 100 %, 1.5 = 150 %).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}
impl Screen {
    fn contains(&self, (x, y): (i32, i32)) -> bool {
        (i64::from(self.x)..i64::from(self.x) + i64::from(self.width)).contains(&i64::from(x))
            && (i64::from(self.y)..i64::from(self.y) + i64::from(self.height))
                .contains(&i64::from(y))
    }
}

/// The window to create: inner size in physical pixels, and its outer
/// position (None: Windows places it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fitted {
    pub width: u32,
    pub height: u32,
    pub position: Option<(i32, i32)>,
    pub maximized: bool,
    /// The saved size was converted for a monitor of another scale.
    pub rescaled: bool,
    /// The size or position was moved inside the monitor.
    pub clamped: bool,
}

/// A saved place on the monitor it stood on (the one holding a point just
/// inside its top-left corner), else the default size on the primary
/// monitor (or the first one). A size saved at another scale is converted;
/// a window larger than its monitor shrinks to 90 % of it and is moved inside it,
/// so its title bar is always reachable.
pub fn fit(place: Option<WindowPlace>, screens: &[Screen], primary: Option<usize>) -> Fitted {
    let home = primary
        .and_then(|i| screens.get(i))
        .or_else(|| screens.first())
        .copied();
    let shrink = |width: f64, height: f64, screen: Option<Screen>| {
        let scale = screen.map_or(1., |s| s.scale.clamp(0.5, 8.));
        let (min_w, min_h) = (MIN_LOGICAL.0 * scale, MIN_LOGICAL.1 * scale);
        // A window that does not fit takes 90 % of its monitor, so the
        // frame, the title bar and the taskbar stay visible around it.
        let (max_w, max_h) = screen.map_or((16_384., 16_384.), |s| {
            let (w, h) = (f64::from(s.width), f64::from(s.height));
            let over = width > w || height > h;
            let room = if over { 0.9 } else { 1. };
            ((w * room).max(min_w), (h * room).max(min_h))
        });
        let w = width.clamp(min_w, max_w);
        let h = height.clamp(min_h, max_h);
        (
            w.round() as u32,
            h.round() as u32,
            (w - width).abs() > 0.5 || (h - height).abs() > 0.5,
        )
    };
    let Some(place) = place.filter(WindowPlace::valid) else {
        let scale = home.map_or(1., |s| s.scale.clamp(0.5, 8.));
        // The first window takes at most 90 % of its monitor.
        let (w, h) = (DEFAULT_LOGICAL.0 * scale, DEFAULT_LOGICAL.1 * scale);
        let (w, h) = match home {
            Some(s) => (
                w.min(f64::from(s.width) * 0.9),
                h.min(f64::from(s.height) * 0.9),
            ),
            None => (w, h),
        };
        let (width, height, _) = shrink(w, h, home);
        return Fitted {
            width,
            height,
            position: None,
            maximized: false,
            rescaled: false,
            clamped: false,
        };
    };
    let corner = (place.x.saturating_add(40), place.y.saturating_add(20));
    let on = screens.iter().copied().find(|s| s.contains(corner));
    let target = on.or(home);
    let saved_scale = f64::from(place.scale_percent) / 100.;
    let factor = match target {
        Some(s) if place.scale_percent > 0 && (s.scale - saved_scale).abs() > 1e-3 => {
            s.scale.clamp(0.5, 8.) / saved_scale
        }
        _ => 1.,
    };
    let (width, height, shrunk) = shrink(
        f64::from(place.width) * factor,
        f64::from(place.height) * factor,
        target,
    );
    let mut clamped = shrunk;
    let position = on.map(|s| {
        let right = i64::from(s.x) + i64::from(s.width) - i64::from(width);
        let bottom = i64::from(s.y) + i64::from(s.height) - i64::from(height);
        let x = i64::from(place.x).min(right).max(i64::from(s.x));
        let y = i64::from(place.y).min(bottom).max(i64::from(s.y));
        clamped |= x != i64::from(place.x) || y != i64::from(place.y);
        (x as i32, y as i32)
    });
    Fitted {
        width,
        height,
        position,
        maximized: place.maximized,
        rescaled: factor != 1.,
        clamped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(x: i32, y: i32, width: u32, height: u32, scale: f64) -> Screen {
        Screen {
            x,
            y,
            width,
            height,
            scale,
        }
    }
    fn place(x: i32, y: i32, width: u32, height: u32, scale_percent: u16) -> WindowPlace {
        WindowPlace {
            x,
            y,
            width,
            height,
            maximized: false,
            scale_percent,
        }
    }

    #[test]
    fn the_first_window_is_sized_in_logical_pixels_and_fits_its_monitor() {
        let hd = [screen(0, 0, 1920, 1080, 1.)];
        let f = fit(None, &hd, Some(0));
        assert_eq!((f.width, f.height, f.position), (1200, 760, None));
        let uhd = [screen(0, 0, 3840, 2160, 2.)];
        let f = fit(None, &uhd, Some(0));
        assert_eq!((f.width, f.height), (2400, 1520));
        // A small 150 % laptop screen: at most 90 % of it.
        let laptop = [screen(0, 0, 1366, 768, 1.5)];
        let f = fit(None, &laptop, Some(0));
        assert_eq!((f.width, f.height), (1229, 691));
        // No monitor reported at all: the old size.
        let f = fit(None, &[], None);
        assert_eq!((f.width, f.height), (1200, 760));
    }

    #[test]
    fn a_saved_place_comes_back_as_it_was_on_the_same_monitor() {
        let screens = [screen(0, 0, 2560, 1440, 1.25)];
        let f = fit(Some(place(60, 80, 1500, 900, 125)), &screens, Some(0));
        assert_eq!((f.width, f.height, f.position), (1500, 900, Some((60, 80))));
        assert!(!f.rescaled && !f.clamped);
        // Saved before the scale was recorded (P9.1 files): kept as is.
        let f = fit(Some(place(60, 80, 1500, 900, 0)), &screens, Some(0));
        assert_eq!((f.width, f.height, f.rescaled), (1500, 900, false));
    }

    #[test]
    fn a_monitor_whose_scale_changed_keeps_the_window_s_logical_size() {
        // Saved at 100 %, the monitor is now at 150 %.
        let screens = [screen(0, 0, 3840, 2160, 1.5)];
        let f = fit(Some(place(100, 100, 1200, 800, 100)), &screens, Some(0));
        assert_eq!(
            (f.width, f.height, f.position),
            (1800, 1200, Some((100, 100)))
        );
        assert!(f.rescaled && !f.clamped);
    }

    #[test]
    fn a_window_larger_than_its_monitor_shrinks_and_moves_inside_it() {
        // Saved on a 4K monitor, the desktop is now 1920 × 1080.
        let screens = [screen(0, 0, 1920, 1080, 1.)];
        let f = fit(Some(place(1000, 500, 3000, 1800, 100)), &screens, Some(0));
        assert_eq!(
            (f.width, f.height, f.position),
            (1728, 972, Some((192, 108)))
        );
        assert!(f.clamped);
        // Near the right edge: moved left so all of it is on the monitor.
        let f = fit(Some(place(1700, 900, 800, 600, 100)), &screens, Some(0));
        assert_eq!(f.position, Some((1120, 480)));
    }

    #[test]
    fn a_window_on_a_disconnected_monitor_opens_on_the_primary_one() {
        // It stood on a second monitor to the left that is gone now.
        let screens = [
            screen(0, 0, 1920, 1080, 1.),
            screen(1920, 0, 2560, 1440, 1.5),
        ];
        let f = fit(Some(place(-1800, 100, 1600, 1000, 100)), &screens, Some(0));
        assert_eq!((f.width, f.height, f.position), (1600, 1000, None));
        // A second monitor at another scale, still there: the place and the
        // size at that monitor's scale.
        let f = fit(Some(place(2000, 100, 1500, 900, 150)), &screens, Some(0));
        assert_eq!(
            (f.width, f.height, f.position),
            (1500, 900, Some((2000, 100)))
        );
        // A monitor above the primary one (negative y).
        let screens = [
            screen(0, 0, 1920, 1080, 1.),
            screen(0, -1440, 2560, 1440, 1.),
        ];
        let f = fit(Some(place(100, -1300, 1200, 800, 100)), &screens, Some(0));
        assert_eq!(f.position, Some((100, -1300)));
    }

    #[test]
    fn extreme_values_stay_inside_the_window_limits() {
        let tiny = [screen(0, 0, 400, 300, 2.)];
        // The minimum is 320 × 240 logical even where the monitor is smaller.
        let f = fit(Some(place(0, 0, 400, 300, 100)), &tiny, Some(0));
        assert_eq!((f.width, f.height), (640, 480));
        let f = fit(Some(place(0, 0, 16_384, 16_384, 50)), &tiny, Some(0));
        assert!(f.width <= 16_384 && f.height <= 16_384);
        let odd = [screen(i32::MAX - 10, i32::MAX - 10, 5, 5, 1.)];
        let _ = fit(Some(place(32_000, 32_000, 800, 600, 100)), &odd, None);
    }
}
