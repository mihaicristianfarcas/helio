//! Moonlight's PC list: every paired host and every host seen on the network,
//! as quiet cards. A click streams (or wakes, or pairs); a right click, or
//! the card's "…", has the rest.
//!
//! From the keyboard the cards are one stop for Tab, the arrows going
//! across and down them; Return or Space is the click, ⇧F10 (or the menu
//! key) opens the card's menu, and ⌘⌫ (Ctrl+Backspace) asks to unpair it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    canvas, div, prelude::*, px, AnyElement, Bounds, Context, ElementId, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, SharedString, Window,
};
use helio_ui::{
    button, icon, icon_button, rows, section, setting, spinner, IconName, Ink, Metrics, Radius,
    Theme, Type,
};

use crate::app::{page_body, HelioApp, Page};
use crate::model::Item;
use crate::settings::{mbps, Tab};

/// A card at its narrowest: as many go across as fit, filling the page.
const CARD_MIN: f32 = 200.0;
const CARD_H: f32 = 176.0;
const CARD_GAP: f32 = 14.0;

/// How many cards go across a page `room` wide (the window less the
/// sidebar).
fn columns(room: f32) -> u16 {
    // The page's column: what the page's margins leave.
    let page = (room - 56.0).min(Metrics::PAGE);
    (((page + CARD_GAP) / (CARD_MIN + CARD_GAP)).floor() as u16).max(1)
}

impl HelioApp {
    pub fn render_hosts(
        &mut self,
        t: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let actions = helio_ui::page_actions(vec![
            icon_button(
                "refresh",
                IconName::Refresh,
                format!("Look for hosts again ({})", helio_ui::shortcut("R")),
                t,
            )
            .spinning(self.model.searching)
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
            .into_any_element(),
            button("add-host", "Add Host", t)
                .icon(IconName::Plus)
                .tooltip(format!(
                    "Pair with a host by its address ({})",
                    helio_ui::shortcut("N")
                ))
                .on_click(cx.listener(|this, _, window, cx| this.show_add_host(window, cx)))
                .into_any_element(),
        ]);
        if self.model.items.is_empty() {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(helio_ui::page_strip())
                .child(self.empty(actions, t, cx))
                .into_any_element();
        }
        let paired = self.model.items.iter().filter(|i| i.is_paired()).count();
        let online = self
            .model
            .items
            .iter()
            .filter(|i| i.is_paired() && i.online == Some(true))
            .count();
        let unknown = self
            .model
            .items
            .iter()
            .any(|i| i.is_paired() && i.online.is_none());
        let found = self.model.items.len() - paired;
        let mut parts = vec![format!("{paired} paired")];
        if paired > 0 {
            parts.push(match (online, unknown) {
                (0, true) => "checking…".into(),
                (0, false) => "none online".into(),
                (n, _) => format!("{n} online"),
            });
        }
        if found > 0 {
            parts.push(format!("{found} more on your network"));
        }
        let native = self.native(window, cx);
        let (w, h, fps) = self.prefs.mode(&native);
        let summary = format!(
            "A click streams at {w} × {h}, {fps} FPS, {}.",
            mbps(self.prefs.bitrate(&native))
        );
        let items = self.model.items.clone();
        let cols = columns(self.page_room(window));
        // One stop for Tab: the card with the keyboard (else the first).
        let focus: Vec<(FocusHandle, bool)> = items
            .iter()
            .map(|i| self.focusable(format!("host-card-{}", i.id), cx))
            .collect();
        let handles: Vec<FocusHandle> = focus.iter().map(|(h, _)| h.clone()).collect();
        let stop = handles
            .iter()
            .position(|h| self.focused.as_ref() == Some(h))
            .unwrap_or(0);
        let arrows = cx.listener(move |_, e: &KeyDownEvent, window, cx| {
            let at = handles.iter().position(|h| h.is_focused(window));
            let Some(to) = grid_step(e, at, handles.len(), usize::from(cols)) else {
                return;
            };
            cx.stop_propagation();
            helio_ui::keyboard_moved();
            window.focus(&handles[to], cx);
            cx.notify();
        });
        let video_link = self.focusable("hosts-video-settings", cx);
        let cards: Vec<AnyElement> = items
            .iter()
            .zip(focus)
            .enumerate()
            .map(|(i, (item, focus))| self.card(item, focus, i == stop, t, cx).into_any_element())
            .collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(helio_ui::page_strip())
            .child(page_body(
                "hosts-page",
                &self.page_scroll,
                t,
                Metrics::PAGE,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(22.0))
                    .child(helio_ui::page_header(
                        "Hosts",
                        Some(parts.join(", ").into()),
                        Some(actions),
                        t,
                    ))
                    .child(
                        div()
                            .grid()
                            .grid_cols(cols)
                            .gap(px(CARD_GAP))
                            .on_key_down(arrows)
                            .children(cards),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(Type::DETAIL))
                            .text_color(t.tertiary)
                            .child(icon(IconName::Display, 13.0, t.tertiary))
                            .child(summary)
                            .child({
                                let (focus, ring) = video_link.clone();
                                helio_ui::pressable(
                                    div().id("hosts-video-settings"),
                                    &focus,
                                    ring,
                                    t,
                                    Radius::CHIP,
                                    3.0,
                                )
                                .text_color(t.secondary)
                                .cursor_pointer()
                                .hover(|s| s.text_color(t.primary))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.go_by_key(Page::Settings(Tab::Video), window, cx)
                                }))
                                .child("Video settings")
                            }),
                    ),
            ))
            .into_any_element()
    }

    /// A host's card. `focus`: its focus handle, and whether it shows its
    /// ring; `stop`: whether it is the grid's stop for Tab.
    fn card(
        &mut self,
        item: &Item,
        focus: (FocusHandle, bool),
        stop: bool,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (focus, ring) = focus;
        let waking = self.model.is_waking(item);
        let group: SharedString = format!("host-{}", item.id).into();
        let (status, tint, busy) = status(item, waking, t);
        let off = item.online == Some(false) && item.is_paired();
        let glyph = if item.is_mac() {
            IconName::Laptop
        } else {
            IconName::Monitor
        };
        let open = item.clone();
        let right = item.clone();
        let more = item.clone();
        let keyed = item.clone();
        // Where the card is, for its menu opened from the keyboard.
        let drawn_at: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::default();
        let menu_at = drawn_at.clone();
        let hint = if !item.is_paired() {
            "Pair"
        } else if item.offline_but_wakeable() {
            "Wake"
        } else {
            "Stream"
        };
        let open_menu = self.menu.as_ref().is_some_and(|(i, _)| i.id == item.id);
        div()
            .id(ElementId::Name(group.clone()))
            .group(group.clone())
            .relative()
            .w_full()
            .h(px(CARD_H))
            .flex()
            .flex_col()
            .items_center()
            .rounded(px(Radius::PANEL))
            .bg(t.card)
            .border_1()
            .border_color(t.card_stroke)
            .cursor_pointer()
            .hover(|s| s.bg(t.control_hover).border_color(t.primary.alpha(0.13)))
            .active(|s| s.opacity(0.85))
            .when(open_menu, |d| d.border_color(t.primary.alpha(0.18)))
            .track_focus(&focus.tab_stop(stop))
            .on_click(cx.listener(move |this, _, window, cx| this.open(&open, window, cx)))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                let k = &e.keystroke;
                let m = &k.modifiers;
                let menu_key = k.key == "menu"
                    || k.key == "f10" && m.shift && !(m.platform || m.control || m.alt);
                if menu_key {
                    // As the "…" opens it, at the card's top right corner,
                    // the arrows on its first item.
                    let at = menu_at
                        .get()
                        .map(|b| gpui::point(b.right() - px(40.0), b.top() + px(40.0)))
                        .unwrap_or_default();
                    this.menu = Some((keyed.clone(), at));
                    this.menu_lit = Some(0);
                } else if k.key == "backspace"
                    && m.secondary()
                    && !(m.shift || m.alt)
                    && keyed.is_paired()
                {
                    this.confirm_unpair(&keyed, cx);
                } else {
                    return;
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.menu = Some((right.clone(), e.position));
                    this.menu_lit = None;
                    cx.notify();
                }),
            )
            .child(
                canvas(move |b, _, _| drawn_at.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .when(ring, |d| {
                d.child(helio_ui::focus_ring(t, Radius::PANEL, 2.0))
            })
            // The computer, dimmed while it is off; a lock until it is paired.
            .child(
                div()
                    .mt(px(30.0))
                    .relative()
                    .size(px(58.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(
                        glyph,
                        52.0,
                        if off {
                            t.quaternary
                        } else {
                            t.primary.alpha(0.86)
                        },
                    ))
                    .when(!item.is_paired(), |d| {
                        d.child(
                            div()
                                .absolute()
                                .right(px(-4.0))
                                .bottom(px(2.0))
                                .size(px(22.0))
                                .rounded(px(11.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(t.floating)
                                .border_1()
                                .border_color(t.card_stroke)
                                .child(icon(IconName::Lock, 12.0, t.ink(Ink::ATTENTION))),
                        )
                    }),
            )
            .child(
                div()
                    .mt(px(16.0))
                    .px(px(16.0))
                    .max_w_full()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(Type::BODY + 1.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.primary)
                    .child(item.name.clone()),
            )
            .child(
                div()
                    .mt(px(5.0))
                    .h(px(16.0))
                    .relative()
                    .w_full()
                    .flex()
                    .justify_center()
                    // The status, and in its place on hover what a click does.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(Type::DETAIL))
                            .text_color(t.secondary)
                            .group_hover(group.clone(), |s| s.opacity(0.0))
                            .when(ring, |d| d.opacity(0.0))
                            .child(if busy {
                                spinner(ElementId::Name(format!("{group}-spin").into()), 10.0, tint)
                                    .into_any_element()
                            } else {
                                helio_ui::dot(tint, 6.0).into_any_element()
                            })
                            .child(status),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .justify_center()
                            .items_center()
                            .gap(px(4.0))
                            // Hovered, or with the keyboard: what a click,
                            // or Return, does.
                            .opacity(if ring { 1.0 } else { 0.0 })
                            .group_hover(group.clone(), |s| s.opacity(1.0))
                            .text_size(px(Type::DETAIL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.primary)
                            .child(hint)
                            .child(icon(IconName::ArrowRight, 11.0, t.primary)),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top(px(8.0))
                    .right(px(8.0))
                    .opacity(if open_menu { 1.0 } else { 0.0 })
                    .group_hover(group, |s| s.opacity(1.0))
                    .child(
                        icon_button(
                            ElementId::Name(format!("more-{}", item.id).into()),
                            IconName::More,
                            "More",
                            t,
                        )
                        // The card's menu key opens it from the keyboard.
                        .skip_tab()
                        .on_click(cx.listener(
                            move |this, e: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.menu = Some((more.clone(), e.position()));
                                this.menu_lit = None;
                                cx.notify();
                            },
                        )),
                    ),
            )
    }

    /// No host yet: the page as it is with hosts, its rows saying how to
    /// get one. `actions`: the page's, beside its title.
    fn empty(&mut self, actions: AnyElement, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let searching = self.model.searching;
        let look: AnyElement = button(
            "empty-refresh",
            if searching {
                "Looking…"
            } else {
                "Look Again"
            },
            t,
        )
        .icon(IconName::Refresh)
        .spinning(searching)
        .disabled(searching)
        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
        .into_any_element();
        page_body(
            "hosts-page",
            &self.page_scroll,
            t,
            Metrics::PAGE,
            div()
                .flex()
                .flex_col()
                .gap(px(22.0))
                .child(helio_ui::page_header(
                    "Hosts",
                    Some(
                        if searching {
                            "None yet. Looking on your network…"
                        } else {
                            "None yet."
                        }
                        .into(),
                    ),
                    Some(actions),
                    t,
                ))
                .child(
                    section("Your first host", t).child(rows(
                        [
                            setting(
                                "On this network",
                                Some(
                                    "Install Helio Host on the PC or Mac you want to stream \
                                            from: it shows up here by itself."
                                        .into(),
                                ),
                                look,
                                t,
                            )
                            .into_any_element(),
                            setting(
                                "Anywhere else",
                                Some(
                                    "Add it by its address or name. It pairs with a \
                                            PIN, as a host found on the network does."
                                        .into(),
                                ),
                                button("empty-add", "Add Host…", t)
                                    .accent()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_add_host(window, cx)
                                    })),
                                t,
                            )
                            .into_any_element(),
                        ],
                        t,
                    )),
                ),
        )
    }
}

fn status(item: &Item, waking: bool, t: Theme) -> (&'static str, gpui::Rgba, bool) {
    if !item.is_paired() {
        return ("Not paired", t.ink(Ink::ATTENTION), false);
    }
    if waking && item.online != Some(true) {
        return ("Waking…", t.ink(Ink::ATTENTION), true);
    }
    match item.online {
        Some(true) => ("Online", t.ink(Ink::FRESH), false),
        Some(false) if item.can_wake() => ("Asleep, click to wake", Ink::IDLE, false),
        Some(false) => ("Offline", Ink::IDLE, false),
        None => ("Checking…", t.quaternary, true),
    }
}

/// The arrows (Home, End) in the grid of cards, with no modifier down:
/// see [`grid_move`].
fn grid_step(e: &KeyDownEvent, at: Option<usize>, count: usize, cols: usize) -> Option<usize> {
    let m = &e.keystroke.modifiers;
    if m.platform || m.alt || m.control || m.shift {
        return None;
    }
    grid_move(&e.keystroke.key, at?, count, cols)
}

/// `key` in a grid of `count` cards `cols` across, the `at`th with the
/// keyboard: the card it goes to. Left and Right go along the cards, Up and
/// Down a row, stopping at the ends (Down on the row above a short last row
/// goes to its last card), Home and End to the first and the last.
fn grid_move(key: &str, at: usize, count: usize, cols: usize) -> Option<usize> {
    let (last, cols) = (count.checked_sub(1)?, cols.max(1));
    let to = match key {
        "left" => at.saturating_sub(1),
        "right" => (at + 1).min(last),
        "up" if at >= cols => at - cols,
        "up" => at,
        "down" if at + cols <= last => at + cols,
        "down" if at / cols < last / cols => last,
        "down" => at,
        "home" => 0,
        "end" => last,
        _ => return None,
    };
    Some(to)
}

#[cfg(test)]
mod tests {
    use super::grid_move;

    #[test]
    fn the_arrows_go_along_and_down_the_cards_and_stop_at_the_ends() {
        // Seven cards, three across: rows 0-2, 3-5, 6.
        assert_eq!(grid_move("right", 2, 7, 3), Some(3));
        assert_eq!(grid_move("left", 0, 7, 3), Some(0));
        assert_eq!(grid_move("right", 6, 7, 3), Some(6));
        assert_eq!(grid_move("down", 1, 7, 3), Some(4));
        assert_eq!(grid_move("up", 4, 7, 3), Some(1));
        assert_eq!(grid_move("up", 1, 7, 3), Some(1));
        assert_eq!(grid_move("home", 5, 7, 3), Some(0));
        assert_eq!(grid_move("end", 0, 7, 3), Some(6));
    }

    #[test]
    fn down_above_a_short_last_row_goes_to_its_last_card() {
        assert_eq!(grid_move("down", 5, 7, 3), Some(6));
        assert_eq!(grid_move("down", 6, 7, 3), Some(6));
        // Four cards, three across: from the second, the fourth.
        assert_eq!(grid_move("down", 1, 4, 3), Some(3));
    }

    #[test]
    fn no_cards_and_other_keys_move_nothing() {
        assert_eq!(grid_move("down", 0, 0, 3), None);
        assert_eq!(grid_move("a", 0, 4, 3), None);
    }
}
