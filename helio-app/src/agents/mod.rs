//! Agents: sessions with an AI agent that uses one of your hosts. This page
//! starts one (the host, the model, the first message); each session then
//! lives in the sidebar (see `chat`) until you end it. The agent is this
//! device's own identity on the host (paired once, from here), and the model
//! is one you already have: a Claude or ChatGPT plan through Claude Code or
//! Codex, or an API key.
//!
//! The setup (models, keys, limits, which hosts, `Helio mcp` in other
//! agents' settings) is a settings page of its own, also here.

mod setup;

use std::path::PathBuf;

use gpui::{div, prelude::*, px, AnyElement, Context, ElementId, Entity, Window};
use helio_agent::providers::{self, AgentSettings, Approvals, Provider};
use helio_ui::{
    button, chip, field, icon, rows, section, select, setting, Choice, FieldEvent, IconName, Ink,
    Metrics, Radius, TextField, Theme, Type,
};

use crate::app::{page_body, HelioApp, Page};
use crate::chat::{provider_name, Chat};
use crate::settings::Tab;

fn short(p: Provider) -> &'static str {
    provider_name(p)
}

pub struct AgentsState {
    dir: PathBuf,
    pub settings: AgentSettings,
    /// The host a new session is for.
    host: String,
    availability: Vec<(Provider, Result<String, String>)>,
    /// How many checks were asked for, and the one each provider's answer must come from (a
    /// slower, older answer doesn't replace a newer one).
    checks: u64,
    asked: [u64; Provider::ALL.len()],
    key_note: Option<String>,
    mcp_note: Option<String>,
    /// Other agents on this computer, and whether Helio's MCP server is in
    /// their settings (looked at with the providers).
    mcp_apps: Vec<(helio_agent::install::App, helio_agent::install::State)>,
    /// A new session's first message.
    composer: Entity<TextField>,
    key_field: Entity<TextField>,
    base_url: Entity<TextField>,
    program: Entity<TextField>,
    /// Clef's Cloudflare account and token (see `helio_agent::judge`).
    clef_account: Entity<TextField>,
    clef_token: Entity<TextField>,
    clef_note: Option<String>,
    /// The open sessions, newest last.
    pub chats: Vec<Chat>,
    next_id: u64,
}

impl AgentsState {
    pub fn new(dir: PathBuf, window: &mut Window, cx: &mut Context<HelioApp>) -> AgentsState {
        let settings = AgentSettings::load(&dir);
        let composer = cx.new(|cx| {
            TextField::new(cx)
                .multiline()
                .placeholder("Ask the agent, or give it something to do…")
        });
        cx.subscribe_in(
            &composer,
            window,
            |this: &mut HelioApp, _, event, window, cx| match event {
                FieldEvent::Submit => this.start_chat(window, cx),
                FieldEvent::Changed => cx.notify(),
                FieldEvent::Cancel => {}
            },
        )
        .detach();
        let key_field = cx.new(|cx| TextField::new(cx).password().placeholder("Paste a key"));
        cx.subscribe_in(
            &key_field,
            window,
            |this: &mut HelioApp, _, event, _, cx| match event {
                FieldEvent::Submit => this.agents.save_key(cx),
                _ => cx.notify(),
            },
        )
        .detach();
        let base_url = cx.new(|cx| {
            let mut f = TextField::new(cx).placeholder("http://localhost:11434/v1");
            f.set_text(settings.base_url.clone(), cx);
            f
        });
        cx.subscribe_in(&base_url, window, |this: &mut HelioApp, f, event, _, cx| {
            if *event == FieldEvent::Changed {
                this.agents.settings.base_url = f.read(cx).text().trim().to_string();
                this.agents.save_settings();
                this.agents.check(vec![Provider::Custom], cx);
                cx.notify();
            }
        })
        .detach();
        let program = cx.new(|cx| TextField::new(cx).placeholder("Found by itself"));
        cx.subscribe_in(&program, window, |this: &mut HelioApp, f, event, _, cx| {
            if *event == FieldEvent::Changed {
                let text = f.read(cx).text().trim().to_string();
                let p = match this.agents.settings.provider {
                    Provider::Codex => {
                        this.agents.settings.codex_path = text;
                        Provider::Codex
                    }
                    Provider::Antigravity => {
                        this.agents.settings.antigravity_path = text;
                        Provider::Antigravity
                    }
                    _ => {
                        this.agents.settings.claude_path = text;
                        Provider::ClaudeCode
                    }
                };
                this.agents.save_settings();
                this.agents.check(vec![p], cx);
                cx.notify();
            }
        })
        .detach();
        let clef_account = cx.new(|cx| {
            let mut f = TextField::new(cx).placeholder("32 characters");
            f.set_text(settings.checks.account_id.clone(), cx);
            f
        });
        cx.subscribe_in(
            &clef_account,
            window,
            |this: &mut HelioApp, f, event, _, cx| {
                if *event == FieldEvent::Changed {
                    this.agents.settings.checks.account_id = f.read(cx).text().trim().to_string();
                    this.agents.save_settings();
                    cx.notify();
                }
            },
        )
        .detach();
        let clef_token = cx.new(|cx| TextField::new(cx).password().placeholder("Paste a token"));
        cx.subscribe_in(
            &clef_token,
            window,
            |this: &mut HelioApp, _, event, _, cx| match event {
                FieldEvent::Submit => this.agents.save_clef_token(cx),
                _ => cx.notify(),
            },
        )
        .detach();
        let mut state = AgentsState {
            dir,
            settings,
            host: String::new(),
            availability: Vec::new(),
            checks: 0,
            asked: [0; Provider::ALL.len()],
            key_note: None,
            mcp_note: None,
            mcp_apps: Vec::new(),
            composer,
            key_field,
            base_url,
            program,
            clef_account,
            clef_token,
            clef_note: None,
            chats: Vec::new(),
            next_id: 1,
        };
        state.sync_program(cx);
        state.check(Provider::ALL.to_vec(), cx);
        state
    }

    pub fn is_running(&self) -> bool {
        self.chats.iter().any(Chat::busy)
    }

    pub fn awaiting_answer(&self) -> bool {
        self.chats.iter().any(Chat::awaiting)
    }

    fn save_settings(&self) {
        if let Err(e) = self.settings.save(&self.dir) {
            tracing::warn!(error = %e, "agent settings not saved");
        }
    }

    fn sync_program(&mut self, cx: &mut Context<HelioApp>) {
        let path = match self.settings.provider {
            Provider::Codex => self.settings.codex_path.clone(),
            Provider::Antigravity => self.settings.antigravity_path.clone(),
            _ => self.settings.claude_path.clone(),
        };
        self.program.update(cx, |f, cx| f.set_text(path, cx));
    }

    fn save_key(&mut self, cx: &mut Context<HelioApp>) {
        let key = self.key_field.read(cx).text().trim().to_string();
        if key.is_empty() {
            return;
        }
        self.key_note = Some(
            match providers::secrets::set(&self.dir, self.settings.provider, Some(&key)) {
                Ok(()) => {
                    tracing::info!(provider = self.settings.provider.id(), "API key saved");
                    "Saved, readable only by you.".into()
                }
                Err(e) => e.to_string(),
            },
        );
        self.key_field.update(cx, |f, cx| f.set_text("", cx));
        self.check(vec![self.settings.provider], cx);
        cx.notify();
    }

    /// Save (or with None, forget) the Cloudflare token clef runs with.
    fn set_clef_token(&mut self, token: Option<&str>) {
        let id = helio_agent::judge::TOKEN_ID;
        self.clef_note = Some(match providers::secrets::set_named(&self.dir, id, token) {
            Ok(()) if token.is_some() => {
                tracing::info!("Cloudflare token saved");
                "Saved, readable only by you.".into()
            }
            Ok(()) => "Forgotten.".into(),
            Err(e) => e.to_string(),
        });
    }

    fn save_clef_token(&mut self, cx: &mut Context<HelioApp>) {
        let token = self.clef_token.read(cx).text().trim().to_string();
        if token.is_empty() {
            return;
        }
        self.set_clef_token(Some(&token));
        self.clef_token.update(cx, |f, cx| f.set_text("", cx));
        cx.notify();
    }

    /// Looks again, off the window's thread, at what `which` need (a CLI found, a key, an
    /// endpoint) and, with all of them, at which other agents have Helio's MCP server. Finding a
    /// CLI runs it for its version (Codex and Antigravity took 100 ms together, which held the
    /// page that asked). All of them as the app starts; then only a provider whose key, program
    /// or endpoint is set here. A CLI installed meanwhile is found when Helio starts again, as
    /// the setup page says.
    fn check(&mut self, which: Vec<Provider>, cx: &mut Context<HelioApp>) {
        self.checks += 1;
        let seq = self.checks;
        for &p in &which {
            self.asked[index(p)] = seq;
        }
        let everything = which.len() == Provider::ALL.len();
        let (dir, settings) = (self.dir.clone(), self.settings.clone());
        let task = cx.background_executor().spawn(async move {
            let found: Vec<_> = which
                .into_iter()
                .map(|p| (p, providers::availability(&dir, &settings, p)))
                .collect();
            (found, everything.then(mcp_apps))
        });
        cx.spawn(async move |this, cx| {
            let (found, apps) = task.await;
            let _ = this.update(cx, |app, cx| {
                let a = &mut app.agents;
                for (p, state) in found {
                    if a.asked[index(p)] != seq {
                        continue;
                    }
                    match a.availability.iter_mut().find(|(q, _)| *q == p) {
                        Some(slot) => slot.1 = state,
                        None => a.availability.push((p, state)),
                    }
                }
                a.availability.sort_by_key(|(p, _)| index(*p));
                if let Some(apps) = apps {
                    a.mcp_apps = apps;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads again, off the window's thread, which other agents have Helio's
    /// MCP server: their settings are theirs to change, so as the page that
    /// shows it opens.
    pub fn check_mcp(&mut self, cx: &mut Context<HelioApp>) {
        let task = cx.background_executor().spawn(async { mcp_apps() });
        cx.spawn(async move |this, cx| {
            let apps = task.await;
            let _ = this.update(cx, |app, cx| {
                app.agents.mcp_apps = apps;
                cx.notify();
            });
        })
        .detach();
    }

    /// HELIO_UI_DEMO: every provider looked at now, for a session started at once.
    fn check_now(&mut self) {
        self.availability = Provider::ALL
            .iter()
            .map(|&p| (p, providers::availability(&self.dir, &self.settings, p)))
            .collect();
    }

    fn check_mcp_apps(&mut self) {
        self.mcp_apps = mcp_apps();
    }

    /// Not looked at yet (as the app starts): none ready.
    fn ready(&self, p: Provider) -> Option<&Result<String, String>> {
        self.availability
            .iter()
            .find(|(q, _)| *q == p)
            .map(|(_, s)| s)
    }

    /// Take in what the sessions heard; true if anything changed.
    pub fn update(&mut self) -> bool {
        let mut changed = false;
        for c in &mut self.chats {
            changed |= c.update();
        }
        changed
    }
}

/// Where `p` is in `Provider::ALL`.
fn index(p: Provider) -> usize {
    Provider::ALL.iter().position(|&q| q == p).unwrap_or(0)
}

/// Other agents on this computer, and whether Helio's MCP server is in their settings.
fn mcp_apps() -> Vec<(helio_agent::install::App, helio_agent::install::State)> {
    use helio_agent::install;
    let places = install::Places::here();
    match install::Server::this() {
        Ok(server) => install::App::ALL
            .iter()
            .map(|&a| (a, install::state(a, &places, &server)))
            .collect(),
        Err(_) => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// A new session

impl HelioApp {
    fn agent_hosts(&self) -> Vec<(String, String)> {
        helio_agent::headless::agent_hosts(&self.dir)
            .into_iter()
            .map(|h| (h.name, h.x25519))
            .collect()
    }

    /// Send the composer's words: to the host's open session, or to a new one.
    pub fn start_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.agents.composer.read(cx).text().trim().to_string();
        let host = self.agents.host.clone();
        if text.is_empty() || host.is_empty() {
            return;
        }
        if !self
            .agents
            .ready(self.agents.settings.provider)
            .is_some_and(|s| s.is_ok())
        {
            return;
        }
        let id = match self
            .agents
            .chats
            .iter()
            .find(|c| c.host == host)
            .map(|c| c.id)
        {
            Some(id) => id,
            None => {
                let id = self.agents.next_id;
                self.agents.next_id += 1;
                // Its notifications need the system's permission (asked once).
                self.notifier.authorize();
                match Chat::open(
                    id,
                    &host,
                    self.agents.settings.clone(),
                    self.waker.clone(),
                    window,
                    cx,
                ) {
                    Ok(c) => {
                        self.agents.chats.push(c);
                        self.ensure_clock(cx);
                    }
                    Err(e) => {
                        tracing::warn!(error = e, host, "agent session not opened");
                        self.show_alert("Could not start the session", &e, cx);
                        return;
                    }
                }
                id
            }
        };
        self.agents.composer.update(cx, |f, cx| f.set_text("", cx));
        if let Some(c) = self.agents.chats.iter_mut().find(|c| c.id == id) {
            c.composer.update(cx, |f, cx| f.set_text(text, cx));
        }
        self.set_page(Page::Chat(id), cx);
        self.chat_send(id, cx);
        if let Some(c) = self.agents.chats.iter().find(|c| c.id == id) {
            TextField::focus(&c.composer, window, cx);
        }
    }

    /// HELIO_UI_DEMO: a session's first message, typed and sent.
    pub fn demo_new_chat(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.agents.availability.is_empty() {
            self.agents.check_now();
        }
        if self.agents.host.is_empty() {
            self.agents.host = self
                .agent_hosts()
                .first()
                .map(|h| h.0.clone())
                .unwrap_or_default();
        }
        self.agents
            .composer
            .update(cx, |f, cx| f.set_text(message.to_string(), cx));
        self.start_chat(window, cx);
    }

    /// HELIO_UI_DEMO: `sample`/`sample-live` show a made-up session.
    pub fn agents_demo(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        if what == "sample" || what == "sample-live" || what == "sample-ask" {
            let id = self.agents.next_id;
            self.agents.next_id += 1;
            let mut chat = Chat::sample(id, self.waker.clone(), what != "sample", window, cx);
            if what == "sample-ask" {
                chat.demo_ask(helio_agent::providers::Ask {
                    what: "Empty the Recycle Bin (8.9 GB, 2 items)".into(),
                    why: "To free the space for good, as you asked.".into(),
                });
            }
            self.agents.chats.push(chat);
            self.ensure_clock(cx);
            self.set_page(Page::Chat(id), cx);
        }
    }

    pub fn render_agents(
        &mut self,
        t: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hosts = self.agent_hosts();
        if self.agents.host.is_empty() || !hosts.iter().any(|(n, _)| *n == self.agents.host) {
            self.agents.host = hosts.first().map(|h| h.0.clone()).unwrap_or_default();
        }
        let body = if hosts.is_empty() {
            self.agents_first_host(t, cx)
        } else {
            self.agents_new_session(&hosts, t, window, cx)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(helio_ui::page_strip())
            .child(body)
            .into_any_element()
    }

    /// No host lets the agent in yet: say what that means and offer it.
    fn agents_first_host(&mut self, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let scroll = self.page_scroll.clone();
        page_body(
            "agents-first",
            &scroll,
            t,
            Metrics::PAGE,
            div()
                .flex()
                .flex_col()
                .gap(px(22.0))
                .child(helio_ui::page_header(
                    "Agents",
                    Some(
                        "An AI agent works a host as you would through Helio: it sees the \
                            screen and uses the keyboard and mouse."
                            .into(),
                    ),
                    None,
                    t,
                ))
                .child(
                    section("Let it use a host", t)
                        .child(self.agent_host_rows(t, cx))
                        .child(helio_ui::footnote(
                            "It pairs with a key of its own, so the host knows it is an \
                                agent and holds it to the agent rules: never over a person, \
                                never on a secure screen. You type a PIN on the host, in Helio, \
                                as when you paired this device; what the agent may do there is \
                                set on the host, per agent.",
                            t,
                        )),
                ),
        )
        .into_any_element()
    }

    /// A new session: its first message, at the top as every page's
    /// content is.
    fn agents_new_session(
        &mut self,
        hosts: &[(String, String)],
        t: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = self.agents.host.clone();
        let existing = self.agents.chats.iter().any(|c| c.host == host);
        let scroll = self.page_scroll.clone();
        page_body(
            "agents-new",
            &scroll,
            t,
            Metrics::PAGE,
            div()
                .flex()
                .flex_col()
                .gap(px(22.0))
                .child(helio_ui::page_header(
                    "Agents",
                    Some(
                        format!(
                            "Ask an agent to work {host} with you: questions, chores, \
                                anything you would do there. The session stays in the sidebar \
                                until you end it; log in to watch or take over."
                        )
                        .into(),
                    ),
                    None,
                    t,
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(self.new_session_composer(hosts, t, window, cx))
                        .when(existing, |d| {
                            d.child(helio_ui::footnote(
                                format!("{host} already has a session: this message goes there."),
                                t,
                            ))
                        }),
                ),
        )
        .into_any_element()
    }

    /// The first message, and what runs the session: the host, the model,
    /// how hard it thinks, whether it asks first.
    fn new_session_composer(
        &mut self,
        hosts: &[(String, String)],
        t: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let a = &self.agents;
        let focused = a.composer.read(cx).is_focused(window);
        let p = a.settings.provider;
        let ready = a.ready(p).cloned();
        let can_run = !a.host.is_empty()
            && ready.as_ref().is_some_and(|r| r.is_ok())
            && !a.composer.read(cx).text().trim().is_empty();

        let host_names: Vec<String> = hosts.iter().map(|h| h.0.clone()).collect();
        let host_index = host_names.iter().position(|n| *n == a.host);
        let names = host_names.clone();
        let this = cx.weak_entity();
        let host_pick = select("agent-host", host_names, host_index, t)
            .chip()
            .leading(IconName::Monitor)
            .on_select(move |i, _, cx| {
                let _ = this.update(cx, |app, cx| {
                    app.agents.host = names[i].clone();
                    cx.notify();
                });
            });

        let providers: Vec<Choice> = a
            .availability
            .iter()
            .map(|(p, s)| {
                let c = Choice::new(short(*p));
                match s {
                    Ok(_) => c.detail(if p.is_subscription() {
                        "Your plan"
                    } else {
                        "Your key"
                    }),
                    Err(_) => c.detail("Not set up"),
                }
            })
            .collect();
        let provider_ids: Vec<Provider> = a.availability.iter().map(|(p, _)| *p).collect();
        let provider_index = provider_ids.iter().position(|q| *q == p);
        let this = cx.weak_entity();
        let provider_pick = select("agent-provider", providers, provider_index, t)
            .chip()
            .leading(IconName::Sparkle)
            .shown(short(p))
            .on_select(move |i, _, cx| {
                let _ = this.update(cx, |app, cx| {
                    let p = provider_ids[i];
                    app.agents.settings.provider = p;
                    app.agents.settings.model = p.models()[0].to_string();
                    app.agents.key_note = None;
                    app.agents.save_settings();
                    app.agents.sync_program(cx);
                    tracing::info!(provider = p.id(), "agent provider chosen");
                    cx.notify();
                });
            });

        let models: Vec<&'static str> = p.models().to_vec();
        let model_index = models.iter().position(|m| *m == a.settings.model);
        let shown = if a.settings.model.is_empty() {
            "Default model".to_string()
        } else {
            a.settings.model.clone()
        };
        let this = cx.weak_entity();
        let model_pick = select(
            "agent-model",
            models
                .iter()
                .map(|m| if m.is_empty() { "Default model" } else { m })
                .collect::<Vec<_>>(),
            model_index,
            t,
        )
        .chip()
        .shown(shown)
        .on_select(move |i, _, cx| {
            let _ = this.update(cx, |app, cx| {
                app.agents.settings.model = models[i].to_string();
                app.agents.save_settings();
                cx.notify();
            });
        });

        let efforts = ["low", "medium", "high"];
        let this = cx.weak_entity();
        let effort_pick = select(
            "agent-effort",
            ["Low effort", "Medium effort", "High effort"],
            efforts.iter().position(|e| *e == a.settings.effort),
            t,
        )
        .chip()
        .on_select(move |i, _, cx| {
            let _ = this.update(cx, |app, cx| {
                app.agents.settings.effort = efforts[i].to_string();
                app.agents.save_settings();
                cx.notify();
            });
        });

        let approvals = [Approvals::Risky, Approvals::Every, Approvals::Off];
        let this = cx.weak_entity();
        let ask_chip = select(
            "agent-approvals",
            ["Ask if risky", "Ask every step", "Never ask"],
            approvals.iter().position(|x| *x == a.settings.approvals),
            t,
        )
        .chip()
        .on_select(move |i, _, cx| {
            let _ = this.update(cx, |app, cx| {
                app.agents.settings.approvals = approvals[i];
                app.agents.save_settings();
                cx.notify();
            });
        });

        let (run_focus, run_ring) = self.focusable("agents-run", cx);
        let (setup_focus, setup_ring) = self.focusable("agents-open-setup", cx);
        let run = div()
            .id("run")
            .relative()
            .size(px(30.0))
            .flex_none()
            .rounded(px(15.0))
            .flex()
            .items_center()
            .justify_center()
            .bg(if can_run { t.accent } else { t.control_hover })
            .child(icon(
                IconName::ArrowUp,
                16.0,
                if can_run { t.on_accent } else { t.quaternary },
            ))
            .when(can_run, |d| {
                d.cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .track_focus(&run_focus)
                    .when(run_ring, |d| d.child(helio_ui::focus_ring(t, 15.0, 2.0)))
                    .on_click(cx.listener(|this, _, window, cx| this.start_chat(window, cx)))
            })
            .tooltip(|_, cx| helio_ui::tooltip("Start (Return). Shift+Return adds a line.", cx));

        let warning = match &ready {
            Some(Err(why)) => Some(
                div()
                    .id("setup-warning")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(4.0))
                    .text_size(px(Type::DETAIL))
                    .text_color(t.ink(Ink::ATTENTION))
                    .child(icon(IconName::Warning, 12.0, t.ink(Ink::ATTENTION)))
                    .child(format!("{}: {}.", short(p), why.trim_end_matches('.')))
                    .child(
                        helio_ui::pressable(
                            div().id("open-setup"),
                            &setup_focus,
                            setup_ring,
                            t,
                            Radius::CHIP,
                            3.0,
                        )
                        .text_color(t.primary)
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.8))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.go_by_key(Page::Settings(Tab::Agents), window, cx)
                        }))
                        .child("Set it up"),
                    ),
            ),
            _ => None,
        };

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .px(px(14.0))
                    .pt(px(12.0))
                    .pb(px(10.0))
                    .rounded(px(Radius::PANEL + 2.0))
                    .bg(t.floating)
                    .border_1()
                    .border_color(if focused {
                        t.primary.alpha(0.22)
                    } else {
                        t.card_stroke
                    })
                    .shadow(helio_ui::lift(if t.dark { 0.25 } else { 0.06 }))
                    .child(
                        div()
                            .max_h(px(220.0))
                            .overflow_hidden()
                            .child(field(&self.agents.composer, t).bare().min_rows(2)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(host_pick)
                            .child(provider_pick)
                            .child(model_pick)
                            .child(effort_pick)
                            .child(div().flex_1())
                            .child(ask_chip)
                            .child(div().w(px(6.0)))
                            .child(run),
                    ),
            )
            .children(warning)
    }

    fn agent_host_rows(&mut self, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let agent = self.agent_hosts();
        let persons: Vec<_> = self
            .model
            .items
            .iter()
            .filter_map(|i| {
                let p = i.paired.as_ref()?;
                Some((
                    i.name.clone(),
                    p.key.clone(),
                    i.pairing_address(),
                    i.is_mac(),
                ))
            })
            .collect();
        if persons.is_empty() {
            return rows(
                [setting(
                    "No hosts yet",
                    Some("Pair Helio with a host first, on the Hosts page.".into()),
                    button("go-hosts", "Hosts", t)
                        .on_click(cx.listener(|this, _, _, cx| this.set_page(Page::Hosts, cx))),
                    t,
                )
                .into_any_element()],
                t,
            )
            .into_any_element();
        }
        rows(
            persons.into_iter().map(|(name, key, address, mac)| {
                let allowed = agent.iter().any(|(_, k)| *k == key);
                let control: AnyElement = if allowed {
                    chip("Allowed", t.ink(Ink::FRESH), t).into_any_element()
                } else {
                    let n = name.clone();
                    button(ElementId::Name(format!("allow-{name}").into()), "Allow…", t)
                        .disabled(address.is_none())
                        .tooltip(if address.is_some() {
                            "Pair the agent: you type a PIN on the host, in Helio"
                        } else {
                            "The host is not on the network now"
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(a) = &address {
                                this.pair_with(n.clone(), a.clone(), true, cx);
                            }
                        }))
                        .into_any_element()
                };
                div()
                    .min_h(px(helio_ui::Metrics::SETTINGS_ROW))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon(
                        if mac {
                            IconName::Laptop
                        } else {
                            IconName::Monitor
                        },
                        18.0,
                        t.secondary,
                    ))
                    .child(helio_ui::label_stack(
                        name,
                        Some(if allowed {
                            "The agent may use it. What it may do there is set on the host, per agent."
                                .into()
                        } else {
                            "Not yet: the agent pairs with a PIN of its own.".into()
                        }),
                        t,
                    ))
                    .child(control)
                    .into_any_element()
            }),
            t,
        )
        .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Agent setup (a settings page)
}
