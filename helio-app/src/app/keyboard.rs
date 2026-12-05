//! The window from the keyboard (docs/ui.md): Tab and ⇧Tab through what
//! can be clicked, kept inside a sheet while one is open; the shortcuts to
//! the pages, which take the keyboard to the page's row in the sidebar, so
//! the arrows go on from there (left on the row it was on, they went on from
//! that one, a page away from the one shown); a host's menu from the
//! keyboard; and the focus handles of what is clicked that is not one of
//! helio-ui's controls (a card, a link, a row).

use gpui::{ClickEvent, Context, FocusHandle, KeyDownEvent, SharedString, Window};

use super::{HelioApp, Page};

impl HelioApp {
    /// The focus handle kept for what `id` names (a host's card, a link),
    /// in the tab order, and whether it shows a ring: it has the keyboard,
    /// and a key moved it there.
    pub fn focusable(
        &mut self,
        id: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> (FocusHandle, bool) {
        let handle = self
            .focusables
            .entry(id.into())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let ring = helio_ui::keyboard_focus() && self.focused.as_ref() == Some(&handle);
        (handle, ring)
    }

    /// Tab, or ⇧Tab (`back`). A host's menu open closes, the keyboard going
    /// on from the card it was opened on; a sheet open keeps it.
    pub(super) fn tab(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let sheet = self.sheet_drawn.then(|| self.sheet_focus.clone());
        helio_ui::tab(back, sheet.as_ref(), window, cx);
        cx.notify();
    }

    /// ⌘1 to ⌘0, ⌘, the View menu's pages, Escape back to Hosts and a link
    /// to a page: the page, and the keyboard on its row in the sidebar (its
    /// ring there if a key moved it last). Not over a sheet.
    pub(crate) fn go_by_key(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet_open() {
            return;
        }
        self.set_page(page, cx);
        // Setup is the whole window, with no sidebar.
        if self.page != Page::Setup {
            let (handle, _) = self.nav_focus(self.page, cx);
            window.focus(&handle, cx);
        }
    }

    /// A sheet takes the keyboard as it opens (left on the page, Return
    /// would press what is under the sheet), unless what opened it gave it to
    /// a field in it; closed, the keyboard goes back where it was. `drawn`:
    /// whether a sheet is drawn now.
    pub(super) fn sheet_keyboard(
        &mut self,
        drawn: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if drawn == self.sheet_drawn {
            return;
        }
        self.sheet_drawn = drawn;
        if drawn {
            self.before_sheet = window.focused(cx);
            // Once it has drawn: a field focused as it opened is in it then.
            let sheet = self.sheet_focus.clone();
            window.on_next_frame(move |window, cx| {
                if !sheet.contains_focused(window, cx) {
                    window.focus(&sheet, cx);
                }
            });
        } else if let Some(before) = self.before_sheet.take() {
            window.focus(&before, cx);
        }
    }

    /// The keys of a host's menu, while one is open, before what has the
    /// keyboard sees them: Up and Down (Home, End) go through its items,
    /// Return or Space picks the one they are on. Escape closes it
    /// ([`HelioApp::dismiss`]), and Tab ([`HelioApp::tab`]).
    pub(super) fn menu_keys(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((item, _)) = self.menu.clone() else {
            return;
        };
        let items = self.host_menu_items(&item, cx);
        let key = e.keystroke.key.as_str();
        if matches!(key, "enter" | "space") && !e.keystroke.modifiers.modified() {
            cx.stop_propagation();
            let Some(pick) = self.menu_lit.and_then(|i| items.get(i)) else {
                return;
            };
            self.menu = None;
            // Its action updates this view, which this key's handler is
            // updating now: after it.
            let f = pick.on_click.clone();
            window.defer(cx, move |window, cx| f(&ClickEvent::default(), window, cx));
            cx.notify();
            return;
        }
        if let Some(to) = helio_ui::arrow_step(e, self.menu_lit, items.len(), false) {
            cx.stop_propagation();
            self.menu_lit = Some(to);
            cx.notify();
        }
    }
}
