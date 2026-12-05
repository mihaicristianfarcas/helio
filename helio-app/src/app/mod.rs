//! The window: a sidebar (Hosts, This computer, Agents, the open sessions,
//! the settings pages) beside the page it selects, and
//! the sheets over them (pairing, adding a host, unpairing, alerts, the
//! host's confirmations). Setup takes the whole window (`crate::setup`). The
//! logic under it is the same the `helio` CLI drives; This computer's pages
//! are the host's (`crate::host`).
//!
//! The window comes and goes (with hosting on, the app stays behind the
//! host's icon); what outlives it is the app's: hosting and the update
//! check.
//!
//! Sessions: your own desktop streams (until the stream ends, from its window
//! or its hotkey) and agent sessions (until you end them). Neither outlives
//! the app.

mod actions;
mod demo;
mod desktop;
mod keyboard;
mod layout;
mod sheets;
mod sidebar;

pub use sidebar::{brand_mark, Assets};

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use futures::StreamExt;
use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Entity, FocusHandle, Global, Pixels, Point,
    SharedString, Window, WindowHandle,
};
use helio_client::session::{self, NativeMode, Session};
use helio_ui::updates::UpdateApp;
use helio_ui::{FieldEvent, TextField, Theme, Type};
use helio_update::{Build, Checker, Install};

use crate::agents::AgentsState;
use crate::host::switch::Hosting;
use crate::host::HostPages;
use crate::model::{Item, Model, Pairing};
use crate::prefs::Prefs;
use crate::settings::Tab;
use demo::Demo;

/// This build, to the update check.
pub const UPDATE_APP: UpdateApp = UpdateApp {
    build: Build::this(),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Hosts,
    /// A new agent session.
    Agents,
    /// An open agent session.
    Chat(u64),
    /// One of your desktop streams.
    Desktop(u64),
    Settings(Tab),
    /// This computer while hosting is off: what hosting is, and its switch.
    Hosting,
    /// This computer's host: one of its pages (hosting on).
    Host(crate::host::Page),
    /// Setup, the whole window: the first time the app opens, or from
    /// Settings.
    Setup,
}

/// What opening the window is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// Just the window, where it was.
    Window,
    /// This computer's pairing requests.
    Devices,
    /// The update sheet.
    Updates,
}

/// The app's window and what outlives it: hosting, the update check.
struct Main {
    window: Option<WindowHandle<HelioApp>>,
    hosting: Entity<Hosting>,
    updates: Rc<Checker>,
}

impl Global for Main {}

/// Keep what the window is made with; the window opens with [`open`].
pub fn start(hosting: Entity<Hosting>, updates: Rc<Checker>, cx: &mut App) {
    cx.set_global(Main {
        window: None,
        hosting,
        updates,
    });
}

/// Bring the window up (opening it if it is closed), at what it was asked
/// for.
pub fn open(show: Show, cx: &mut App) {
    let existing = cx.global::<Main>().window;
    let handle = match existing {
        Some(handle) if handle.update(cx, |_, _, _| ()).is_ok() => handle,
        _ => {
            // Back from the menu bar only: a window of its own in the Dock.
            helio_ui::desktop::show_in_dock();
            // Where it was last, as big, with its panels as wide.
            let kept = layout::Layout::read(&helio_client::store::data_dir());
            let options = helio_ui::window_options(
                "Helio",
                "dev.mihaicristian.helio",
                layout::WINDOW.0,
                layout::WINDOW.1,
                layout::WINDOW_MIN,
                kept.window.as_ref(),
                cx,
            );
            let (hosting, updates) = {
                let m = cx.global::<Main>();
                (m.hosting.clone(), m.updates.clone())
            };
            let opened = cx.open_window(options, |window, cx| {
                helio_ui::glass::dress(window);
                cx.new(|cx| HelioApp::new(hosting, updates, kept, window, cx))
            });
            let handle = match opened {
                Ok(handle) => handle,
                Err(e) => {
                    tracing::error!(error = %e, "the window did not open");
                    return;
                }
            };
            tracing::info!(?show, "window opened");
            cx.global_mut::<Main>().window = Some(handle);
            handle
        }
    };
    let _ = handle.update(cx, |app, window, cx| {
        match show {
            Show::Window => {}
            Show::Devices => app.set_page(Page::Host(crate::host::Page::Devices), cx),
            Show::Updates => app.show_updates(false, cx),
        }
        helio_ui::set_window_visible(window, true);
        // On Linux set_window_visible brings the window to the front itself,
        // with the tray panel's activation token when it gave one: a second
        // request, without it, would follow and be refused.
        if !cfg!(target_os = "linux") {
            window.activate_window();
        }
        cx.activate(true);
    });
}

/// Whether the window is open and in front (a pairing request it shows
/// needs no notification).
pub fn window_in_front(cx: &mut App) -> bool {
    cx.try_global::<Main>()
        .and_then(|m| m.window)
        .is_some_and(|w| {
            w.update(cx, |_, window, _| window.is_window_active())
                .unwrap_or(false)
        })
}

/// The update check said something new: the window takes it in.
pub fn update_news(cx: &mut App) {
    if let Some(w) = cx.try_global::<Main>().and_then(|m| m.window) {
        let _ = w.update(cx, |app, window, cx| app.poll(window, cx));
    }
}

/// How long an app started at login with hosting on waits for something to
/// show its icon before it quits. A Linux desktop starts the login items
/// before its panel: on Ubuntu 24.04 (GNOME 46) the shell's extensions,
/// the tray among them, came up about 6 s after the login items started,
/// on a Ryzen 3 5300U laptop. Five times that leaves room for a slower
/// sign-in.
const PANEL_GRACE: Duration = Duration::from_secs(30);

/// Started at login (`--background`): with hosting on, only the host's
/// icon, in the menu bar (no Dock tile until the window opens); off, there
/// is nothing to show and the app quits. So does an app whose icon nothing
/// shows by [`PANEL_GRACE`] (a Linux desktop without a tray).
pub fn stay_in_background(hosting: Entity<Hosting>, cx: &mut App) {
    helio_ui::desktop::hide_from_dock();
    // Hosting's first answer decides; later ones change nothing here.
    let decided = std::rc::Rc::new(std::cell::Cell::new(false));
    let decide = move |hosting: &Entity<Hosting>, cx: &mut App| {
        let state = hosting.read(cx).state.clone();
        if decided.get() || state == crate::host::switch::State::Unknown {
            return;
        }
        decided.set(true);
        if !state.enabled() && cx.windows().is_empty() {
            tracing::info!("started in the background with hosting off: quitting");
            cx.quit();
        } else if state.enabled() && !crate::host::tray::HostIcon::shown(cx) {
            // One look, at the deadline: the panel registers the icon
            // whenever it comes up, and only its absence then matters.
            cx.spawn(async |cx| {
                cx.background_executor().timer(PANEL_GRACE).await;
                cx.update(|cx| {
                    if !crate::host::tray::HostIcon::shown(cx) && cx.windows().is_empty() {
                        tracing::info!(
                            "started in the background, and nothing shows the icon: quitting"
                        );
                        cx.quit();
                    }
                });
            })
            .detach();
        }
    };
    decide(&hosting, cx);
    cx.observe(&hosting, move |hosting, cx| decide(&hosting, cx))
        .detach();
}

/// Background work says there is news: the window takes it in.
#[derive(Clone)]
pub struct Waker(futures::channel::mpsc::UnboundedSender<()>);

impl Waker {
    pub fn wake(&self) {
        let _ = self.0.unbounded_send(());
    }
}

/// A stream window: your desktop, or you logged in to an agent session's.
struct StreamSession {
    id: u64,
    host: String,
    session: Session,
    since: Instant,
    /// The agent session this logs in to (a watcher's stream).
    chat: Option<u64>,
    /// The mode asked for, to say.
    mode: (u16, u16, u32),
    fullscreen: bool,
}

struct Alert {
    title: String,
    message: String,
}

pub struct HelioApp {
    pub model: Model,
    pub prefs: Prefs,
    pub dir: PathBuf,
    pub page: Page,
    pairing: Option<Pairing>,
    /// The add-host sheet's field, while it is open.
    add_host: Option<Entity<TextField>>,
    confirm_unpair: Option<Item>,
    alert: Option<Alert>,
    /// A host's menu, and where it opened.
    pub menu: Option<(Item, Point<Pixels>)>,
    streams: Vec<StreamSession>,
    next_stream: u64,
    ended_tx: Sender<(u64, Option<String>)>,
    ended_rx: Receiver<(u64, Option<String>)>,
    native: Option<(NativeMode, Instant)>,
    /// What "Import from Moonlight" did.
    pub imported: Option<String>,
    demo: Demo,
    pub waker: Waker,
    pub agents: AgentsState,
    /// Notifications about agent sessions not on screen.
    pub notifier: crate::notify::Notifier,
    /// The update check (the app's: it outlives the window), and what it
    /// said when last looked at.
    pub updates: Rc<Checker>,
    pub update_status: helio_update::Status,
    /// The sheet that says what the update check found.
    update_sheet: bool,
    focus: FocusHandle,
    /// The glass pill behind the page shown in the sidebar, sliding to the
    /// next.
    pub nav_glide: helio_ui::Glide,
    /// Where the page shown is scrolled to (its bar).
    pub page_scroll: gpui::ScrollHandle,
    /// Hosting on or off (the app's: it outlives the window).
    pub hosting: Entity<Hosting>,
    /// This computer's host's pages, while hosting is on.
    pub host: Option<Entity<HostPages>>,
    /// Setup's step and what was chosen in it.
    pub setup: crate::setup::Setup,
    /// `helio` being put on the PATH (true) or taken off, while it is
    /// (Settings > General).
    pub command_change: Option<bool>,
    /// HELIO_UI_DEMO's made-up state for `helio` (`command=…`).
    pub command_demo: Option<crate::command::State>,
    /// The sidebar's rows' focus handles, by row, and what has the
    /// keyboard as the window is drawn (its ring shows when a key moved it).
    nav_focus: std::collections::HashMap<usize, FocusHandle>,
    pub(crate) focused: Option<FocusHandle>,
    /// The focus handles of what is clicked that is not a control (a
    /// host's card, a link, a row), by id (`HelioApp::focusable`).
    focusables: std::collections::HashMap<SharedString, FocusHandle>,
    /// Around the sheet open, to keep Tab in it; whether one was drawn last,
    /// and what had the keyboard before it opened, to give it back
    /// (`HelioApp::sheet_keyboard`).
    sheet_focus: FocusHandle,
    sheet_drawn: bool,
    before_sheet: Option<FocusHandle>,
    /// The item of a host's menu the arrows are on (opened from the
    /// keyboard, the first).
    pub(crate) menu_lit: Option<usize>,
    /// How wide the panels are, and where the window is, kept for the next
    /// time it opens.
    layout: layout::LayoutState,
    /// Whether the 1-second clock is running (only while a stream or an agent
    /// session is open).
    clock_running: bool,
}

impl HelioApp {
    pub fn new(
        hosting: Entity<Hosting>,
        updates: Rc<Checker>,
        kept: layout::Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> HelioApp {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        let waker = Waker(tx);
        // News from the poll, pairing, stream and agent threads.
        cx.spawn_in(window, async move |this, cx| {
            while rx.next().await.is_some() {
                while rx.try_recv().is_ok() {}
                if this
                    .update_in(cx, |this, window, cx| this.poll(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.observe_window_appearance(window, |_, _, cx| cx.notify())
            .detach();
        // Where it is, noted as it moves and resizes, and written once it is
        // still and as it goes.
        cx.observe_window_bounds(window, |this, window, cx| this.placed(window, cx))
            .detach();
        cx.on_release(|this, _| this.keep_placement()).detach();

        let model = {
            let waker = waker.clone();
            Model::new(move || waker.wake())
        };
        model.set_foreground(window.is_window_active());
        let dir = helio_client::store::data_dir();
        let (ended_tx, ended_rx) = crossbeam_channel::unbounded();
        let demo = Demo::from_env();
        if demo.active() {
            cx.spawn_in(window, async move |this, cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let keep = this
                    .update_in(cx, |this, window, cx| this.demo_tick(window, cx))
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            })
            .detach();
        }
        let prefs = Prefs::load(&dir);
        // Hosting turned on or off: This computer's pages come or go.
        cx.observe_in(&hosting, window, |this, _, window, cx| {
            this.follow_hosting(window, cx)
        })
        .detach();
        // Foreground/background controls discovery cadence; back in front
        // (from System Settings, a terminal), hosting and the host may have
        // changed meanwhile.
        cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            this.model.set_foreground(active);
            if active {
                this.hosting.update(cx, |h, cx| h.refresh(cx));
                if let Some(host) = &this.host {
                    host.read(cx).refresh();
                }
            }
        })
        .detach();
        let setup = crate::setup::Setup::resume(&prefs);
        let agents = AgentsState::new(dir.clone(), window, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut app = HelioApp {
            model,
            prefs,
            dir,
            pairing: None,
            add_host: None,
            confirm_unpair: None,
            alert: None,
            menu: None,
            streams: Vec::new(),
            next_stream: 1,
            ended_tx,
            ended_rx,
            native: None,
            imported: None,
            demo,
            notifier: crate::notify::Notifier::new(waker.clone()),
            waker,
            agents,
            updates,
            update_status: helio_update::Status::default(),
            update_sheet: false,
            focus,
            nav_glide: helio_ui::Glide::new(cx),
            page_scroll: gpui::ScrollHandle::new(),
            hosting,
            host: None,
            nav_focus: std::collections::HashMap::new(),
            focused: None,
            focusables: std::collections::HashMap::new(),
            sheet_focus: cx.focus_handle(),
            sheet_drawn: false,
            before_sheet: None,
            menu_lit: None,
            page: if setup.showing() {
                Page::Setup
            } else {
                Page::Hosts
            },
            setup,
            command_change: None,
            command_demo: None,
            layout: layout::LayoutState::new(kept),
            clock_running: false,
        };
        app.follow_hosting(window, cx);
        app
    }

    /// Hosting changed: This computer's pages come (hosting on: the host's)
    /// or go (off: the page with the switch), and the Hosts list leaves out
    /// this computer's own host, once the host has said which it is.
    fn follow_hosting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let link = self.hosting.read(cx).link.clone();
        match (link, &self.host) {
            (Some(link), None) => {
                let hosting = self.hosting.clone();
                let host = cx.new(|cx| HostPages::new(link, hosting, window, cx));
                cx.observe_in(&host, window, |this, host, window, cx| {
                    // The host's own id, for the Hosts list to leave out.
                    let status = host.read(cx).snapshot().status.as_ref();
                    let own = status.map(|s| s.id.clone());
                    let streaming = status.is_some_and(|s| s.session.is_some());
                    if this.model.set_own(own) {
                        this.model.rebuild();
                    }
                    this.host_session_changed(streaming, window, cx);
                    cx.notify();
                })
                .detach();
                if let Page::Host(p) = self.page {
                    host.update(cx, |h, cx| h.go(p, cx));
                }
                self.host = Some(host);
            }
            (None, Some(_)) => {
                // This computer's own host stays out of the list: it is
                // never one to play from here, and it goes on announcing
                // itself for a moment after hosting goes off.
                self.host = None;
                self.host_session_changed(false, window, cx);
                if matches!(self.page, Page::Host(_)) {
                    self.page = Page::Hosting;
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// This display's native mode, looked up at most once a second.
    pub fn native(&mut self, window: &Window, cx: &App) -> NativeMode {
        match self.native {
            Some((m, at)) if at.elapsed() < Duration::from_secs(1) => m,
            _ => {
                #[allow(unused_mut)]
                let mut m = session::native_mode();
                // Linux: the monitor this window is on (the refresh rate is
                // not known: 60).
                #[cfg(target_os = "linux")]
                if let Some(display) = window.display(cx) {
                    let b = display.bounds();
                    let scale = window.scale_factor();
                    m.width = ((f32::from(b.size.width) * scale).round() as u16) & !1;
                    m.height = ((f32::from(b.size.height) * scale).round() as u16) & !1;
                }
                let _ = (window, cx);
                self.native = Some((m, Instant::now()));
                m
            }
        }
    }

    pub fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Ok((id, reason)) = self.ended_rx.try_recv() {
            self.stream_ended(id, reason, window, cx);
        }
        let mut changed = self.model.update();
        if let Some(p) = &mut self.pairing {
            let before = p.state.clone();
            if p.update() {
                self.model.refresh();
                self.model.rebuild();
            }
            changed |= p.state != before;
        }
        changed |= self.agents.update();
        changed |= self.notifications(window, cx);
        let updates = self.updates.status();
        if updates != self.update_status {
            match &updates.install {
                // The new copy is in place, or its installer waits for this
                // one to quit.
                Some(Install::Restarting) => cx.quit(),
                // An update that did not take (this start found it so):
                // the sheet says why.
                Some(Install::Failed(_))
                    if !matches!(self.update_status.install, Some(Install::Failed(_))) =>
                {
                    self.update_sheet = true;
                }
                _ => {}
            }
            self.update_status = updates;
            changed = true;
        }
        // Logging in to an agent session that was connecting.
        let ready: Vec<u64> = self
            .agents
            .chats
            .iter()
            .filter(|c| c.watch_pending && c.is_connected())
            .map(|c| c.id)
            .collect();
        for id in ready {
            if let Some(c) = self.agents.chats.iter_mut().find(|c| c.id == id) {
                c.watch_pending = false;
            }
            self.watch_chat(id, cx);
        }
        if changed {
            cx.notify();
        }
    }

    /// Whether anything in the window counts seconds or samples a live link:
    /// an open stream or an open agent session. When none is open, no clock
    /// timer runs.
    fn needs_clock(&self) -> bool {
        !self.streams.is_empty() || !self.agents.chats.is_empty()
    }

    /// Start the 1-second clock while a stream or an agent session is open.
    /// Stops by itself once none is left.
    pub fn ensure_clock(&mut self, cx: &mut Context<Self>) {
        if self.clock_running || !self.needs_clock() {
            return;
        }
        self.clock_running = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let keep = this
                .update(cx, |this, cx| this.clock_tick(cx))
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
    }

    fn clock_tick(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.needs_clock() {
            self.clock_running = false;
            return false;
        }
        let mut redraw = !self.streams.is_empty()
            || self.agents.is_running()
            || matches!(self.page, Page::Chat(_));
        if self.agents.update() {
            redraw = true;
            if self.agents.chats.iter().any(|c| !c.notices.is_empty()) {
                self.waker.wake();
            }
        }
        let watched: Vec<u64> = self.streams.iter().filter_map(|s| s.chat).collect();
        for c in &mut self.agents.chats {
            c.idle_check(watched.contains(&c.id));
        }
        if redraw {
            cx.notify();
        }
        true
    }

    /// Show what sessions not on screen have to say, withdraw requests that
    /// were answered, and act on what was clicked. True if anything changed.
    fn notifications(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        let front = window.is_window_active();
        for c in &mut self.agents.chats {
            let on_screen = front && self.page == Page::Chat(c.id);
            for n in std::mem::take(&mut c.notices) {
                if !on_screen {
                    self.notifier.post(c.id, &n);
                }
            }
            if c.question().is_none() && self.notifier.has_ask(c.id) {
                self.notifier.answered(c.id);
            }
        }
        for tap in self.notifier.taps() {
            changed = true;
            match tap {
                crate::notify::Tap::Open(id) => {
                    if self.agents.chats.iter().any(|c| c.id == id) {
                        self.set_page(Page::Chat(id), cx);
                        window.activate_window();
                    }
                }
                crate::notify::Tap::Answer(id, yes) => {
                    if let Some(c) = self.agents.chats.iter_mut().find(|c| c.id == id) {
                        c.answer(yes);
                    }
                    self.notifier.answered(id);
                }
            }
        }
        changed
    }

    // -----------------------------------------------------------------------
    // What clicks do

    pub fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        // This computer's host's pages, while there is a host; else the
        // page with the switch.
        let page = match (page, &self.host) {
            (Page::Host(p), Some(host)) => {
                host.update(cx, |h, cx| h.go(p, cx));
                page
            }
            (Page::Host(_), None) => Page::Hosting,
            (page, _) => page,
        };
        if self.page != page {
            tracing::debug!(?page, "page");
            self.page_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
            if page == Page::Settings(Tab::Agents) {
                self.agents.check_mcp(cx);
            }
        }
        self.page = page;
        self.menu = None;
        cx.notify();
    }

    /// A card's click: wake, stream or pair, whichever it needs.
    pub fn open(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if item.offline_but_wakeable() {
            self.wake(item, cx);
        } else if item.is_paired() {
            self.stream(item, false, window, cx);
        } else {
            self.start_pairing(item, cx);
        }
    }

    pub fn wake(&mut self, item: &Item, cx: &mut Context<Self>) {
        self.menu = None;
        tracing::info!(host = item.name, "waking the host");
        match self.model.wake(item) {
            Ok(()) => {
                // Drop "Waking…" once the window expires if the host did not
                // answer first (no polling timer).
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(crate::model::WAKE_FOR).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.model.update() {
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Err(e) => {
                tracing::warn!(host = item.name, error = e, "wake failed");
                self.alert = Some(Alert {
                    title: "Cannot wake the host".into(),
                    message: e,
                });
            }
        }
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.model.refresh();
        cx.notify();
    }

    pub fn start_pairing(&mut self, item: &Item, cx: &mut Context<Self>) {
        self.menu = None;
        if let Some(address) = item.pairing_address() {
            self.pair_with(item.name.clone(), address, false, cx);
        }
    }

    pub fn pair_with(
        &mut self,
        title: String,
        address: String,
        agent: bool,
        cx: &mut Context<Self>,
    ) {
        tracing::info!(host = title, address, agent, "pairing");
        let waker = self.waker.clone();
        let title = if agent {
            format!("{title} for the agent")
        } else {
            title
        };
        self.pairing = Some(Pairing::start_as(title, address, agent, move || {
            waker.wake()
        }));
        cx.notify();
    }

    pub fn show_add_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = cx.new(|cx| TextField::new(cx).placeholder("192.168.1.20 or gaming-pc.local"));
        cx.subscribe_in(&field, window, |this, field, event, _, cx| match event {
            FieldEvent::Submit => {
                let address = field.read(cx).text().trim().to_string();
                if !address.is_empty() {
                    this.add_host = None;
                    this.pair_with(address.clone(), address, false, cx);
                }
            }
            FieldEvent::Cancel => {
                this.add_host = None;
                cx.notify();
            }
            FieldEvent::Changed => cx.notify(),
        })
        .detach();
        TextField::focus(&field, window, cx);
        self.add_host = Some(field);
        self.menu = None;
        cx.notify();
    }

    pub fn confirm_unpair(&mut self, item: &Item, cx: &mut Context<Self>) {
        self.menu = None;
        self.confirm_unpair = Some(item.clone());
        cx.notify();
    }

    /// Log in to an agent session's desktop: a stream window on the agent's
    /// screen beside the app (which stays: the conversation goes on in it).
    /// The watcher is you (Helio's own identity); Ctrl+Alt+Shift+T in the
    /// window takes over and gives back.
    pub fn watch_chat(&mut self, chat: u64, cx: &mut Context<Self>) {
        if self.is_watching(chat) {
            return;
        }
        let Some(c) = self.agents.chats.iter().find(|c| c.id == chat) else {
            return;
        };
        let host = c.host.clone();
        // The host as Helio knows it (the same host, maybe named otherwise).
        let key = helio_agent::headless::agent_hosts(&self.dir)
            .into_iter()
            .find(|h| h.name == host)
            .map(|h| h.x25519)
            .unwrap_or_else(|| host.clone());
        let (width, height) = (self.agents.settings.width, self.agents.settings.height);
        let request = session::StreamRequest {
            width,
            height,
            fps: 30,
            bitrate_kbps: 12_000,
            fullscreen: false,
            audio_channels: 0,
            watch: true,
            clipboard: false,
            ..session::StreamRequest::default()
        };
        let id = self.next_stream;
        self.next_stream += 1;
        tracing::info!(host, chat, "logging in to the agent's desktop");
        match session::start(&key, &request, self.on_end(id)) {
            Ok(session) => {
                self.streams.push(StreamSession {
                    id,
                    host,
                    session,
                    since: Instant::now(),
                    chat: Some(chat),
                    mode: (width, height, 30),
                    fullscreen: false,
                });
                self.ensure_clock(cx);
            }
            Err(e) => {
                tracing::warn!(host, error = e, "could not log in to the agent's desktop");
                self.alert = Some(Alert {
                    title: format!("Cannot log in to {host}"),
                    message: e,
                });
            }
        }
        cx.notify();
    }

    pub fn is_watching(&self, chat: u64) -> bool {
        self.streams.iter().any(|s| s.chat == Some(chat))
    }

    /// Bring an agent session's log-in window forward.
    pub fn show_login(&self, chat: u64) {
        if let Some(s) = self.streams.iter().find(|s| s.chat == Some(chat)) {
            s.session.show();
        }
    }

    /// Close the log-in window of an agent session.
    pub fn stop_watching(&mut self, chat: u64) {
        while let Some(i) = self.streams.iter().position(|s| s.chat == Some(chat)) {
            let mut s = self.streams.remove(i);
            s.session.close();
        }
    }

    pub fn show_alert(&mut self, title: &str, message: &str, cx: &mut Context<Self>) {
        self.alert = Some(Alert {
            title: title.to_string(),
            message: message.to_string(),
        });
        cx.notify();
    }

    fn on_end(&self, id: u64) -> session::EndCallback {
        let (tx, waker) = (self.ended_tx.clone(), self.waker.clone());
        Arc::new(move |reason| {
            let _ = tx.send((id, reason));
            waker.wake();
        })
    }

    /// Stream from `item`, Steam Big Picture when `steam` (opened on the host
    /// for the stream and closed after, as Sunshine's Steam Big Picture app does). The stream has
    /// its own window; ours gets out of the way, as Moonlight's does.
    pub fn stream(
        &mut self,
        item: &Item,
        steam: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let Some(key) = item.paired.as_ref().map(|p| p.key.clone()) else {
            return;
        };
        // One desktop at a time (a watcher's windows aside).
        if let Some(open) = self.streams.iter().find(|s| s.chat.is_none()) {
            let id = open.id;
            self.set_page(Page::Desktop(id), cx);
            return;
        }
        let native = self.native(window, cx);
        let request = self.prefs.request(&native, steam);
        tracing::info!(
            host = item.name,
            width = request.width,
            height = request.height,
            fps = request.fps,
            kbps = request.bitrate_kbps,
            fullscreen = request.fullscreen,
            steam,
            "streaming"
        );
        let id = self.next_stream;
        self.next_stream += 1;
        match session::start(&key, &request, self.on_end(id)) {
            Ok(session) => {
                self.model.set_paused(true);
                self.streams.push(StreamSession {
                    id,
                    host: item.name.clone(),
                    session,
                    since: Instant::now(),
                    chat: None,
                    mode: (request.width, request.height, request.fps),
                    fullscreen: request.fullscreen,
                });
                self.ensure_clock(cx);
            }
            Err(e) => {
                tracing::warn!(host = item.name, error = e, "stream not started");
                self.alert = Some(Alert {
                    title: format!("Cannot stream from {}", item.name),
                    message: e,
                });
            }
        }
        cx.notify();
    }

    /// The stream ended (the user quit, or it failed): close it, come back.
    fn stream_ended(
        &mut self,
        id: u64,
        reason: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.streams.iter().position(|s| s.id == id) else {
            return;
        };
        let mut s = self.streams.remove(i);
        s.session.close();
        tracing::info!(
            host = s.host,
            secs = s.since.elapsed().as_secs(),
            watcher = s.chat.is_some(),
            reason = reason.as_deref().unwrap_or("quit"),
            "stream ended"
        );
        if s.chat.is_some() {
            // A log-in window closed: the agent session goes on.
            cx.notify();
            return;
        }
        if self.page == Page::Desktop(id) {
            self.page = Page::Hosts;
        }
        self.model.set_paused(false);
        if self.demo.at.is_some() {
            // A demo snapshot after the stream: let the window come back first.
            self.demo.at = Some(Instant::now());
        }
        helio_ui::set_window_visible(window, true);
        cx.activate(true);
        if let Some(message) = reason {
            self.alert = Some(Alert {
                title: "Stream ended".into(),
                message,
            });
        }
        self.model.refresh();
        cx.notify();
    }

    pub fn save_prefs(&mut self, cx: &mut Context<Self>) {
        // What changed, setting by setting.
        let before = crate::prefs::Prefs::load(&self.dir);
        if let (Ok(serde_json::Value::Object(a)), Ok(serde_json::Value::Object(b))) = (
            serde_json::to_value(&before),
            serde_json::to_value(&self.prefs),
        ) {
            for (k, v) in &b {
                if a.get(k) != Some(v) {
                    tracing::info!(setting = k, from = %a.get(k).cloned().unwrap_or_default(), to = %v, "setting changed");
                }
            }
        }
        if before.update_channel() != self.prefs.update_channel() {
            self.updates.set_channel(self.prefs.update_channel());
        }
        self.prefs.save(&self.dir);
        cx.notify();
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The topmost thing open closes: a menu, a sheet, pairing, a page.
        let host_sheet = self.shows_host_sheets()
            && self
                .host
                .clone()
                .is_some_and(|h| h.update(cx, |h, cx| h.dismiss(cx)));
        let closed = self.menu.take().is_some()
            || host_sheet
            || self.add_host.take().is_some()
            || self.confirm_unpair.take().is_some()
            || self.alert.take().is_some()
            || self.close_update_sheet();
        if !closed {
            if let Some(p) = self.pairing.take() {
                p.cancel();
            } else if matches!(
                self.page,
                Page::Settings(_) | Page::Agents | Page::Desktop(_)
            ) {
                // The keyboard with it, as ⌘1 takes it.
                self.go_by_key(Page::Hosts, window, cx);
            } else if self.page == Page::Setup {
                // Escape in setup is Skip: the defaults.
                self.finish_setup(cx);
            }
        }
        cx.notify();
    }

    /// Put the update sheet away, and what it said about an installation
    /// that did not take; whether it was open.
    pub(super) fn close_update_sheet(&mut self) -> bool {
        self.updates.dismiss_install();
        std::mem::take(&mut self.update_sheet)
    }

    fn sheet_open(&self) -> bool {
        self.pairing.is_some()
            || self.add_host.is_some()
            || self.confirm_unpair.is_some()
            || self.alert.is_some()
            || self.update_sheet
    }

    // -----------------------------------------------------------------------
    // The demo driver

    // -----------------------------------------------------------------------
    // Drawing
}

impl Render for HelioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::of(window);
        self.focused = window.focused(cx);
        self.divider_let_go(cx);
        let mut areas = vec![self.page_scroll.clone()];
        let page: AnyElement = match self.page {
            Page::Hosts => self.render_hosts(t, window, cx),
            Page::Agents => self.render_agents(t, window, cx),
            Page::Chat(id) => self.render_chat(id, t, window, cx),
            Page::Desktop(id) => self.render_desktop(id, t, cx),
            Page::Settings(tab) => self.render_settings(tab, t, window, cx),
            Page::Hosting => self.render_hosting_page(t, cx),
            Page::Host(_) => match self.host.clone() {
                Some(host) => host.update(cx, |h, cx| {
                    areas.extend(h.scroll_handles());
                    h.render_page(t, cx)
                }),
                None => self.render_hosting_page(t, cx),
            },
            Page::Setup => self.render_setup(t, window, cx),
        };
        let mut sheet = self.sheets(t, window, cx);
        if sheet.is_none() && self.shows_host_sheets() {
            sheet = self
                .host
                .clone()
                .and_then(|h| h.update(cx, |h, cx| h.render_sheet(t, window, cx)));
        }
        self.sheet_keyboard(sheet.is_some(), window, cx);
        // As large as the window, as the sheet's scrim is: the scrim fills
        // what it is in.
        let sheet = sheet.map(|s| {
            div()
                .absolute()
                .inset_0()
                .track_focus(&self.sheet_focus)
                .child(s)
        });
        let menu = self.host_menu(t, cx);
        helio_ui::scroll_areas(areas);
        // Each page fades in as it is picked, as the sidebar's pill slides to
        // it; setup's steps too.
        let shown = gpui::ElementId::Name(match self.page {
            Page::Host(p) => format!("page-host-{p:?}-{:?}", self.host_conn(cx)).into(),
            Page::Setup => format!("page-setup-{:?}", self.setup.step).into(),
            page => format!("page-{page:?}").into(),
        });
        let page = helio_ui::fade_in(div().size_full().flex().flex_col().child(page), shown, 0.0);
        let setup = self.page == Page::Setup;
        let sidebar_divider = (!setup).then(|| self.sidebar_divider(cx));
        self.on_actions(div().key_context("HelioApp").track_focus(&self.focus), cx)
            .on_action(
                cx.listener(|this, _: &helio_ui::FocusNext, window, cx| {
                    this.tab(false, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &helio_ui::FocusPrevious, window, cx| {
                    this.tab(true, window, cx)
                }),
            )
            .capture_key_down(
                cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                    this.menu_keys(e, window, cx)
                }),
            )
            .on_drag_move(cx.listener(
                |this, e: &gpui::DragMoveEvent<helio_ui::DividerDrag>, window, cx| {
                    this.drag_divider(f32::from(e.event.position.x), window, cx)
                },
            ))
            .size_full()
            .relative()
            .flex()
            .font_family(helio_ui::ui_font())
            .text_color(t.primary)
            .text_size(px(Type::BODY))
            // A click hides the ring the keyboard showed.
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    if helio_ui::clicked() {
                        cx.notify();
                    }
                }),
            )
            // Setup is the whole window, without the sidebar, near solid to
            // read through.
            .when(!setup, |d| d.child(self.sidebar(t, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .bg(if setup { t.reading } else { t.background })
                    .child(page),
            )
            .children(sidebar_divider)
            .children(menu)
            .children(sheet)
            .children(helio_ui::resize_handles(window))
            .children(helio_ui::caption_buttons(window, t))
    }
}

impl HelioApp {
    /// Whether the host's sheets (a device's permissions, unpairing, a
    /// confirmation) open over this page: the host's pages', its settings'
    /// and setup's pairing step's.
    fn shows_host_sheets(&self) -> bool {
        matches!(
            self.page,
            Page::Host(_) | Page::Settings(crate::settings::Tab::Hosting) | Page::Setup
        )
    }

    /// The host's connection, while there is a host: its pages change with
    /// it (signed out, not running, ready).
    fn host_conn(&self, cx: &App) -> Option<crate::host::worker::Conn> {
        self.host
            .as_ref()
            .map(|h| h.read(cx).snapshot().conn.clone())
    }
}

/// A page's scrolling body, its content in a centred column, the bar beside
/// it.
pub fn page_body(
    id: &'static str,
    scroll: &gpui::ScrollHandle,
    t: Theme,
    max_width: f32,
    content: impl IntoElement,
) -> impl IntoElement {
    helio_ui::scrolled(
        div()
            .id(id)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .px(px(28.0))
                    .pb(px(32.0))
                    .child(div().w_full().min_w_0().max_w(px(max_width)).child(content)),
            ),
        gpui::ElementId::Name(format!("{id}-bar").into()),
        scroll,
        t,
    )
}

pub fn sheet_text(text: impl Into<SharedString>, t: Theme) -> gpui::Div {
    div()
        .text_size(px(Type::BODY))
        .line_height(px(18.0))
        .text_color(t.secondary)
        .child(text.into())
}

/// A sheet's buttons, at its bottom right, the one that acts last.
pub fn sheet_buttons() -> gpui::Div {
    div().pt(px(8.0)).flex().justify_end().gap(px(8.0))
}

fn info(label: &'static str, value: String, t: Theme) -> AnyElement {
    div()
        .min_h(px(38.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .text_size(px(Type::BODY))
                .text_color(t.secondary)
                .child(label),
        )
        .child(div().text_size(px(Type::BODY)).child(value))
        .into_any_element()
}

/// "Mac" or "PC": what the user calls this computer.
pub fn device_word() -> &'static str {
    if cfg!(target_os = "macos") {
        "Mac"
    } else {
        "PC"
    }
}
