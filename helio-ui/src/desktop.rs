//! What the app asks of the desktop beyond its own windows: the standard
//! About panel, staying out of the Dock (and coming back to it), and (for
//! checks) what the menu bar
//! holds. These are a Mac's: Windows and Linux draw no menu bar for a GPUI
//! window and have no Dock to stay out of, so each function says what it
//! does there.
//!
//! And bringing a window to the front, which under Wayland takes the
//! desktop's leave: an activation token (xdg-activation) for what the
//! person clicked. GPUI asks the compositor for one in the app's name,
//! from the last click in the app's own windows, and GNOME refuses it when
//! the click was in the panel: it shows a "Helio is ready" notification and
//! leaves a minimized window where it is. The panel's own token, handed to
//! the tray icon with the click, is used instead, on GPUI's own Wayland
//! connection (raw handles: GPUI's backend is libwayland's).

/// Be an app without a Dock icon or a place in the app switcher: its tray
/// icon and the windows it opens are all there is of it. GPUI makes every
/// app a regular one as it finishes launching, so this is called after
/// that, from the launch callback.
///
/// Elsewhere nothing: a window is in the taskbar while it is open and gone
/// when it closes, which is already this.
pub fn hide_from_dock() {
    #[cfg(target_os = "macos")]
    mac::hide_from_dock();
}

/// Be a regular app again, in the Dock and the app switcher: a window opened
/// by an app that was only its tray icon (see [`hide_from_dock`]).
///
/// Elsewhere nothing, as for [`hide_from_dock`].
pub fn show_in_dock() {
    #[cfg(target_os = "macos")]
    mac::show_in_dock();
}

/// Bring `window` to the front, with the keyboard. On Linux under Wayland,
/// with the activation token the tray's panel gave with the click being
/// handled, when it gave one (see the module's words); otherwise GPUI's
/// own request, which a desktop can refuse.
pub fn bring_to_front(window: &gpui::Window) {
    #[cfg(target_os = "linux")]
    if let Some(token) = linux::take_activation_token() {
        match linux::activate(window, token) {
            Ok(()) => return,
            Err(error) => tracing::debug!(error, "the panel's activation token went unused"),
        }
    }
    window.activate_window();
}

/// While the tray's event is handled, the activation token the panel gave
/// with it, for [`bring_to_front`]; `None` once it is handled.
#[cfg(target_os = "linux")]
pub(crate) fn lend_activation_token(token: Option<String>) {
    linux::lend_activation_token(token);
}

/// The system's About panel: the app's icon, `name`, `version`, and `build`
/// in brackets after it when there is one (a checkout's commit).
///
/// Elsewhere nothing: there is no menu to ask for it from; the sidebar's
/// foot and the settings say the version.
pub fn show_about(name: &str, version: &str, build: &str) {
    #[cfg(target_os = "macos")]
    mac::show_about(name, version, build);
    #[cfg(not(target_os = "macos"))]
    let _ = (name, version, build);
}

/// The menu bar as it is: a line for each menu ("Helio", "View", ...) and,
/// indented under it, each item with its key ("Hosts  ⌘1"), separators as
/// "-". For checks that the menus are the ones meant, the system's own
/// additions included. Empty where there is no menu bar.
pub fn menu_bar() -> Vec<String> {
    #[cfg(target_os = "macos")]
    return mac::menu_bar();
    #[cfg(not(target_os = "macos"))]
    Vec::new()
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::runtime::AnyObject;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSAboutPanelOptionApplicationName, NSAboutPanelOptionApplicationVersion,
        NSAboutPanelOptionVersion, NSApplication, NSApplicationActivationPolicy,
        NSEventModifierFlags, NSMenu,
    };
    use objc2_foundation::{NSDictionary, NSString};

    pub(super) fn show_in_dock() {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        if app.activationPolicy() != NSApplicationActivationPolicy::Regular {
            app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        }
    }

    pub(super) fn hide_from_dock() {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        NSApplication::sharedApplication(mtm)
            .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    }

    pub(super) fn show_about(name: &str, version: &str, build: &str) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        let (name, version, build) = (
            NSString::from_str(name),
            NSString::from_str(version),
            NSString::from_str(build),
        );
        // Said here, not left to the bundle's Info.plist: a build run
        // outside a bundle has none, and would show no version at all.
        let values: [&AnyObject; 3] = [&name, &version, &build];
        // SAFETY: the option keys are AppKit's own constants, and each takes
        // an NSString, which is what it is given.
        unsafe {
            let options = NSDictionary::from_slices(
                &[
                    NSAboutPanelOptionApplicationName,
                    NSAboutPanelOptionApplicationVersion,
                    NSAboutPanelOptionVersion,
                ],
                &values,
            );
            app.orderFrontStandardAboutPanelWithOptions(&options);
        }
        // An app without a Dock icon is not in front just because its menu
        // was used: the panel would open behind whatever is.
        app.activate();
    }

    fn lines(menu: &NSMenu, depth: usize, out: &mut Vec<String>) {
        for item in menu.itemArray().iter() {
            let indent = "  ".repeat(depth);
            if item.isSeparatorItem() {
                out.push(format!("{indent}-"));
                continue;
            }
            let mut line = format!("{indent}{}", item.title());
            let key = item.keyEquivalent().to_string();
            if !key.is_empty() {
                let mods = item.keyEquivalentModifierMask();
                let mut chord = String::new();
                for (flag, glyph) in [
                    (NSEventModifierFlags::Control, '⌃'),
                    (NSEventModifierFlags::Option, '⌥'),
                    (NSEventModifierFlags::Shift, '⇧'),
                    (NSEventModifierFlags::Command, '⌘'),
                ] {
                    if mods.contains(flag) {
                        chord.push(glyph);
                    }
                }
                line.push_str(&format!("  {chord}{}", key.to_uppercase()));
            }
            out.push(line);
            if let Some(submenu) = item.submenu() {
                lines(&submenu, depth + 1, out);
            }
        }
    }

    pub(super) fn menu_bar() -> Vec<String> {
        let mut out = Vec::new();
        if let Some(mtm) = MainThreadMarker::new() {
            if let Some(menu) = NSApplication::sharedApplication(mtm).mainMenu() {
                lines(&menu, 0, &mut out);
            }
        }
        out
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::cell::RefCell;

    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use wayland_client::backend::{Backend, ObjectId};
    use wayland_client::globals::{registry_queue_init, GlobalListContents};
    use wayland_client::protocol::wl_registry::{self, WlRegistry};
    use wayland_client::protocol::wl_surface::WlSurface;
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::{
        self, XdgActivationV1,
    };

    thread_local! {
        /// The token lent for the tray event being handled. GPUI's main
        /// thread lends and takes it: the tray's own thread sends the token
        /// over the event channel.
        static LENT: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    pub(super) fn lend_activation_token(token: Option<String>) {
        LENT.with(|lent| *lent.borrow_mut() = token);
    }

    pub(super) fn take_activation_token() -> Option<String> {
        LENT.with(|lent| lent.borrow_mut().take())
    }

    /// Hears nothing: the registry's globals are read once by
    /// `registry_queue_init`, and xdg_activation_v1 has no events.
    struct Activator;

    impl Dispatch<WlRegistry, GlobalListContents> for Activator {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<XdgActivationV1, ()> for Activator {
        fn event(
            _: &mut Self,
            _: &XdgActivationV1,
            _: xdg_activation_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    /// Activate `window` with `token` through xdg_activation_v1, on the
    /// connection GPUI draws it through. A window under X11 is an error
    /// (it needs no token). Each call leaves the compositor one registry
    /// it no longer listens to (wl_registry has no destructor); it is one
    /// per click on the tray.
    pub(super) fn activate(window: &gpui::Window, token: String) -> Result<(), String> {
        // The traits' methods by name: gpui's Window has a `window_handle`
        // of its own, which returns its id.
        let display = HasDisplayHandle::display_handle(window).map_err(|e| e.to_string())?;
        let surface = HasWindowHandle::window_handle(window).map_err(|e| e.to_string())?;
        let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) =
            (display.as_raw(), surface.as_raw())
        else {
            return Err("not a Wayland window".into());
        };
        // SAFETY: GPUI's Wayland backend is libwayland-client's
        // (wayland-backend's `client_system`, which this crate asks for
        // too), so this is its `wl_display`, open for as long as the app
        // runs. A backend made from it is a guest: it never closes the
        // display, and on drop, at the end of this call, destroys only the
        // proxies it made.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let (globals, queue) =
            registry_queue_init::<Activator>(&connection).map_err(|e| e.to_string())?;
        let activation: XdgActivationV1 = globals
            .bind(&queue.handle(), 1..=1, ())
            .map_err(|e| e.to_string())?;
        // SAFETY: the window's own `wl_surface` proxy, alive while `window`
        // is borrowed, for all of this call; the id made from it only names
        // the surface in the request below, and is not destroyed with the
        // guest backend.
        let id =
            unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }
                .map_err(|e| e.to_string())?;
        let surface = WlSurface::from_id(&connection, id).map_err(|e| e.to_string())?;
        activation.activate(token, &surface);
        activation.destroy();
        connection.flush().map_err(|e| e.to_string())
    }
}
