//! Where a window was and how big, kept so it opens there again, as asides'
//! window does (`asides-overlay`'s `window.rs`, `Placement`), and Zed keeps
//! its workspaces' bounds: GPUI's bounds on the window's display (a frame the
//! window draws itself not counted), the display's UUID, and whether it was
//! maximized or full screen.
//!
//! Opening again: on that display, as big as it was, but no smaller than the
//! window's least size nor larger than the display; the display gone (or not
//! known), as big, in the middle of the main one. On a Mac a window that
//! would open off its display (one smaller since) opens in its middle: macOS
//! does not move it back. GPUI on Windows, and the window manager on Linux,
//! keep a window on screen themselves.

use gpui::{point, px, size, App, Bounds, DisplayId, Pixels, Point, Size, Window, WindowBounds};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    /// The display's UUID, as GPUI gives it.
    pub display: Option<String>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub shown: Shown,
}

/// How the window filled its display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shown {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

/// How much of a window's top must stay on its display, on a Mac, to be
/// taken where it was: its title bar's height, and room to grab it at either
/// side.
const TITLE_BAR_KEPT: f32 = 44.0;
const SIDE_KEPT: f32 = 100.0;

impl Placement {
    /// Where `window` is now: its bounds when windowed (those it goes back
    /// to when maximized or full screen), and its display.
    pub fn of(window: &Window, cx: &App) -> Placement {
        let (bounds, shown) = match window.inner_window_bounds() {
            WindowBounds::Windowed(b) => (b, Shown::Windowed),
            WindowBounds::Maximized(b) => (b, Shown::Maximized),
            WindowBounds::Fullscreen(b) => (b, Shown::Fullscreen),
        };
        Placement {
            display: window
                .display(cx)
                .and_then(|d| d.uuid().ok())
                .map(|u| u.to_string()),
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
            shown,
        }
    }

    /// Whether a window at `at`, `window` big, on a display `screen` big
    /// (from its top left), still shows its title bar there. Only a Mac
    /// leaves a window where it cannot be seen.
    pub fn shows(at: Point<Pixels>, window: Size<Pixels>, screen: Size<Pixels>) -> bool {
        if !cfg!(target_os = "macos") {
            return true;
        }
        let (x, y, w) = (f32::from(at.x), f32::from(at.y), f32::from(window.width));
        let (sw, sh) = (f32::from(screen.width), f32::from(screen.height));
        y >= 0.0 && y <= sh - TITLE_BAR_KEPT && x + w >= SIDE_KEPT && x <= sw - SIDE_KEPT
    }

    /// Where the window opens again, and on which display (see the module's
    /// doc): `min` is the window's least size.
    pub fn restore(&self, min: Size<Pixels>, cx: &App) -> (WindowBounds, Option<DisplayId>) {
        let display = self.display.as_ref().and_then(|saved| {
            cx.displays()
                .into_iter()
                .find(|d| d.uuid().is_ok_and(|u| u.to_string() == *saved))
        });
        let room = display
            .clone()
            .or_else(|| cx.primary_display())
            .map(|d| d.bounds());
        let fit = |wanted: f32, least: Pixels, most: Option<Pixels>| {
            px(wanted
                .min(most.map_or(wanted, f32::from))
                .max(f32::from(least)))
        };
        let wanted = size(
            fit(self.width, min.width, room.map(|r| r.size.width)),
            fit(self.height, min.height, room.map(|r| r.size.height)),
        );
        let at = point(px(self.x), px(self.y));
        // In the middle of a display: in whole points, as a half point (as
        // AppKit rounds it) made the window a point taller.
        let middle = |screen: Bounds<Pixels>| {
            let half = |room: Pixels, length: Pixels| px((f32::from(room - length) / 2.0).round());
            point(
                screen.origin.x + half(screen.size.width, wanted.width),
                screen.origin.y + half(screen.size.height, wanted.height),
            )
        };
        let bounds = match (&display, room) {
            // Its own display's bounds are where it is measured from.
            (Some(_), Some(screen)) if !Placement::shows(at, wanted, screen.size) => Bounds::new(
                middle(Bounds::new(point(px(0.0), px(0.0)), screen.size)),
                wanted,
            ),
            (Some(_), _) => Bounds::new(at, wanted),
            (None, Some(screen)) => Bounds::new(middle(screen), wanted),
            (None, None) => Bounds::centered(None, wanted, cx),
        };
        let bounds = match self.shown {
            Shown::Windowed => WindowBounds::Windowed(bounds),
            Shown::Maximized => WindowBounds::Maximized(bounds),
            Shown::Fullscreen => WindowBounds::Fullscreen(bounds),
        };
        (bounds, display.map(|d| d.id()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_whose_title_bar_is_on_its_display_opens_where_it_was() {
        let (screen, window) = (size(px(1512.0), px(945.0)), size(px(1000.0), px(640.0)));
        let shows = |x: f32, y: f32| Placement::shows(point(px(x), px(y)), window, screen);
        assert!(shows(60.0, 90.0));
        // Its title bar along the bottom, or a sliver of it at either side.
        assert!(shows(-850.0, 900.0) && shows(1400.0, 0.0));
        if cfg!(target_os = "macos") {
            assert!(!shows(4000.0, 300.0));
            assert!(!shows(100.0, 940.0));
            assert!(!shows(100.0, -20.0));
            assert!(!shows(-950.0, 90.0));
        }
    }

    #[test]
    fn a_placement_without_how_it_was_shown_was_windowed() {
        let p: Placement =
            toml::from_str("display = \"x\"\nx = 1.0\ny = 2.0\nwidth = 3.0\nheight = 4.0\n")
                .expect("a placement without `shown` reads");
        assert_eq!(p.shown, Shown::Windowed);
    }
}
