//! The tray on Linux: a StatusNotifierItem with its menu
//! (`com.canonical.dbusmenu`) on the session bus, which KDE Plasma's system
//! tray shows, GNOME's top bar with the AppIndicator extension (Ubuntu turns
//! it on), and the panels of XFCE, Cinnamon, MATE and others. `ksni` serves
//! both, on the zbus and async-io executor GPUI's Linux backend already
//! runs, from a thread of its own.
//!
//! The picture is the app's own icon in colour, by name from the icon theme
//! (the launcher entry's, which the installer puts in hicolor) and as pixels
//! for a build that is not installed. Panels are dark or light, and unlike a
//! Mac's template image nothing tints a tray icon to match, so a coloured
//! icon is the one that reads on both.
//!
//! The item goes up even when no panel listens yet (ksni's
//! `assume_sni_available`): at sign-in the app can start before the panel's
//! StatusNotifierWatcher, and the item registers once the watcher appears
//! (GNOME's extension also picks up items already on the bus when it
//! starts). [`Tray::visible`] says whether a watcher is there now. Without
//! one (GNOME without the extension) nothing shows the icon, and the app
//! must not stay behind it.
//!
//! A left click is `Activate` where the panel sends it (KDE); GNOME's
//! extension opens the menu on a click and sends `Activate` on a double
//! click. Before either, and before a menu item's click, the panel may hand
//! over an activation token (`ProvideXdgActivationToken`; GNOME's extension
//! does): it goes with the event, for the window to come forward with (see
//! `crate::desktop::bring_to_front`).

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{MenuItem, StandardItem};

use super::{Delivered, Events, TrayEvent, TrayImage, TrayItem};

/// What the service thread reads to answer the panel.
struct Item {
    id: String,
    /// The app's name, as its first tooltip says it ("Helio").
    title: String,
    tooltip: String,
    items: Vec<TrayItem>,
    icons: Vec<ksni::Icon>,
    events: Events,
    /// Whether a panel's watcher has the item registered.
    watched: Arc<AtomicBool>,
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        self.id.clone()
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    /// The launcher entry's icon, which shares the app's id.
    fn icon_name(&self) -> String {
        self.id.clone()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icons.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.tooltip.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        send(&self.events, TrayEvent::Activate);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        self.items.iter().map(menu_item).collect()
    }

    fn watcher_online(&self) {
        tracing::info!("a panel shows the tray icon again");
        self.watched.store(true, Ordering::Release);
    }

    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        tracing::info!(?reason, "no panel shows tray icons");
        self.watched.store(false, Ordering::Release);
        // Keep serving the item: a watcher that appears later (the panel
        // restarted, or the extension turned on) registers it.
        true
    }
}

/// Queue what the user did, with the activation token the panel gave for
/// it: ksni has it only inside the callback the click arrived in.
fn send(events: &Events, event: TrayEvent) {
    let token = ksni::current_xdg_activation_token();
    tracing::debug!(with_token = token.is_some(), "tray click");
    let _ = events.unbounded_send(Delivered { event, token });
}

/// A line of the menu as the D-Bus menu describes it.
fn menu_item(item: &TrayItem) -> MenuItem<Item> {
    match item {
        TrayItem::Separator => MenuItem::Separator,
        TrayItem::Label(text) => StandardItem {
            label: literal(text),
            enabled: false,
            ..Default::default()
        }
        .into(),
        TrayItem::Action { id, title } => {
            let id = *id;
            StandardItem {
                label: literal(title),
                activate: Box::new(move |item: &mut Item| {
                    send(&item.events, TrayEvent::Item(id));
                }),
                ..Default::default()
            }
            .into()
        }
    }
}

/// `text` as a menu label shows it: an underscore marks the next letter as
/// the access key, and two make one underscore (a device named
/// `living_room`).
fn literal(text: &str) -> String {
    text.replace('_', "__")
}

/// One PNG as the item's pixels: ARGB32 in network byte order. `None` for a
/// PNG it cannot read.
fn pixels(png: &[u8]) -> Option<ksni::Icon> {
    let mut decoder = png::Decoder::new(Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let rgba = &buf[..info.buffer_size()];
    let data: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[r, g, b, a]| [a, r, g, b])
            .collect(),
        png::ColorType::Rgb => rgba
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [0xff, r, g, b])
            .collect(),
        png::ColorType::GrayscaleAlpha => rgba
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[v, a]| [a, v, v, v])
            .collect(),
        png::ColorType::Grayscale => rgba.iter().flat_map(|&v| [0xff, v, v, v]).collect(),
        // normalize_to_color8 expands a palette.
        png::ColorType::Indexed => return None,
    };
    Some(ksni::Icon {
        width: i32::try_from(info.width).ok()?,
        height: i32::try_from(info.height).ok()?,
        data,
    })
}

pub struct Tray {
    handle: Handle<Item>,
    watched: Arc<AtomicBool>,
}

impl Tray {
    pub fn new(app_id: &str, tooltip: &str, image: TrayImage, events: Events) -> Option<Tray> {
        let watched = Arc::new(AtomicBool::new(true));
        let item = Item {
            id: app_id.to_string(),
            title: tooltip.to_string(),
            tooltip: tooltip.to_string(),
            items: Vec::new(),
            icons: image
                .icon_pngs
                .iter()
                .filter_map(|png| pixels(png))
                .collect(),
            events,
            watched: watched.clone(),
        };
        match item.assume_sni_available(true).spawn() {
            Ok(handle) => Some(Tray { handle, watched }),
            Err(e) => {
                tracing::warn!(error = %e, "no tray icon: the session bus refused it");
                None
            }
        }
    }

    pub fn set_menu(&mut self, items: &[TrayItem]) {
        let items = items.to_vec();
        self.handle.update(move |item| item.items = items);
    }

    pub fn set_tooltip(&mut self, tooltip: &str) {
        let tooltip = tooltip.to_string();
        self.handle.update(move |item| item.tooltip = tooltip);
    }

    pub fn visible(&self) -> bool {
        self.watched.load(Ordering::Acquire)
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // The service closes its connection on its own thread, which takes
        // the item off the panel; nothing here waits for it.
        let _ = self.handle.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
        out
    }

    #[test]
    fn the_icon_becomes_argb_pixels_in_network_byte_order() {
        let rgba = png(
            2,
            1,
            png::ColorType::Rgba,
            &[10, 20, 30, 40, 50, 60, 70, 80],
        );
        let icon = pixels(&rgba).unwrap();
        assert_eq!((icon.width, icon.height), (2, 1));
        assert_eq!(icon.data, [40, 10, 20, 30, 80, 50, 60, 70]);
        let rgb = png(1, 1, png::ColorType::Rgb, &[1, 2, 3]);
        assert_eq!(pixels(&rgb).unwrap().data, [0xff, 1, 2, 3]);
    }

    #[test]
    fn what_is_not_a_png_gives_no_pixels() {
        assert!(pixels(b"not a png").is_none());
        assert!(pixels(&[]).is_none());
    }

    #[test]
    fn an_underscore_in_a_name_is_shown_not_taken_as_an_access_key() {
        assert_eq!(
            literal("living_room Wants to Pair…"),
            "living__room Wants to Pair…"
        );
        assert_eq!(literal("Open Helio"), "Open Helio");
    }
}
