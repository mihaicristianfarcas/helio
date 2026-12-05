//! HELIO_UI_DEMO: driving the window without clicking, for checks and screenshots (see docs/ui.md).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{Context, Window};

use crate::settings::Tab;

use super::{HelioApp, Page};

/// How many steps `scroll=` takes, and how far apart: a touchpad's events
/// at 120 Hz, for half a second.
const DEMO_SCROLL_STEPS: u32 = 60;
const DEMO_SCROLL_EVERY: Duration = Duration::from_millis(8);
/// How long after a `key=` the next step comes: the page it changed has
/// drawn by then (a frame at 60 Hz is 17 ms).
const DEMO_KEY_SETTLE: Duration = Duration::from_millis(150);

/// HELIO_UI_DEMO drives the UI for automated checks and screenshots, a
/// comma-separated list: `pair=HOST[:PORT]` opens the pairing sheet, `add`
/// the add-host sheet, `alone` leaves out the hosts found on the network,
/// `hosts-sample` lists made-up hosts instead of the real ones, `size=WxH` makes the window that size (points), to see a long page
/// whole, `sidebar=W` and `panel=W` the sidebar and an agent session's
/// side panel that wide, as dragged (points, within their limits), `unpair=NAME` its confirmation, `menu=NAME` a host's menu,
/// `open=ID` opens the select with that id (`fps`, `codec`),
/// `settings[=video|audio|input|agents]` a settings page,
/// `command=on|off|elsewhere|taken|unavailable|busy` the `helio` command
/// in that state (General's Command line row; its button then changes
/// nothing on the system), `command-install` and `command-remove` its
/// button pressed, for real,
/// `agents[=setup|sample|sample-live|sample-ask]` the Agents page (the setup page or a
/// sample session), `chat=MESSAGE` a message to the agent session (a new one
/// on the first agent host; each waits for the turn before it), `stream=NAME` streams from that host,
/// `stop-after=SECS` ends a stream after that long as the user would,
/// `update` and `update-main` make the update check say there is a newer
/// release, or newer commits on main, `installs` makes this copy install
/// updates (as a release does), `installing` and `install-failed` show an
/// installation under way or one that did not take, `install` installs the
/// latest release as Install and Restart does, `updates` opens its
/// sheet, `menus`
/// writes the menu bar to the log, `scroll=DY` scrolls the page as a
/// touchpad does (`DEMO_SCROLL_STEPS` steps of DY points, down when
/// positive), `key=KEYS` presses keys as GPUI writes them (`tab`,
/// `shift-tab`, `down`, `cmd-2`, `enter`), `snapshot=PATH` saves the window as
/// a PNG, `quit` quits after it.
#[derive(Default)]
pub(super) struct Demo {
    actions: Vec<String>,
    /// End the stream after this long, as the user would.
    pub(super) stop_after: Option<Duration>,
    /// When the next step is due.
    pub(super) at: Option<Instant>,
    snapshot: Option<PathBuf>,
    quit: bool,
    /// Close the window when the rest is done, as its close button does
    /// (with hosting on, the app stays behind the host's icon).
    close: bool,
    /// The snapshot is of a stream's page, taken while it runs.
    during_stream: bool,
}

impl Demo {
    /// The steps `HELIO_UI_DEMO` asks for, if it is set.
    pub(super) fn from_env() -> Demo {
        let mut demo = Demo::default();
        if let Ok(spec) = std::env::var("HELIO_UI_DEMO") {
            for part in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if let Some(path) = part.strip_prefix("snapshot=") {
                    demo.snapshot = Some(PathBuf::from(path));
                } else if let Some(secs) = part.strip_prefix("stop-after=") {
                    demo.stop_after = secs.parse().ok().map(Duration::from_secs_f64);
                } else if part == "quit" {
                    demo.quit = true;
                } else if part == "close" {
                    demo.close = true;
                } else {
                    demo.actions.push(part.to_string());
                }
            }
            demo.at = Some(Instant::now() + Duration::from_millis(1500));
        }
        demo
    }

    /// Whether `HELIO_UI_DEMO` still has steps, a snapshot or a timed stop.
    pub(super) fn active(&self) -> bool {
        self.at.is_some() || self.stop_after.is_some()
    }

    /// Whether the next steps are for while a stream runs (its page, the
    /// log-in window, a wait).
    pub(super) fn runs_during_stream(&self) -> bool {
        self.during_stream
            || self
                .actions
                .iter()
                .any(|a| a == "desktop" || a.ends_with("-login") || a.starts_with("wait="))
    }
}

impl HelioApp {
    /// `scroll=DY`: touchpad scroll events over the middle of the page, as
    /// the system sends them, each its own frame. Built with the
    /// `frame-times` feature, the log then says how long GPUI took to draw
    /// the frames meanwhile.
    fn demo_scroll(&mut self, dy: f32, window: &mut Window, cx: &mut Context<Self>) {
        let size = window.viewport_size();
        let position = gpui::point(size.width * 0.6, size.height * 0.5);
        self.demo.at = Some(
            Instant::now() + DEMO_SCROLL_EVERY * DEMO_SCROLL_STEPS + Duration::from_millis(400),
        );
        // Dispatched outside any update of the app's view, whose own
        // elements take the events.
        cx.spawn_in(window, async move |_, cx| {
            #[cfg(feature = "frame-times")]
            let before = cx.update(|window, _| window.frame_duration_snapshot()).ok();
            for _ in 0..DEMO_SCROLL_STEPS {
                let event = gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                    position,
                    delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-dy))),
                    modifiers: gpui::Modifiers::default(),
                    touch_phase: gpui::TouchPhase::Moved,
                });
                cx.update(|window, cx| {
                    window.dispatch_event(event, cx);
                })
                .ok();
                cx.background_executor().timer(DEMO_SCROLL_EVERY).await;
            }
            #[cfg(feature = "frame-times")]
            {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let after = cx.update(|window, _| window.frame_duration_snapshot()).ok();
                if let (Some(before), Some(after)) = (before, after) {
                    let mut drawn = after.draw_duration_histogram;
                    if drawn.subtract(&before.draw_duration_histogram).is_ok() {
                        let ms = |ns: u64| ns as f64 / 1e6;
                        tracing::info!(
                            frames = drawn.len(),
                            median_ms = ms(drawn.value_at_quantile(0.5)),
                            p95_ms = ms(drawn.value_at_quantile(0.95)),
                            max_ms = ms(drawn.max()),
                            "demo: drawing while scrolling"
                        );
                    }
                }
            }
        })
        .detach();
    }

    /// `key=KEYS`: the keys pressed and let go, as the system sends them:
    /// through the key bindings to what has the keyboard (Return and Space
    /// click what has it as they are let go).
    fn demo_key(&mut self, keys: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(keystroke) = gpui::Keystroke::parse(keys) else {
            tracing::warn!(keys, "demo: no such keys");
            return;
        };
        self.demo.at = Some(Instant::now() + DEMO_KEY_SETTLE);
        // Dispatched outside any update of the app's view, which handles it.
        cx.spawn_in(window, async move |_, cx| {
            cx.update(|window, cx| {
                window.dispatch_keystroke(keystroke.clone(), cx);
                window.dispatch_event(
                    gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    /// One step of the demo driver; returns whether it still has work to do.
    pub(super) fn demo_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.streams.first().map(|s| (s.id, s.since)) {
            None => self.run_demo(window, cx),
            Some((id, since)) => {
                if self.demo.runs_during_stream() {
                    self.run_demo(window, cx);
                }
                if let Some(after) = self.demo.stop_after {
                    if since.elapsed() >= after {
                        self.demo.stop_after = None;
                        tracing::info!("demo: ending the stream");
                        self.stream_ended(id, None, window, cx);
                    }
                }
            }
        }
        self.demo.active()
    }

    pub(super) fn run_demo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.demo.at.is_none_or(|at| Instant::now() < at) {
            return;
        }
        if !self.demo.actions.is_empty()
            && !self.demo.actions.iter().any(|a| a.starts_with("stream="))
        {
            // An occluded window is not redrawn: bring it forward.
            window.activate_window();
            cx.activate(true);
        }
        let mut queue = std::mem::take(&mut self.demo.actions).into_iter();
        while let Some(action) = queue.next() {
            // chat=MESSAGE: to the (first) agent session, once it is idle; a
            // new one on the first agent host if there is none.
            if let Some(message) = action.strip_prefix("chat=") {
                if self.agents.chats.iter().any(|c| c.busy()) {
                    self.demo.actions.push(action);
                    self.demo.actions.extend(queue);
                    break;
                }
                match self
                    .agents
                    .chats
                    .first()
                    .map(|c| (c.id, c.composer.clone()))
                {
                    Some((id, composer)) => {
                        composer.update(cx, |f, cx| f.set_text(message.to_string(), cx));
                        self.chat_send(id, cx);
                    }
                    None => {
                        self.page = Page::Agents;
                        self.demo_new_chat(message, window, cx);
                    }
                }
                self.demo.actions.extend(queue);
                break;
            }
            // desktop: the (first) own desktop session's page, while it
            // streams (as the Dock icon brings the window back).
            if action == "desktop" {
                match self.streams.iter().find(|s| s.chat.is_none()).map(|s| s.id) {
                    Some(id) => {
                        self.page = Page::Desktop(id);
                        helio_ui::set_window_visible(window, true);
                        self.demo.during_stream = true;
                        self.demo.at = Some(Instant::now());
                    }
                    None => self.demo.actions.push(action),
                }
                continue;
            }
            // wait=SECS: the next steps that much later.
            if let Some(secs) = action
                .strip_prefix("wait=")
                .and_then(|s| s.parse::<f64>().ok())
            {
                self.demo.at = Some(Instant::now() + Duration::from_secs_f64(secs));
                self.demo.actions.extend(queue);
                break;
            }
            // close-login: close the log-in window as its close button does,
            // and take the snapshot whatever streams are left.
            if action == "close-login" || action == "vanish-login" {
                #[cfg(target_os = "macos")]
                if let Some(s) = self.streams.iter().find(|s| s.chat.is_some()) {
                    if action == "close-login" {
                        s.session.perform_close();
                    } else {
                        s.session.order_out();
                    }
                }
                self.demo.during_stream = true;
                continue;
            }
            // step=N: show step N of the (first) agent session; panel-end:
            // scroll its panel to the bottom.
            if let Some(n) = action
                .strip_prefix("step=")
                .and_then(|v| v.parse::<usize>().ok())
            {
                if let Some(c) = self.agents.chats.first_mut() {
                    c.select_step(n.saturating_sub(1));
                }
                continue;
            }
            if action == "panel-end" {
                if let Some(c) = self.agents.chats.first() {
                    c.panel_scroll.scroll_to_bottom();
                }
                continue;
            }
            // scroll=DY: the page scrolled as a touchpad scrolls it; the
            // next steps once it is done.
            if let Some(dy) = action
                .strip_prefix("scroll=")
                .and_then(|v| v.parse::<f32>().ok())
            {
                self.demo_scroll(dy, window, cx);
                self.demo.actions.extend(queue);
                break;
            }
            // key=KEYS: pressed; the next steps once the window has drawn
            // what they did.
            if let Some(keys) = action.strip_prefix("key=") {
                self.demo_key(keys, window, cx);
                self.demo.actions.extend(queue);
                break;
            }
            // login: log in to the (first) agent session's desktop.
            if action == "login" {
                if let Some(id) = self.agents.chats.first().map(|c| c.id) {
                    self.chat_log_in(id, cx);
                }
                continue;
            }
            if action == "update" {
                self.updates.pretend(Some(helio_update::Update::Release {
                    version: "1.1.0".into(),
                    url: format!("{}/releases", helio_update::REPOSITORY),
                }));
            } else if action == "update-main" {
                self.updates.pretend(Some(helio_update::Update::Commits {
                    ahead: 4,
                    url: format!("{}/commits/main", helio_update::REPOSITORY),
                }));
            } else if action == "installs" {
                helio_update::install::pretend_available();
            } else if action == "installing" {
                helio_update::install::pretend_available();
                self.updates
                    .pretend_install(Some(helio_update::Install::Downloading {
                        done: 21_400_000,
                        total: 49_400_000,
                    }));
            } else if action == "install-failed" {
                helio_update::install::pretend_available();
                self.updates
                    .pretend_install(Some(helio_update::Install::Failed(
                        "the download is not the file the release lists (its SHA-256 \
                            differs)"
                            .into(),
                    )));
            } else if action == "install" {
                // As Install and Restart: the latest release, for real.
                self.update_sheet = true;
                self.updates.install();
            } else if action == "updates" {
                // The sheet as it is, without asking GitHub.
                self.update_sheet = true;
            } else if action == "menus" {
                for line in helio_ui::desktop::menu_bar() {
                    tracing::info!(target: "menu_bar", "{line}");
                }
                for line in crate::host::tray::HostIcon::menu_lines(cx) {
                    tracing::info!(target: "tray_menu", "{line}");
                }
            } else if let Some(name) = action.strip_prefix("host=") {
                // This computer's pages, once there is a host to show.
                match crate::host::Page::parse(name) {
                    Some(p) if self.host.is_some() => self.set_page(Page::Host(p), cx),
                    Some(_) => self.demo.actions.push(action),
                    None => tracing::warn!(name, "no such page of This computer"),
                }
            } else if action == "hosting-page" {
                self.set_page(Page::Hosting, cx);
            } else if let Some(to) = action.strip_prefix("switch=") {
                // Hosting turned on or off, as the switch does: for real
                // (HELIO_HOST_PROGRAM picks a test host).
                let on = to == "on";
                self.hosting.update(cx, |h, cx| h.turn(on, cx));
            } else if let Some(name) = action.strip_prefix("permissions=") {
                match &self.host {
                    Some(host) => host.update(cx, |h, cx| h.demo_permissions(name, cx)),
                    None => self.demo.actions.push(action),
                }
            } else if let Some(address) = action.strip_prefix("pair=") {
                self.pair_with(address.to_string(), address.to_string(), false, cx);
            } else if action == "add" {
                self.show_add_host(window, cx);
            } else if action == "alone" {
                self.model.alone = true;
                self.model.rebuild();
            } else if action == "hosts-sample" {
                self.model.sample = true;
                self.model.searching = false;
                self.model.rebuild();
            } else if let Some((w, h)) = action
                .strip_prefix("size=")
                .and_then(|v| v.split_once('x'))
                .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
            {
                window.resize(gpui::size(gpui::px(w), gpui::px(h)));
            } else if let Some(w) = action
                .strip_prefix("sidebar=")
                .and_then(|w| w.parse::<f32>().ok())
            {
                self.layout.layout.sidebar = Some(w);
            } else if let Some(w) = action
                .strip_prefix("panel=")
                .and_then(|w| w.parse::<f32>().ok())
            {
                self.layout.layout.panel = Some(w);
            } else if let Some(name) = action.strip_prefix("unpair=") {
                match self.model.items.iter().find(|i| i.name == name).cloned() {
                    Some(item) => self.confirm_unpair(&item, cx),
                    None => self.demo.actions.push(action),
                }
            } else if let Some(id) = action.strip_prefix("open=") {
                helio_ui::open_select(id);
            } else if let Some(name) = action.strip_prefix("menu=") {
                match self.model.items.iter().find(|i| i.name == name).cloned() {
                    Some(item) => {
                        let at = window.bounds().size;
                        self.menu = Some((item, gpui::point(at.width * 0.32, at.height * 0.42)));
                    }
                    None => self.demo.actions.push(action),
                }
            } else if let Some(rest) = action.strip_prefix("agents") {
                let what = rest.trim_start_matches('=');
                if what == "setup" {
                    self.page = Page::Settings(Tab::Agents);
                } else {
                    self.page = Page::Agents;
                    self.agents_demo(what, window, cx);
                }
            } else if let Some(tab) = action.strip_prefix("settings") {
                self.page = Page::Settings(Tab::parse(tab.trim_start_matches('=')));
            } else if action == "command-install" {
                self.change_command(true, cx);
            } else if action == "command-remove" {
                self.change_command(false, cx);
            } else if let Some(name) = action.strip_prefix("command=") {
                if name == "busy" {
                    self.command_demo = Some(crate::command::State::Off);
                    self.command_change = Some(true);
                } else {
                    self.command_demo = crate::command::State::demo(name);
                }
            } else if let Some(name) = action.strip_prefix("stream=") {
                match self.model.items.iter().find(|i| i.name == name).cloned() {
                    Some(item) => self.stream(&item, false, window, cx),
                    // Not listed yet: try again next tick.
                    None => self.demo.actions.push(action),
                }
            }
        }
        cx.notify();
        // A stream started (or still to end), or an agent at work: the
        // snapshot waits for it.
        if self.agents.is_running()
            && !self
                .agents
                .chats
                .iter()
                .any(|c| c.title == "Clean up the Downloads folder")
            || !self.streams.is_empty() && !self.demo.during_stream
        {
            return;
        }
        if self.demo.stop_after.is_some()
            && self.demo.actions.iter().any(|a| a.starts_with("stream="))
        {
            return;
        }
        if !self.demo.actions.is_empty() {
            return;
        }
        // A last `wait=` holds the snapshot and the quit too (they are not
        // steps): `switch=on,wait=20,quit` sees the switch through.
        if self.demo.at.is_some_and(|at| at > Instant::now()) {
            return;
        }
        match &self.demo.snapshot {
            Some(path) => {
                // Let the page settle for a moment first.
                if self
                    .demo
                    .at
                    .is_some_and(|at| at.elapsed() > Duration::from_millis(900))
                {
                    match helio_ui::snapshot(window, path) {
                        Ok(()) => tracing::info!(path = %path.display(), "snapshot saved"),
                        Err(e) => tracing::warn!(error = e, "snapshot not saved"),
                    }
                    self.demo.snapshot = None;
                    self.demo.at = None;
                    if self.demo.quit {
                        cx.quit();
                    } else if self.demo.close {
                        window.remove_window();
                    }
                }
            }
            None => {
                self.demo.at = None;
                if self.demo.quit {
                    cx.quit();
                } else if self.demo.close {
                    window.remove_window();
                }
            }
        }
    }
}
