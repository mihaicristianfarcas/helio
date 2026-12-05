//! What the menu bar's items and their keys do in the window: its pages
//! (the keyboard going to the page's row in the sidebar), adding a host,
//! looking again, Check for Updates, Escape. Quit, Hide and
//! the window's own (Close, Minimize, Zoom) are the app's, in
//! `helio_ui::menus`.

use gpui::{prelude::*, Context, Div};
use helio_ui::menus;

use crate::settings::Tab;

use super::{HelioApp, Page};

impl HelioApp {
    /// The window's actions, on its root element.
    pub(super) fn on_actions(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &crate::OpenSettings, window, cx| {
            this.go_by_key(Page::Settings(Tab::General), window, cx)
        }))
        .on_action(cx.listener(|this, _: &crate::ShowGeneral, window, cx| {
            this.go_by_key(Page::Settings(Tab::General), window, cx)
        }))
        .on_action(cx.listener(|this, _: &crate::ShowVideo, window, cx| {
            this.go_by_key(Page::Settings(Tab::Video), window, cx)
        }))
        .on_action(cx.listener(|this, _: &crate::ShowAudio, window, cx| {
            this.go_by_key(Page::Settings(Tab::Audio), window, cx)
        }))
        .on_action(cx.listener(|this, _: &crate::ShowInput, window, cx| {
            this.go_by_key(Page::Settings(Tab::Input), window, cx)
        }))
        .on_action(cx.listener(|this, _: &crate::ShowAgentSetup, window, cx| {
            this.go_by_key(Page::Settings(Tab::Agents), window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &menus::CheckForUpdates, _, cx| this.show_updates(true, cx)),
        )
        .on_action(
            cx.listener(|this, _: &crate::ShowHostingSettings, window, cx| {
                this.go_by_key(Page::Settings(Tab::Hosting), window, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &crate::ShowUpdates, window, cx| {
            this.go_by_key(Page::Settings(Tab::Updates), window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &crate::ShowThisComputer, window, cx| {
                this.go_by_key(Page::Host(crate::host::Page::Overview), window, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &crate::ShowDevices, window, cx| {
            this.go_by_key(Page::Host(crate::host::Page::Devices), window, cx)
        }))
        .on_action(cx.listener(|this, _: &crate::ShowHosts, window, cx| {
            this.go_by_key(Page::Hosts, window, cx)
        }))
        .on_action(cx.listener(|this, _: &crate::ShowAgents, window, cx| {
            this.go_by_key(Page::Agents, window, cx)
        }))
        .on_action(cx.listener(|this, _: &crate::Refresh, _, cx| this.refresh(cx)))
        .on_action(cx.listener(|this, _: &crate::AddHost, window, cx| {
            if !this.sheet_open() {
                this.show_add_host(window, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &crate::Dismiss, window, cx| this.dismiss(window, cx)))
    }

    /// Open the update sheet. `ask`: GitHub is asked now (Check for
    /// Updates); otherwise only when nothing newer is known yet.
    pub fn show_updates(&mut self, ask: bool, cx: &mut Context<Self>) {
        self.menu = None;
        self.update_sheet = true;
        if ask || self.update_status.update.is_none() {
            self.updates.check_now();
        }
        cx.notify();
    }
}
