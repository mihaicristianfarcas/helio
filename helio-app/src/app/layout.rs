//! How wide the sidebar and an agent session's side panel were dragged, and
//! where the window was, kept for the next time it opens.
//!
//! They are in `window.toml` in the app's data folder, beside
//! `settings.toml`: only the window reads and writes it, a move or a drag
//! does not rewrite the settings, and a file that does not read is the
//! first layout. The window's place is written a quarter second after it
//! stops moving or resizing (each step of a drag says it moved: it is
//! written once, after), and as the window goes; a divider's width as it is
//! let go. Under `HELIO_UI_DEMO` the window keeps its first layout and
//! writes nothing, so screenshots are the same on every machine.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    px, size, AnyElement, App, Context, InteractiveElement, IntoElement, Pixels, Size, Window,
};
use helio_ui::{Edge, Metrics, Placement, Shown};
use serde::{Deserialize, Serialize};

use super::HelioApp;

/// The sidebar, dragged (`Metrics::SIDEBAR` at first): its rows' names
/// whole at the narrowest, at the widest no wider than a page's margin.
const SIDEBAR_MIN: f32 = 180.0;
const SIDEBAR_MAX: f32 = 280.0;
/// An agent session's side panel (what the agent sees), dragged: at first
/// it takes this share of the room beside the sidebar.
const PANEL_SHARE: f32 = 0.46;
const PANEL_MIN: f32 = 340.0;
const PANEL_MAX: f32 = 760.0;
/// The conversation beside the panel keeps this much: its messages and the
/// composer's buttons. The panel gives way first in a narrow window.
const CONVERSATION_MIN: f32 = 320.0;
/// How long the window must stay where it is before its place is written.
const PLACED_AFTER: Duration = Duration::from_millis(250);
/// How long the window must stay at one size before it counts as the user's
/// settled size (longer than the host status poll interval, so a compositor
/// resize caused by a virtual display appearing before the poll sees the
/// session does not overwrite the pre-session size).
const SETTLED_AFTER: Duration = Duration::from_secs(2);
/// Wait after a local host session ends so the compositor finishes tearing down
/// the virtual display and restoring the physical monitor before resizing back.
const RESTORE_AFTER: Duration = Duration::from_millis(450);

/// The lines between the panels that can be dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Divider {
    Sidebar,
    Panel,
}

/// What `window.toml` holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// As dragged; none, as at first.
    pub sidebar: Option<f32>,
    pub panel: Option<f32>,
    pub window: Option<Placement>,
}

impl Layout {
    fn path(dir: &Path) -> PathBuf {
        dir.join("window.toml")
    }

    /// Whether the layout is the first one, always: screenshots.
    fn fixed() -> bool {
        std::env::var_os("HELIO_UI_DEMO").is_some()
    }

    pub fn read(dir: &Path) -> Layout {
        if Layout::fixed() {
            return Layout::default();
        }
        std::fs::read_to_string(Layout::path(dir))
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, dir: &Path) {
        if Layout::fixed() {
            return;
        }
        let written = toml::to_string(self)
            .map_err(|e| e.to_string())
            .and_then(|text| {
                std::fs::create_dir_all(dir)
                    .and_then(|_| std::fs::write(Layout::path(dir), text))
                    .map_err(|e| e.to_string())
            });
        if let Err(error) = written {
            tracing::warn!(error, "the window's size and panels were not kept");
        }
    }

    /// The sidebar's width, as drawn.
    pub fn sidebar_width(&self) -> f32 {
        self.sidebar
            .unwrap_or(Metrics::SIDEBAR)
            .clamp(SIDEBAR_MIN, SIDEBAR_MAX)
    }

    /// The side panel's width, as drawn in a page `room` wide (the window
    /// less the sidebar): as dragged, or its share at first, within what the
    /// conversation leaves.
    pub fn panel_width(&self, room: f32) -> f32 {
        let wanted = self.panel.unwrap_or(room * PANEL_SHARE);
        wanted.clamp(PANEL_MIN, panel_most(room))
    }
}

/// The widest the panel gets in a page `room` wide.
fn panel_most(room: f32) -> f32 {
    (room - CONVERSATION_MIN).clamp(PANEL_MIN, PANEL_MAX)
}

/// A divider pressed: which, where the pointer was, and the panel's width
/// then.
#[derive(Clone, Copy, Debug)]
pub struct Pressed {
    which: Divider,
    from: f32,
    width: f32,
}

/// The window's own state for its layout.
#[derive(Default)]
pub struct LayoutState {
    pub layout: Layout,
    pressed: Option<Pressed>,
    /// A divider moved since the widths were last written.
    resized: bool,
    /// The window moved or resized, and its place will be written.
    placing: bool,
    /// Last windowed size settled while no local host session was active.
    settled_size: Option<Size<Pixels>>,
    /// Generation counter for cancelling pending settle timers.
    settle_gen: u64,
    /// Whether this computer's own host currently has a live streaming session
    /// (which may have created a virtual display and moved/resized windows).
    host_streaming: bool,
    /// Pre-session windowed size to restore once the virtual display tears down.
    pre_session_size: Option<Size<Pixels>>,
}

impl LayoutState {
    pub fn new(layout: Layout) -> LayoutState {
        let settled_size = layout
            .window
            .as_ref()
            .filter(|w| w.shown == Shown::Windowed)
            .map(|w| size(px(w.width), px(w.height)));
        LayoutState {
            layout,
            settled_size,
            ..LayoutState::default()
        }
    }
}

impl HelioApp {
    /// The room beside the sidebar.
    pub fn page_room(&self, window: &Window) -> f32 {
        f32::from(window.viewport_size().width) - self.layout.layout.sidebar_width()
    }

    /// The divider on `edge` of a panel `width` wide (measured from that
    /// edge of what it is in): dragged, the panel follows the pointer;
    /// double-clicked, it is as wide as at first.
    fn divider(
        &self,
        which: Divider,
        edge: Edge,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = match which {
            Divider::Sidebar => "sidebar-divider",
            Divider::Panel => "panel-divider",
        };
        helio_ui::divider(id, edge, width)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                    // A drag that ended without the window drawn since: kept first.
                    if std::mem::take(&mut this.layout.resized) {
                        this.layout.layout.save(&this.dir);
                    }
                    let from = f32::from(e.position.x);
                    this.layout.pressed = Some(Pressed { which, from, width });
                    if e.click_count == 2 {
                        match which {
                            Divider::Sidebar => this.layout.layout.sidebar = None,
                            Divider::Panel => this.layout.layout.panel = None,
                        }
                        this.layout.layout.save(&this.dir);
                        cx.notify();
                    }
                }),
            )
            .into_any_element()
    }

    /// The divider pressed follows the pointer, at `x` in the window, within
    /// what the window allows.
    pub fn drag_divider(&mut self, x: f32, window: &Window, cx: &mut Context<Self>) {
        let Some(Pressed { which, from, width }) = self.layout.pressed else {
            return;
        };
        // The sidebar's edge is its right one, the panel's its left one:
        // dragged right, the sidebar widens and the panel narrows.
        let moved = match which {
            Divider::Sidebar => x - from,
            Divider::Panel => from - x,
        };
        let wanted = width + moved;
        match which {
            Divider::Sidebar => {
                self.layout.layout.sidebar = Some(wanted.clamp(SIDEBAR_MIN, SIDEBAR_MAX))
            }
            Divider::Panel => {
                let most = panel_most(self.page_room(window));
                self.layout.layout.panel = Some(wanted.clamp(PANEL_MIN, most));
            }
        }
        self.layout.resized = true;
        cx.notify();
    }

    /// As the window is drawn: a divider let go (GPUI draws the window again
    /// as a drag ends) writes the widths.
    pub fn divider_let_go(&mut self, cx: &App) {
        if self.layout.resized && !cx.has_active_drag() {
            self.layout.resized = false;
            self.layout.pressed = None;
            self.layout.layout.save(&self.dir);
        }
    }

    /// The window moved or resized: where it is now is noted, and written
    /// once it has been still a moment. Ignored while this computer's host has
    /// an active session (whose virtual display can temporarily clamp or
    /// rescale the window).
    pub fn placed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.layout.host_streaming {
            return;
        }
        let placement = Placement::of(window, cx);
        let windowed = placement.shown == Shown::Windowed;
        let current_size = size(px(placement.width), px(placement.height));
        if windowed && self.layout.settled_size.is_none() {
            self.layout.settled_size = Some(current_size);
        }
        if self.layout.layout.window.as_ref() == Some(&placement) {
            return;
        }
        self.layout.layout.window = Some(placement);
        self.layout.settle_gen = self.layout.settle_gen.wrapping_add(1);
        let gen = self.layout.settle_gen;
        if windowed {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(SETTLED_AFTER).await;
                let _ = this.update(cx, |this, _| {
                    if this.layout.settle_gen == gen && !this.layout.host_streaming {
                        this.layout.settled_size = Some(current_size);
                    }
                });
            })
            .detach();
        }
        if std::mem::replace(&mut self.layout.placing, true) {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PLACED_AFTER).await;
            let _ = this.update(cx, |this, _| this.keep_placement());
        })
        .detach();
    }

    /// This computer's host started or ended a session: while a session runs,
    /// its virtual display can move and resize the window; once it tears down,
    /// restore the pre-session windowed size.
    pub fn host_session_changed(
        &mut self,
        streaming: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if streaming == self.layout.host_streaming {
            return;
        }
        self.layout.host_streaming = streaming;
        if streaming {
            self.layout.settle_gen = self.layout.settle_gen.wrapping_add(1);
            self.layout.placing = false;
            self.layout.pre_session_size = self.layout.settled_size.or_else(|| {
                (!window.is_maximized() && !window.is_fullscreen()).then(|| window.viewport_size())
            });
            return;
        }
        let Some(target) = self.layout.pre_session_size.take() else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(RESTORE_AFTER).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.layout.host_streaming || window.is_maximized() || window.is_fullscreen() {
                    return;
                }
                if window.viewport_size() != target || cfg!(target_os = "linux") {
                    tracing::debug!(
                        width = f32::from(target.width),
                        height = f32::from(target.height),
                        "restoring window size after host session"
                    );
                    window.resize(target);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Write where the window was last noted, if it is not written yet: once
    /// it is still, and as the window goes (by any of its ways to close).
    pub fn keep_placement(&mut self) {
        if self.layout.host_streaming {
            self.layout.placing = false;
            return;
        }
        if std::mem::take(&mut self.layout.placing) {
            self.layout.layout.save(&self.dir);
        }
    }

    /// An agent session's side panel's width, as drawn in this window.
    pub fn panel_width(&self, window: &Window) -> f32 {
        self.layout.layout.panel_width(self.page_room(window))
    }

    /// The side panel's divider, at its left edge, `width` from the right
    /// of the page.
    pub fn panel_divider(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        self.divider(Divider::Panel, Edge::Right, width, cx)
    }

    /// The sidebar's divider, at its right edge.
    pub fn sidebar_divider(&self, cx: &mut Context<Self>) -> AnyElement {
        let width = self.layout.layout.sidebar_width();
        self.divider(Divider::Sidebar, Edge::Left, width, cx)
    }
}

/// The window's size the first time it opens, in points: room for the
/// sidebar beside a page's column, or a conversation beside what the agent
/// sees. On a smaller screen it fits what the Dock or taskbar leaves
/// (`helio_ui::window_options`).
pub const WINDOW: (f32, f32) = (1240.0, 780.0);
/// The least size it can be made.
pub const WINDOW_MIN: (f32, f32) = (680.0, 440.0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_reads_back_what_it_wrote() {
        let layout = Layout {
            sidebar: Some(240.0),
            panel: Some(410.0),
            window: Some(Placement {
                display: Some("37d8832a-2d66-02ca-b9f7-8f30a301b230".into()),
                x: 60.0,
                y: 90.0,
                width: 1000.0,
                height: 640.0,
                shown: helio_ui::Shown::Maximized,
            }),
        };
        let text = toml::to_string(&layout).expect("a layout writes");
        assert_eq!(toml::from_str::<Layout>(&text).expect("and reads"), layout);
    }

    #[test]
    fn what_a_layout_does_not_say_is_as_at_first() {
        let layout: Layout = toml::from_str("sidebar = 200.0\n").expect("reads");
        assert_eq!(
            layout,
            Layout {
                sidebar: Some(200.0),
                ..Layout::default()
            }
        );
        assert_eq!(Layout::default().sidebar_width(), Metrics::SIDEBAR);
    }

    #[test]
    fn a_sidebar_dragged_too_far_stops_at_its_limits() {
        let wide = Layout {
            sidebar: Some(900.0),
            ..Layout::default()
        };
        let narrow = Layout {
            sidebar: Some(10.0),
            ..Layout::default()
        };
        assert_eq!(wide.sidebar_width(), SIDEBAR_MAX);
        assert_eq!(narrow.sidebar_width(), SIDEBAR_MIN);
    }

    #[test]
    fn the_panel_gives_way_to_the_conversation_in_a_narrow_window() {
        let dragged = Layout {
            panel: Some(700.0),
            ..Layout::default()
        };
        // Room for both: as dragged.
        assert_eq!(dragged.panel_width(1200.0), 700.0);
        // Less room: the conversation keeps its least width.
        assert_eq!(dragged.panel_width(800.0), 800.0 - CONVERSATION_MIN);
        // Never narrower than its own least width.
        assert_eq!(dragged.panel_width(500.0), PANEL_MIN);
        // At first, its share of the room.
        assert_eq!(Layout::default().panel_width(1000.0), 460.0);
    }
}
