//! The app's look, in GPUI: glass the window blurs what is behind it
//! through, warm grays in dark mode and white in light mode, one hairline
//! weight, a glass pill behind what is selected, settings as cards of rows
//! that each say what they do, colour kept for status, a soft blue for the
//! one main action, and its fade, rise and resize timings. See docs/ui.md.

pub mod chrome;
pub mod controls;
pub mod desktop;
pub mod focus;
pub mod glass;
pub mod icon;
pub mod instance;
pub mod login;
pub mod markdown;
pub mod menus;
pub mod motion;
pub mod placement;
pub mod report;
pub mod text_field;
pub mod theme;
pub mod tray;
pub mod updates;

use std::sync::OnceLock;

use gpui::{
    point, px, size, App, Bounds, Pixels, SharedString, Size, TitlebarOptions, Window,
    WindowBounds, WindowOptions,
};

pub use chrome::{
    caption_buttons, divider, drag_area, nav_count, nav_dot, nav_list, nav_row, page, page_strip,
    resize_handles, sidebar, sidebar_foot, sidebar_header, DividerDrag, Edge,
};
pub use controls::*;
pub use focus::{
    arrow_step, clicked, focus_handle, focus_ring, keep_focus, keyboard_focus, keyboard_moved,
    pressable, reachable, ringed, scroll_areas, scroll_into_view, scrollbar, scrolled,
    scrolled_list, tab, FocusNext, FocusPrevious, Reachable, Scrolls,
};
pub use icon::{icon, Assets, Icon, IconName};
pub use markdown::markdown;
pub use motion::{ease, fade_in, Fade, Glide, Grow, FADE, RESIZE};
pub use placement::{Placement, Shown};
pub use text_field::{field, Field, FieldEvent, TextField};
pub use theme::{hex, rgba, Ink, Layer, Metrics, Radius, Theme, Type};

static UI_FONT: OnceLock<SharedString> = OnceLock::new();
static MONO_FONT: OnceLock<SharedString> = OnceLock::new();

/// Once, when the app starts, before a window opens: fonts, the text field's
/// keys and Tab's, and how GPUI blends over glass (`glass::blend_alpha_over`).
pub fn init(cx: &mut App) {
    glass::blend_alpha_over();
    let names: std::collections::HashSet<String> =
        cx.text_system().all_font_names().into_iter().collect();
    let pick = |candidates: &[&'static str], fallback: &'static str| -> SharedString {
        candidates
            .iter()
            .find(|c| names.contains(**c))
            .copied()
            .unwrap_or(fallback)
            .into()
    };
    let ui = if cfg!(target_os = "macos") {
        ".SystemUIFont".into()
    } else if cfg!(windows) {
        pick(&["Segoe UI Variable Text", "Segoe UI"], "Segoe UI")
    } else {
        pick(
            &[
                "Inter",
                "Noto Sans",
                "Cantarell",
                "Ubuntu",
                "DejaVu Sans",
                "Liberation Sans",
            ],
            "sans-serif",
        )
    };
    let mono = if cfg!(target_os = "macos") {
        pick(&["SF Mono"], "Menlo")
    } else if cfg!(windows) {
        pick(&["Cascadia Mono", "Consolas"], "Consolas")
    } else {
        pick(
            &[
                "JetBrains Mono",
                "Noto Sans Mono",
                "DejaVu Sans Mono",
                "Liberation Mono",
            ],
            "monospace",
        )
    };
    let _ = UI_FONT.set(ui);
    let _ = MONO_FONT.set(mono);
    text_field::bind_keys(cx);
    focus::bind_keys(cx);
}

pub fn ui_font() -> SharedString {
    UI_FONT.get().cloned().unwrap_or_else(|| {
        if cfg!(target_os = "macos") {
            ".SystemUIFont".into()
        } else {
            "sans-serif".into()
        }
    })
}

pub fn mono_font() -> SharedString {
    MONO_FONT
        .get()
        .cloned()
        .unwrap_or_else(|| "monospace".into())
}

/// A main window: glass where the system blurs behind windows
/// (`glass::window_background`, then `glass::dress` once it is open). The
/// title bar is the window's own strip along the top, over the glass: on a
/// Mac with the traffic lights over the sidebar, on Windows with caption
/// buttons the app draws (`chrome::caption_buttons`), as the system's dark
/// title bar would sit opaque above the glass. Linux keeps the system's.
///
/// It opens where `placement` says it was last ([`Placement::restore`]);
/// the first time, `width` × `height` in the middle of the main display.
pub fn window_options(
    title: &str,
    app_id: &str,
    width: f32,
    height: f32,
    min: (f32, f32),
    placement: Option<&Placement>,
    cx: &App,
) -> WindowOptions {
    let least = size(px(min.0), px(min.1));
    let (bounds, display_id) = match placement {
        Some(placement) => placement.restore(least, cx),
        None => (
            WindowBounds::Windowed(first_bounds(width, height, least, cx)),
            None,
        ),
    };
    WindowOptions {
        window_bounds: Some(bounds),
        display_id,
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_string().into()),
            appears_transparent: cfg!(any(target_os = "macos", windows)),
            traffic_light_position: cfg!(target_os = "macos").then_some(point(px(16.0), px(16.0))),
        }),
        window_min_size: Some(least),
        window_background: glass::window_background(),
        app_id: Some(app_id.to_string()),
        ..Default::default()
    }
}

/// The window the first time it opens: `width` × `height` in the middle of
/// the main display. On a small screen (1280 × 800 at 125 %, an agent's
/// display) it fits in what the taskbar or Dock leaves, a little inset.
fn first_bounds(width: f32, height: f32, min: Size<Pixels>, cx: &App) -> Bounds<Pixels> {
    let wanted = size(px(width), px(height));
    match cx.primary_display().map(|d| d.visible_bounds()) {
        Some(area) => {
            let fit = size(
                wanted.width.min(area.size.width - px(24.0)).max(min.width),
                wanted
                    .height
                    .min(area.size.height - px(48.0))
                    .max(min.height),
            );
            Bounds::centered_at(area.center(), fit)
        }
        None => Bounds::centered(None, wanted, cx),
    }
}

/// Whether the window says which version it is. Not under HELIO_UI_DEMO, so
/// a screenshot does not date with the next release: the website's badge is
/// the one place people see the version.
pub fn shows_version() -> bool {
    std::env::var_os("HELIO_UI_DEMO").is_none()
}

/// How the window names a program: "Helio 1.0.0", or the bare name where
/// [`shows_version`] says not to.
pub fn name_with_version(name: &str, version: &str) -> String {
    named(name, version, shows_version())
}

fn named(name: &str, version: &str, with_version: bool) -> String {
    if with_version {
        format!("{name} {version}")
    } else {
        name.to_string()
    }
}

/// Save the window as a PNG (automated checks). On a Mac, through
/// `screencapture` of this window alone; elsewhere unsupported.
pub fn snapshot(window: &Window, path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = HasWindowHandle::window_handle(window).map_err(|e| e.to_string())?;
        let RawWindowHandle::AppKit(h) = handle.as_raw() else {
            return Err("not an AppKit window".into());
        };
        let number: isize = unsafe {
            let view = h.ns_view.as_ptr() as *mut objc2::runtime::AnyObject;
            let win: *mut objc2::runtime::AnyObject = objc2::msg_send![view, window];
            if win.is_null() {
                return Err("the view has no window".into());
            }
            objc2::msg_send![win, windowNumber]
        };
        let out = std::process::Command::new("/usr/sbin/screencapture")
            .args(["-x", "-o", "-l", &number.to_string()])
            .arg(path)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() && path.exists() {
            Ok(())
        } else {
            Err(format!(
                "screencapture failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, path);
        Err("snapshots are taken on a Mac only".into())
    }
}

/// "⌘," on a Mac, "Ctrl+," elsewhere.
pub fn shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

/// Show or hide one window (the app keeps running): Helio's goes away while a
/// stream has the screen, as Moonlight's does.
pub fn set_window_visible(window: &Window, visible: bool) {
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(unused_imports))]
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    match handle.as_raw() {
        #[cfg(target_os = "macos")]
        RawWindowHandle::AppKit(h) => unsafe {
            let view = h.ns_view.as_ptr() as *mut objc2::runtime::AnyObject;
            let win: *mut objc2::runtime::AnyObject = objc2::msg_send![view, window];
            if win.is_null() {
                return;
            }
            // Queued on the main run loop, not done now: AppKit calls back
            // into GPUI as the window comes and goes, and GPUI is busy
            // drawing whoever asked.
            let nil: *mut objc2::runtime::AnyObject = std::ptr::null_mut();
            let sel = if visible {
                objc2::sel!(makeKeyAndOrderFront:)
            } else {
                objc2::sel!(orderOut:)
            };
            let _: () = objc2::msg_send![win, performSelectorOnMainThread: sel, withObject: nil, waitUntilDone: false];
        },
        #[cfg(windows)]
        RawWindowHandle::Win32(h) => unsafe {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetForegroundWindow, ShowWindow, SW_HIDE, SW_SHOW,
            };
            let hwnd = HWND(h.hwnd.get() as *mut core::ffi::c_void);
            let _ = ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
            if visible {
                let _ = SetForegroundWindow(hwnd);
            }
        },
        _ => {
            if visible {
                crate::desktop::bring_to_front(window);
            } else {
                window.minimize_window();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::named;

    #[test]
    fn a_screenshot_names_a_program_without_its_version() {
        assert_eq!(named("Helio", "1.0.0", true), "Helio 1.0.0");
        assert_eq!(named("Helio", "1.0.0", false), "Helio");
    }
}
