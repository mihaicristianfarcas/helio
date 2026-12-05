//! The app's own settings (General, Hosting, Updates), Moonlight's (video,
//! audio, input) and the agents' setup, one page each: cards of
//! labelled rows, each saying what it does. General's Command line row puts
//! `helio` on the PATH and takes it off (`crate::command`); its Help rows
//! dispatch the Help menu's actions (`helio_ui::menus`), so Windows and
//! Linux, which have no menu bar, report a bug and find the logs the same
//! way a Mac does.

use gpui::{div, prelude::*, px, AnyElement, App, Context, SharedString, Window};
use helio_proto::control::{codec, video};
use helio_ui::login::LoginItem;
use helio_ui::{button, rows, section, select, setting, slider, switch, Choice, Theme, Type};

use crate::app::{page_body, HelioApp};
use crate::command::{self, State as CommandState};
use crate::prefs::{parse_size, Prefs, FRAME_RATES, RESOLUTIONS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    General,
    Video,
    Audio,
    Input,
    Agents,
    Hosting,
    Updates,
}

impl Tab {
    pub fn parse(s: &str) -> Tab {
        match s {
            "general" => Tab::General,
            "audio" => Tab::Audio,
            "input" => Tab::Input,
            "agents" => Tab::Agents,
            "hosting" => Tab::Hosting,
            "updates" => Tab::Updates,
            _ => Tab::Video,
        }
    }
}

/// The app at login, without its window: only the host's icon, with
/// hosting on (`--background`); nothing, and it quits, with hosting off.
const AT_LOGIN: LoginItem = LoginItem {
    id: crate::host::tray::APP_ID,
    name: "Helio",
    args: &["--background"],
};

/// Moonlight's streaming shortcut chord, as this platform writes it.
pub fn chord(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌃⌥⇧{key}")
    } else {
        format!("Ctrl+Alt+Shift+{key}")
    }
}

pub fn mbps(kbps: u32) -> String {
    if kbps >= 10_000 || kbps.is_multiple_of(1000) {
        format!("{} Mbps", kbps / 1000)
    } else {
        format!("{:.1} Mbps", kbps as f64 / 1000.0)
    }
}

const MAX_MBPS: f32 = 150.0;

impl HelioApp {
    pub fn render_settings(
        &mut self,
        tab: Tab,
        t: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, subtitle, body): (&str, &str, AnyElement) = match tab {
            Tab::General => (
                "General",
                "Helio itself: when it opens, its command line, setting it up again, and \
                    reporting a bug.",
                self.general(t, cx),
            ),
            Tab::Hosting => (
                "Hosting",
                "Let your other devices play this computer.",
                self.hosting_settings(t, cx),
            ),
            Tab::Updates => (
                "Updates",
                "Helio's version, and how it hears of a newer one.",
                self.updates_page(t, cx),
            ),
            Tab::Video => (
                "Video",
                "How streams look. Changes apply to the next stream.",
                self.video(t, window, cx),
            ),
            Tab::Audio => ("Audio", "What you hear while streaming.", self.audio(t, cx)),
            Tab::Input => (
                "Input",
                "The keyboard, the mouse and controllers.",
                self.input(t, cx),
            ),
            Tab::Agents => (
                "Agent setup",
                "Who does the thinking, how far a run may go, and where.",
                self.render_agent_setup(t, window, cx),
            ),
        };
        // The host's own settings of this kind, after the app's: only while
        // hosting is on (a computer that only plays has none).
        let hosted = self
            .host
            .clone()
            .map(|h| h.update(cx, |h, cx| h.settings_for(tab, t, cx)))
            .unwrap_or_default();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(helio_ui::page_strip())
            .child(page_body(
                "settings-page",
                &self.page_scroll,
                t,
                helio_ui::Metrics::PAGE,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(22.0))
                    .child(helio_ui::page_header(title, Some(subtitle.into()), None, t))
                    .child(body)
                    .children(hosted),
            ))
            .into_any_element()
    }

    /// A switch bound to one preference.
    #[allow(clippy::too_many_arguments)]
    fn toggle(
        &self,
        id: &'static str,
        label: &str,
        detail: impl Into<SharedString>,
        get: fn(&Prefs) -> bool,
        set: fn(&mut Prefs, bool),
        enabled: bool,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.weak_entity();
        setting(
            label.to_string(),
            Some(detail.into()),
            switch(id, get(&self.prefs), t)
                .disabled(!enabled)
                .on_toggle(move |on, _, cx| {
                    let _ = this.update(cx, |app, cx| {
                        set(&mut app.prefs, on);
                        app.save_prefs(cx);
                    });
                }),
            t,
        )
        .when(!enabled, |d| d.opacity(0.55))
        .into_any_element()
    }

    /// Apply `f` to the preferences from a control's callback.
    fn prefs_setter<T: 'static>(
        &self,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Prefs, T) + 'static,
    ) -> impl Fn(T, &mut Window, &mut App) + 'static {
        let this = cx.weak_entity();
        move |v, _, cx| {
            let _ = this.update(cx, |app, cx| {
                f(&mut app.prefs, v);
                app.save_prefs(cx);
            });
        }
    }

    /// General: opening at login (for the host's icon, with hosting on),
    /// `helio` in terminals, and setup again.
    fn general(&mut self, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut startup = Vec::new();
        if helio_ui::login::supported() {
            let this = cx.weak_entity();
            let on = std::env::current_exe().is_ok_and(|exe| AT_LOGIN.enabled(&exe));
            startup.push(
                setting(
                    "Open at login",
                    Some(
                        format!(
                            "With hosting on, Helio's icon is in the {} from the moment you log \
                                in, without its window: what the host is doing and a device \
                                asking to pair are a click away. The host itself runs either way.",
                            if cfg!(target_os = "macos") {
                                "menu bar"
                            } else if cfg!(windows) {
                                "notification area"
                            } else {
                                "system tray"
                            }
                        )
                        .into(),
                    ),
                    switch("at-login", on, t).on_toggle(move |on, _, cx| {
                        let done = std::env::current_exe()
                            .map_err(|e| e.to_string())
                            .and_then(|exe| AT_LOGIN.set(&exe, on));
                        let _ = this.update(cx, |app, cx| {
                            match done {
                                Ok(()) => tracing::info!(on, "open at login"),
                                Err(e) => app.show_alert("Open at login did not change", &e, cx),
                            }
                            cx.notify();
                        });
                    }),
                    t,
                )
                .into_any_element(),
            );
        }
        let set_up = button("set-up-again", "Set Up Again…", t)
            .on_click(cx.listener(|this, _, _, cx| this.setup_again(cx)));
        div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .when(!startup.is_empty(), |d| {
                d.child(section("Startup", t).child(rows(startup, t)))
            })
            .child(section("Command line", t).child(rows([self.command_row(t, cx)], t)))
            .child(
                section("Setup", t).child(rows(
                    [setting(
                        "Set up Helio again",
                        Some(
                            "What this computer is for, what it must allow to be played, and \
                                how to pair, step by step."
                                .into(),
                        ),
                        set_up,
                        t,
                    )
                    .into_any_element()],
                    t,
                )),
            )
            .child(section("Help", t).child(rows(Self::help_rows(t), t)))
            .into_any_element()
    }

    /// Help's rows: the bug form, and the logs it asks for.
    fn help_rows(t: Theme) -> [AnyElement; 2] {
        let report = button("report-bug", "Report a Bug…", t).on_click(|_, window, cx| {
            window.dispatch_action(Box::new(helio_ui::menus::ReportBug), cx)
        });
        let logs = button("show-logs", "Show Logs", t).on_click(|_, window, cx| {
            window.dispatch_action(Box::new(helio_ui::menus::ShowLogs), cx)
        });
        [
            setting(
                "Report a bug",
                Some(
                    "Opens Helio's bug form on GitHub in your browser, with this version and \
                        system filled in. Nothing is sent until you submit it there."
                        .into(),
                ),
                report,
                t,
            )
            .into_any_element(),
            setting(
                "Logs",
                Some(
                    "Shows Helio's log in its folder: a bug report asks for it. Logs hold no \
                        PIN, password or key."
                        .into(),
                ),
                logs,
                t,
            )
            .into_any_element(),
        ]
    }

    /// The Command line row: where `helio` stands, and the button that
    /// changes it.
    fn command_row(&mut self, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let state = self.command_demo.clone().unwrap_or_else(command::state);
        // What the button does (`Some(true)`: install), and the row's line.
        let (does, line): (Option<bool>, String) = match state {
            CommandState::Off => (
                Some(true),
                format!(
                    "Stream, pair and turn hosting on or off from a terminal. Install puts helio \
                        on the PATH of terminals opened from now on. {}",
                    command::HOW
                ),
            ),
            CommandState::On => (
                Some(false),
                "helio is on the PATH: type helio --help in a terminal opened since. It goes \
                    when Helio does."
                    .into(),
            ),
            CommandState::Elsewhere(at) => (
                Some(true),
                format!(
                    "helio leads to another copy of Helio ({}): Install makes it this one's.",
                    at.display()
                ),
            ),
            CommandState::Taken(at) => (
                None,
                format!(
                    "{} is another program, left as it is: Helio's command can go there once it \
                        is gone.",
                    at.display()
                ),
            ),
            CommandState::Unavailable(why) => (None, why),
        };
        let label = match (self.command_change, does) {
            (Some(true), _) => "Installing…",
            (Some(false), _) => "Removing…",
            (None, Some(false)) => "Remove",
            (None, _) => "Install",
        };
        let control = button("command-line", label, t)
            .disabled(self.command_change.is_some() || does.is_none())
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(on) = does {
                    app.change_command(on, cx);
                }
            }));
        setting("The helio command", Some(line.into()), control, t).into_any_element()
    }

    /// Put `helio` on the PATH (`on`) or take it off, off the window's
    /// thread: on a Mac it waits for an administrator's password. A state
    /// made up for HELIO_UI_DEMO changes nothing on the system.
    pub(crate) fn change_command(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.command_change.is_some() {
            return;
        }
        if let Some(state) = &mut self.command_demo {
            *state = if on {
                CommandState::On
            } else {
                CommandState::Off
            };
            cx.notify();
            return;
        }
        self.command_change = Some(on);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            if on {
                command::install()
            } else {
                command::remove()
            }
        });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |app, cx| {
                app.command_change = None;
                match done {
                    Ok(done) => tracing::info!(on, ?done, "the helio command"),
                    Err(e) => {
                        let title = if on {
                            "helio was not put on the PATH"
                        } else {
                            "helio was not taken off the PATH"
                        };
                        app.show_alert(title, &e, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Updates: the channel the check follows, and the version.
    fn updates_page(&mut self, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let check = cx.weak_entity();
        section("", t)
            .child(rows(
                [
                    helio_ui::updates::channel_setting(
                        "update-channel",
                        &crate::app::UPDATE_APP,
                        self.prefs.update_channel(),
                        t,
                        self.prefs_setter(cx, |p, channel| p.updates = Some(channel)),
                    )
                    .into_any_element(),
                    helio_ui::updates::version_setting(
                        &crate::app::UPDATE_APP,
                        &self.update_status,
                        t,
                        move |_, cx| {
                            let _ = check.update(cx, |app, cx| app.show_updates(true, cx));
                        },
                    )
                    .into_any_element(),
                ],
                t,
            ))
            .into_any_element()
    }

    fn video(&mut self, t: Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let native = self.native(window, cx);
        let p = self.prefs.clone();

        // Resolution: this display, a Mac's scaled desktop, the named sizes,
        // and a custom size when one was set (imported from Moonlight).
        let mut values: Vec<String> = vec!["native".into()];
        let mut choices = vec![Choice::new(format!(
            "This display ({} × {})",
            native.width, native.height
        ))];
        if let Some((dw, dh)) = native.desktop.filter(|(dw, _)| *dw != native.width) {
            values.push("desktop".into());
            choices.push(Choice::new(format!("Scaled desktop ({dw} × {dh})")));
        }
        for (value, name) in RESOLUTIONS {
            values.push(value.into());
            let (w, h) = parse_size(value).unwrap_or_default();
            choices.push(Choice::new(name).detail(format!("{w} × {h}")));
        }
        if !p.is_listed_resolution() {
            let (w, h) = parse_size(&p.resolution).unwrap_or_default();
            let (w, h) = helio_client::aspect::fit_standard_ratio(w, h);
            values.push(p.resolution.clone());
            choices.push(Choice::new(format!("Custom ({w} × {h})")));
        }
        let res_index = values.iter().position(|v| *v == p.resolution);
        let resolution = select("resolution", choices, res_index, t)
            .width(230.0)
            .on_select(self.prefs_setter(cx, move |p, i: usize| p.resolution = values[i].clone()));

        let mut fps_values = vec![0u32];
        let mut fps_choices = vec![Choice::new(format!(
            "This display ({} FPS)",
            native.max_fps
        ))];
        for f in FRAME_RATES
            .into_iter()
            .filter(|f| *f <= native.max_fps.max(60))
        {
            fps_values.push(f);
            fps_choices.push(Choice::new(format!("{f} FPS")));
        }
        let fps_index = fps_values.iter().position(|v| *v == p.fps);
        let fps = select("fps", fps_choices, fps_index, t)
            .width(230.0)
            .on_select(self.prefs_setter(cx, move |p, i: usize| p.fps = fps_values[i]));

        let default_kbps = p.default_bitrate_kbps(&native);
        let (w, h, f) = p.mode(&native);
        let shown = if p.auto_bitrate {
            default_kbps
        } else {
            p.bitrate_kbps
        };
        let bitrate = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                slider(
                    "bitrate",
                    (shown as f32 / 1000.0 - 1.0) / (MAX_MBPS - 1.0),
                    170.0,
                    t,
                )
                .disabled(p.auto_bitrate)
                .on_change(self.prefs_setter(cx, |p, v: f32| {
                    p.bitrate_kbps = ((1.0 + v * (MAX_MBPS - 1.0)).round() as u32) * 1000;
                })),
            )
            .child(
                div()
                    .w(px(64.0))
                    .text_size(px(Type::SMALL))
                    .text_color(if p.auto_bitrate {
                        t.tertiary
                    } else {
                        t.primary
                    })
                    .child(mbps(shown)),
            );

        // What this computer can show: HDR and 4:4:4 are offered where so.
        let can = helio_client::session::video_caps(video::HDR | video::YUV444, codec::HEVC);
        // AV1 where this computer decodes it (a Mac with an AV1 decoder).
        let av1 = helio_client::session::decodes_av1();
        let codecs: Vec<&'static str> = if av1 {
            vec!["auto", "av1", "hevc", "h264"]
        } else {
            vec!["auto", "hevc", "h264"]
        };
        let labels: Vec<&'static str> = codecs
            .iter()
            .map(|c| match *c {
                "av1" => "AV1",
                "hevc" => "HEVC (H.265)",
                "h264" => "H.264",
                _ => "Automatic",
            })
            .collect();
        let codec = select(
            "codec",
            labels,
            codecs.iter().position(|c| *c == p.codec),
            t,
        )
        .width(230.0)
        .on_select(self.prefs_setter(cx, move |p, i: usize| p.codec = codecs[i].into()));
        let display = helio_ui::segmented(
            "display-mode",
            ["Full screen", "Window"],
            if p.fullscreen { 0 } else { 1 },
            t,
        )
        .on_select(self.prefs_setter(cx, |p, i: usize| p.fullscreen = i == 0));

        let imported = self.imported.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(
                section("Picture", t).child(rows(
                    [
                        setting(
                            "Resolution",
                            Some(
                                "The size the host streams at. This display \
                                    matches your screen pixel for pixel."
                                    .into(),
                            ),
                            resolution,
                            t,
                        )
                        .into_any_element(),
                        setting(
                            "Frame rate",
                            Some("Frames per second the host sends.".into()),
                            fps,
                            t,
                        )
                        .into_any_element(),
                        setting(
                            "Video codec",
                            Some(
                                "Automatic uses HEVC when the host offers \
                                    it: sharper at the same bitrate. AV1 is \
                                    sharper still, from a host whose GPU \
                                    encodes it."
                                    .into(),
                            ),
                            codec,
                            t,
                        )
                        .into_any_element(),
                        setting(
                            "Display mode",
                            Some("Where the stream opens.".into()),
                            display,
                            t,
                        )
                        .into_any_element(),
                        self.toggle(
                            "hdr",
                            "HDR",
                            if can & video::HDR != 0 {
                                "High dynamic range from a host whose GPU can encode it: \
                                    highlights brighter than white, in 10-bit colour. \
                                    Needs HEVC or AV1."
                            } else {
                                "This display shows no more than SDR."
                            },
                            |p| p.hdr,
                            |p, v| p.hdr = v,
                            can & video::HDR != 0,
                            t,
                            cx,
                        ),
                        self.toggle(
                            "yuv444",
                            "YUV 4:4:4",
                            if can & video::YUV444 != 0 {
                                "Colour at full resolution: text without coloured \
                                    fringes, for about a fifth more bitrate. From a host \
                                    whose encoder can: NVIDIA, or x264 on Linux; not a Mac."
                            } else {
                                "This computer's decoder does not take 4:4:4 yet."
                            },
                            |p| p.yuv444,
                            |p, v| p.yuv444 = v,
                            can & video::YUV444 != 0,
                            t,
                            cx,
                        ),
                    ],
                    t,
                )),
            )
            .child(
                section("Bitrate", t).child(rows(
                    [
                        self.toggle(
                            "auto-bitrate",
                            "Automatic",
                            format!(
                                "{} for {w} × {h} at {f} FPS, as Moonlight picks it.",
                                mbps(default_kbps)
                            ),
                            |p| p.auto_bitrate,
                            |p, v| p.auto_bitrate = v,
                            true,
                            t,
                            cx,
                        ),
                        setting(
                            "Bitrate",
                            Some(
                                "More is sharper in motion, if the network \
                                    carries it."
                                    .into(),
                            ),
                            bitrate,
                            t,
                        )
                        .when(p.auto_bitrate, |d| d.opacity(0.6))
                        .into_any_element(),
                    ],
                    t,
                )),
            )
            .child(section("Presentation", t).child(rows(
                [
                    self.toggle(
                        "vsync",
                        "V-Sync",
                        "Present frames on the display's refresh. Off lowers latency \
                            slightly and may tear.",
                        |p| p.vsync,
                        |p, v| p.vsync = v,
                        true,
                        t,
                        cx,
                    ),
                    self.toggle(
                        "frame-pacing",
                        "Frame pacing",
                        "One frame per refresh for smoother motion, at about half a \
                            refresh of latency.",
                        |p| p.frame_pacing,
                        |p, v| p.frame_pacing = v,
                        p.vsync,
                        t,
                        cx,
                    ),
                    self.toggle(
                        "stats",
                        "Performance statistics",
                        format!(
                            "An overlay with frame times and the network. Toggle while \
                                streaming with {}.",
                            chord("S")
                        ),
                        |p| p.show_stats,
                        |p, v| p.show_stats = v,
                        true,
                        t,
                        cx,
                    ),
                    self.toggle(
                        "warnings",
                        "Connection warnings",
                        "A note in the corner while the network loses frames or lags.",
                        |p| p.connection_warnings,
                        |p, v| p.connection_warnings = v,
                        true,
                        t,
                        cx,
                    ),
                ],
                t,
            )))
            .child(
                section("Moonlight", t).child(rows(
                    [setting(
                        "Import from Moonlight",
                        Some(
                            imported
                                .unwrap_or_else(|| {
                                    format!(
                                        "Take over the resolution, \
                                            frame rate, bitrate and the rest Moonlight uses on this {}.",
                                        crate::app::device_word()
                                    )
                                })
                                .into(),
                        ),
                        button("import", "Import", t).on_click(cx.listener(
                            |this, _, window, cx| {
                                let native = this.native(window, cx);
                                this.imported = Some(match this.prefs.import_moonlight(&native) {
                                    Some(done) if done.is_empty() => "Imported.".into(),
                                    Some(done) => format!("Imported: {}.", done.join(", ")),
                                    None => format!(
                                        "Moonlight has no settings on this {}.",
                                        crate::app::device_word()
                                    ),
                                });
                                this.save_prefs(cx);
                            },
                        )),
                        t,
                    )
                    .into_any_element()],
                    t,
                )),
            )
            .into_any_element()
    }

    fn audio(&mut self, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let p = self.prefs.clone();
        let channels = [2u8, 6, 8];
        let layout = select(
            "channels",
            ["Stereo", "5.1 surround", "7.1 surround"],
            channels.iter().position(|c| *c == p.audio_channels),
            t,
        )
        .width(170.0)
        .disabled(!p.audio)
        .on_select(self.prefs_setter(cx, move |p, i: usize| p.audio_channels = channels[i]));
        let layout_detail = if cfg!(target_os = "macos") {
            "Surround reaches your speakers or headphones through macOS, which downmixes \
                or spatializes it."
        } else {
            "Surround reaches your speakers or headphones through the system, which \
                downmixes it if they have fewer channels."
        };
        div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(
                section("", t).child(rows(
                    [
                        self.toggle(
                            "audio",
                            "Stream audio",
                            "Play the host's sound here.",
                            |p| p.audio,
                            |p, v| p.audio = v,
                            true,
                            t,
                            cx,
                        ),
                        setting("Channels", Some(layout_detail.into()), layout, t)
                            .when(!p.audio, |d| d.opacity(0.55))
                            .into_any_element(),
                    ],
                    t,
                )),
            )
            .child(section("While streaming", t).child(rows(
                [
                    self.toggle(
                        "host-audio",
                        "Play on the host too",
                        "Off: the host's speakers stay quiet while you stream, as with Sunshine.",
                        |p| p.host_audio,
                        |p, v| p.host_audio = v,
                        p.audio,
                        t,
                        cx,
                    ),
                    self.toggle(
                        "mute-background",
                        "Mute in the background",
                        "Silence the stream while another app is in front, as Moonlight's \
                            \"mute on focus loss\" does.",
                        |p| p.mute_in_background,
                        |p, v| p.mute_in_background = v,
                        p.audio,
                        t,
                        cx,
                    ),
                ],
                t,
            )))
            .into_any_element()
    }

    fn input(&mut self, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut first = Vec::new();
        if cfg!(target_os = "macos") {
            first.push(self.toggle(
                "cmd-win",
                "Use ⌘ as the Windows key",
                "Command reaches a Windows host as the Windows key; Control stays Control.",
                |p| p.cmd_is_win,
                |p, v| p.cmd_is_win = v,
                true,
                t,
                cx,
            ));
        }
        first.push(self.toggle(
            "share-clipboard",
            "Share the clipboard",
            "Copy on this computer, paste on the host, and back: text, images, files and \
                folders. The host can turn it off. Password managers' copies stay here on macOS and Windows.",
            |p| p.share_clipboard,
            |p, v| p.share_clipboard = v,
            true,
            t,
            cx,
        ));
        first.push(self.toggle(
            "gamepad-mouse",
            "Controller as a mouse",
            "Hold Start (Menu) for a second: the left stick moves the pointer, the right \
                one scrolls, A, B and X click. Hold again to switch back.",
            |p| p.gamepad_mouse,
            |p, v| p.gamepad_mouse = v,
            true,
            t,
            cx,
        ));
        first.push(self.toggle(
            "swap-buttons",
            "Swap mouse buttons",
            "The left button clicks right on the host, and the right one left.",
            |p| p.swap_mouse_buttons,
            |p, v| p.swap_mouse_buttons = v,
            true,
            t,
            cx,
        ));
        first.push(self.toggle(
            "reverse-scroll",
            "Reverse scrolling",
            "The wheel and the trackpad scroll the host the other way from here.",
            |p| p.reverse_scroll,
            |p, v| p.reverse_scroll = v,
            true,
            t,
            cx,
        ));
        let shortcuts = [
            ("Q", "Stop streaming"),
            ("S", "Show or hide statistics"),
            ("Z", "Release or capture the mouse and keyboard"),
            ("M", "Switch the mouse between game and desktop mode"),
            ("D", "Minimize the stream"),
            ("X", "Switch between full screen and a window"),
            ("V", "Type the clipboard on the host"),
            ("T", "Take over from an agent you watch, and hand back"),
        ];
        div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(section("", t).child(rows(first, t)))
            .child(section("Shortcuts while streaming", t).child(rows(
                shortcuts.into_iter().map(|(key, what)| {
                    div()
                        .min_h(px(38.0))
                        .px(px(12.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(Type::BODY))
                                .text_color(t.primary.alpha(0.88))
                                .child(what),
                        )
                        .child(helio_ui::kbd(chord(key), t))
                        .into_any_element()
                }),
                t,
            )))
            .into_any_element()
    }
}
