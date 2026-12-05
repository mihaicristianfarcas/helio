//! The keyboard: Tab reaches whatever can be clicked (a group,
//! like a segmented control or a list, is one stop its arrows go through),
//! and a ring shows what has the keyboard only after a key moved it there; a
//! click hides it, as in macOS, and a click on a button leaves the keyboard
//! where it was. What the keyboard moves to is scrolled into view. And the
//! scroll areas' bars, which GPUI does not draw.
//!
//! GPUI keeps the order Tab goes in (`Window::focus_next`) but binds no key
//! to it: Tab and ⇧Tab are [`FocusNext`] and [`FocusPrevious`] here, for the
//! window's root to handle with [`tab`], which keeps them inside a sheet
//! while one is open. Return and Space click what has the focus: GPUI does
//! that for any element with a click handler that tracks a focus handle
//! (`div.rs`, on the key's release), which [`pressable`] gives a card, a row
//! or a link.

use std::cell::{Cell, RefCell};

use gpui::{
    actions, canvas, div, point, prelude::*, px, quad, size, App, BorderStyle, Bounds,
    DispatchPhase, Div, ElementId, FocusHandle, HitboxBehavior, KeyBinding, KeyDownEvent, List,
    ListState, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, Stateful,
    Window,
};

use crate::theme::{rgba, Metrics, Theme};

actions!(helio_ui, [FocusNext, FocusPrevious]);

/// The most stops [`tab`] passes looking for one inside a sheet: more than
/// any page has (Settings → Video, the longest, has about 30), so it only
/// ends a search for a sheet that has none.
const MOST_STOPS: usize = 256;

/// Tab and ⇧Tab, everywhere (a text field's too: it binds neither).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrevious, None),
    ]);
}

/// Tab (⇧Tab, `back`): the focus to the next stop (the one before), its
/// ring shown. `within`: a sheet's handle, while one is open; the focus
/// goes round the stops inside it, never to the page under it.
pub fn tab(back: bool, within: Option<&FocusHandle>, window: &mut Window, cx: &mut App) {
    let was = window.focused(cx);
    let mut first = None;
    for _ in 0..MOST_STOPS {
        if back {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        let now = window.focused(cx);
        if within.is_none_or(|w| w.contains_focused(window, cx)) {
            keyboard_moved();
            window.refresh();
            return;
        }
        // Round every stop once, and none was inside.
        if now.is_none() || first.is_some() && first == now {
            break;
        }
        first = first.or(now);
    }
    // Nothing in the sheet to go to: the keyboard stays where it was, in
    // it, not on the page under it.
    if let Some(was) = was {
        window.focus(&was, cx);
    }
}

/// Something clicked that is not one of the controls (a card, a row, a
/// link): a stop for Tab with `focus`, its ring when `ring`, `radius` round
/// and `outset` outside its edge. Its click handler is what Return and Space
/// do.
pub fn pressable(
    el: Stateful<Div>,
    focus: &FocusHandle,
    ring: bool,
    t: Theme,
    radius: f32,
    outset: f32,
) -> Stateful<Div> {
    el.track_focus(focus)
        .relative()
        .when(ring, |d| d.child(focus_ring(t, radius, outset)))
}

/// Something clicked that is not one of the controls and keeps no focus
/// handle of its own (a link, a chip, a round send button), as a button:
/// a stop for Tab under `key`, its ring `radius` round and `outset` outside
/// its edge, Return and Space its click, and a click leaving the keyboard
/// where it was. `reachable` is false while it can not be clicked (Tab
/// passes it by).
#[derive(IntoElement)]
pub struct Reachable {
    key: String,
    el: Stateful<Div>,
    t: Theme,
    radius: f32,
    outset: f32,
    reachable: bool,
}

pub fn reachable(
    key: impl Into<String>,
    el: Stateful<Div>,
    t: Theme,
    radius: f32,
    outset: f32,
) -> Reachable {
    Reachable {
        key: key.into(),
        el,
        t,
        radius,
        outset,
        reachable: true,
    }
}

impl Reachable {
    pub fn when_reachable(mut self, reachable: bool) -> Self {
        self.reachable = reachable;
        self
    }
}

impl RenderOnce for Reachable {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if !self.reachable {
            return self.el;
        }
        let focus = focus_handle(format!("{}-focus", self.key), window, cx);
        let ring = ringed(&focus, window);
        self.el
            .relative()
            .track_focus(&focus)
            .on_mouse_down(gpui::MouseButton::Left, keep_focus)
            .when(ring, |d| {
                d.child(focus_ring(self.t, self.radius, self.outset))
            })
    }
}

thread_local! {
    /// The keyboard moved the focus last (Tab, the arrows), not a click:
    /// what has it shows a ring.
    static KEYBOARD: Cell<bool> = const { Cell::new(false) };
    /// What the keyboard just moved to is still to be scrolled into view.
    static REVEAL: Cell<bool> = const { Cell::new(false) };
    /// The window's scroll areas, as last drawn: what the keyboard moves to
    /// is scrolled into view in the one it is in.
    static SCROLL_AREAS: RefCell<Vec<ScrollHandle>> = const { RefCell::new(Vec::new()) };
}

/// The keyboard moved the focus: what has it shows a ring, scrolled into
/// view.
pub fn keyboard_moved() {
    KEYBOARD.set(true);
    REVEAL.set(true);
}

/// A click: rings go. Whether one showed (to draw again).
pub fn clicked() -> bool {
    KEYBOARD.replace(false)
}

/// The ring shows on what has the focus.
pub fn keyboard_focus() -> bool {
    KEYBOARD.get()
}

/// The scroll areas drawn, for what the keyboard moves to to be scrolled
/// into view.
pub fn scroll_areas(areas: impl IntoIterator<Item = ScrollHandle>) {
    SCROLL_AREAS.set(areas.into_iter().collect());
}

/// A control's focus handle, in the tab order: kept under `id` while the
/// control is drawn.
pub fn focus_handle(id: String, window: &mut Window, cx: &mut App) -> FocusHandle {
    let id = ElementId::Name(id.into());
    window
        .use_keyed_state(id, cx, |_, cx| cx.focus_handle().tab_stop(true))
        .read(cx)
        .clone()
}

/// Whether `focus` shows a ring: it has the focus, and the keyboard moved it
/// there.
pub fn ringed(focus: &FocusHandle, window: &Window) -> bool {
    keyboard_focus() && focus.is_focused(window)
}

/// A press on a control that leaves the focus where it was (a button's:
/// Return or Space would press it again).
pub fn keep_focus(_: &MouseDownEvent, window: &mut Window, _: &mut App) {
    window.prevent_default();
}

/// The ring around what has the focus (in a parent with `relative()`),
/// `outset` outside its edge (negative: inside, where a scroll area or a
/// card would cut it), its corners `radius` round as the edge's. Just moved
/// to, it is scrolled into view.
pub fn focus_ring(t: Theme, radius: f32, outset: f32) -> impl IntoElement {
    let ink = t.focus;
    canvas(
        |bounds, window, _| {
            if REVEAL.replace(false) {
                reveal(bounds, window);
            }
        },
        move |bounds, _, window, _| {
            let corner = px((radius + outset).max(2.0));
            window.paint_quad(quad(
                bounds,
                corner,
                rgba(0.0, 0.0, 0.0, 0.0),
                px(2.0),
                ink,
                BorderStyle::Solid,
            ));
        },
    )
    .absolute()
    .top(px(-outset))
    .left(px(-outset))
    .right(px(-outset))
    .bottom(px(-outset))
}

/// Scrolls the area `bounds` is drawn in (as its clip says) to show all of
/// it, or its top.
fn reveal(bounds: Bounds<Pixels>, window: &mut Window) {
    let clip = window.content_mask().bounds;
    // In a scroll area it is clipped to it: inside it across, from its top
    // down. The strip above a page is not.
    let area = SCROLL_AREAS.with_borrow(|areas| {
        areas
            .iter()
            .find(|a| {
                let view = a.bounds();
                clip.left() >= view.left() - px(1.0)
                    && clip.right() <= view.right() + px(1.0)
                    && clip.top() >= view.top() - px(1.0)
            })
            .cloned()
    });
    if let Some(area) = area {
        scroll_into_view(&area, bounds, px(12.0), window);
    }
}

/// Scrolls `area` to show all of `bounds` (drawn in it), `margin` clear of
/// its edges, or its top.
pub fn scroll_into_view(
    area: &ScrollHandle,
    bounds: Bounds<Pixels>,
    margin: Pixels,
    window: &mut Window,
) {
    let (view, offset) = (area.bounds(), area.offset());
    let mut y = offset.y;
    if bounds.bottom() + margin > view.bottom() {
        y -= bounds.bottom() + margin - view.bottom();
    }
    let top = bounds.top() + (y - offset.y);
    if top - margin < view.top() {
        y += view.top() - (top - margin);
    }
    let y = y.clamp(-area.max_offset().y, px(0.0));
    if y != offset.y {
        area.set_offset(point(offset.x, y));
        // Drawn again next frame (`refresh` does nothing while drawing).
        window.request_animation_frame();
    }
}

/// Up and Down (Left and Right, `across`), Home and End, among `count`
/// things side by side, the `at`th one the keyboard's: the one they go to,
/// with no modifier down.
pub fn arrow_step(
    e: &KeyDownEvent,
    at: Option<usize>,
    count: usize,
    across: bool,
) -> Option<usize> {
    let m = &e.keystroke.modifiers;
    if m.platform || m.alt || m.control || m.shift {
        return None;
    }
    step(&e.keystroke.key, at, count, across)
}

/// `key` among `count` things, the `at`th one the keyboard's: the one it
/// goes to, if it is an arrow (Left and Right, `across`; else Up and Down),
/// Home or End. The ends stop it; from none, the first arrow goes to the
/// first, or back to the last, as in a menu.
pub fn step(key: &str, at: Option<usize>, count: usize, across: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let (back, on) = if across {
        ("left", "right")
    } else {
        ("up", "down")
    };
    Some(match (key, at) {
        ("home", _) => 0,
        ("end", _) => last,
        (k, None) if k == on => 0,
        (k, None) if k == back => last,
        (k, Some(i)) if k == on => (i + 1).min(last),
        (k, Some(i)) if k == back => i.saturating_sub(1),
        _ => return None,
    })
}

/// What a scroll bar follows: a scrolled div's handle, or a GPUI list's
/// state. Offsets are GPUI's: negative as it scrolls down.
pub trait Scrolls: Clone + 'static {
    /// The height that shows.
    fn view_height(&self) -> Pixels;
    /// How far it scrolls.
    fn max_y(&self) -> Pixels;
    /// Where it is scrolled to.
    fn offset_y(&self) -> Pixels;
    fn set_offset_y(&self, y: Pixels);
    /// The bar's thumb is taken, or let go.
    fn dragging(&self, _held: bool) {}
}

impl Scrolls for ScrollHandle {
    fn view_height(&self) -> Pixels {
        self.bounds().size.height
    }
    fn max_y(&self) -> Pixels {
        self.max_offset().y
    }
    fn offset_y(&self) -> Pixels {
        self.offset().y
    }
    fn set_offset_y(&self, y: Pixels) {
        self.set_offset(point(self.offset().x, y));
    }
}

impl Scrolls for ListState {
    fn view_height(&self) -> Pixels {
        self.viewport_bounds().size.height
    }
    fn max_y(&self) -> Pixels {
        self.max_offset_for_scrollbar().y
    }
    fn offset_y(&self) -> Pixels {
        self.scroll_px_offset_for_scrollbar().y
    }
    fn set_offset_y(&self, y: Pixels) {
        self.set_offset_from_scrollbar(point(px(0.0), y));
    }
    // The list's height holds still while its thumb is dragged, as lines
    // that come into view are measured.
    fn dragging(&self, held: bool) {
        if held {
            self.scrollbar_drag_started();
        } else {
            self.scrollbar_drag_ended();
        }
    }
}

/// A scroll area's bar, beside it (in a parent with `relative()`, after it):
/// a thin thumb as long as the part that shows, when there is more than
/// shows. Dragged, it scrolls; a click beside it jumps there.
pub fn scrollbar(id: impl Into<ElementId>, handle: &impl Scrolls, t: Theme) -> impl IntoElement {
    let (handle, id) = (handle.clone(), id.into());
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            let view = f32::from(handle.view_height());
            let max = f32::from(handle.max_y());
            if max <= 0.5 || view <= 0.0 {
                return;
            }
            let length = px((view * (view / (view + max))).max(28.0)).min(bounds.size.height);
            let room = bounds.size.height - length;
            let thumb = |offset: Pixels| {
                bounds.origin.y + room * (-f32::from(offset) / max).clamp(0.0, 1.0)
            };
            // Where the thumb was grabbed, from its top, while it is dragged.
            let grab = window.use_keyed_state(id.clone(), cx, |_, _| None::<Pixels>);
            let dragging = grab.read(cx).is_some();
            let hovered = hitbox.is_hovered(window) || dragging;
            let top = thumb(handle.offset_y());
            let width = if hovered { px(7.0) } else { px(5.0) };
            let rect = Bounds::new(
                point(bounds.right() - width - px(3.0), top + px(2.0)),
                size(width, length - px(4.0)),
            );
            let ink = t.primary.opacity(if hovered { 0.38 } else { 0.22 });
            window.paint_quad(quad(rect, px(3.5), ink, px(0.0), ink, BorderStyle::Solid));
            // Scrolled to where the thumb's top goes.
            let scroll_to = {
                let handle = handle.clone();
                move |thumb_top: Pixels| {
                    let along = (f32::from(thumb_top - bounds.origin.y) / f32::from(room).max(1.0))
                        .clamp(0.0, 1.0);
                    handle.set_offset_y(px(-(max * along)));
                }
            };
            let (h, g, to, held) = (
                hitbox.clone(),
                grab.clone(),
                scroll_to.clone(),
                handle.clone(),
            );
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !h.is_hovered(window) {
                    return;
                }
                let y = e.position.y;
                // On the thumb, it is held where it was grabbed; beside it,
                // the thumb comes there.
                let on_thumb = y >= top && y <= top + length;
                let at = if on_thumb { y - top } else { length / 2.0 };
                held.dragging(true);
                if !on_thumb {
                    to(y - at);
                }
                g.update(cx, |grab, _| *grab = Some(at));
                cx.stop_propagation();
                window.refresh();
            });
            let (g, to, held) = (grab.clone(), scroll_to, handle.clone());
            window.on_mouse_event(move |e: &MouseMoveEvent, _, window, cx| {
                if let Some(at) = *g.read(cx) {
                    if e.pressed_button.is_none() {
                        g.update(cx, |grab, _| *grab = None);
                        held.dragging(false);
                    } else {
                        to(e.position.y - at);
                    }
                    window.refresh();
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, _, window, cx| {
                if grab.read(cx).is_some() {
                    grab.update(cx, |grab, _| *grab = None);
                    handle.dragging(false);
                    window.refresh();
                }
            });
        },
    )
    .absolute()
    .top_0()
    .right_0()
    .h_full()
    .w(px(13.0))
}

/// A scroll area filling what is left, with its bar beside it; what
/// scrolls fades out toward an edge with more beyond it.
pub fn scrolled(
    area: Stateful<Div>,
    bar: impl Into<ElementId>,
    scroll: &ScrollHandle,
    t: Theme,
) -> impl IntoElement {
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .child(area.fade_y(px(Metrics::EDGE_FADE)))
        .child(scrollbar(bar, scroll, t))
}

/// `scrolled` for a GPUI list, which lays out only what shows: a long page
/// (the host's Logs).
pub fn scrolled_list(
    list: List,
    bar: impl Into<ElementId>,
    state: &ListState,
    t: Theme,
) -> impl IntoElement {
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .child(list.size_full().fade_y(px(Metrics::EDGE_FADE)))
        .child(scrollbar(bar, state, t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_step_and_stop_at_the_ends() {
        assert_eq!(step("down", None, 3, false), Some(0));
        assert_eq!(step("up", None, 3, false), Some(2));
        assert_eq!(step("down", Some(1), 3, false), Some(2));
        assert_eq!(step("down", Some(2), 3, false), Some(2));
        assert_eq!(step("up", Some(0), 3, false), Some(0));
        assert_eq!(
            (step("home", Some(2), 3, false), step("end", None, 3, false)),
            (Some(0), Some(2))
        );
        // Side by side, Left and Right; the others are not theirs.
        assert_eq!(step("right", Some(0), 3, true), Some(1));
        assert_eq!(step("left", Some(1), 3, true), Some(0));
        assert_eq!(
            (
                step("down", Some(0), 3, true),
                step("right", Some(0), 3, false)
            ),
            (None, None)
        );
        assert_eq!(
            (step("down", None, 0, false), step("a", Some(0), 3, false)),
            (None, None)
        );
    }

    #[test]
    fn a_click_hides_the_ring_the_keyboard_showed() {
        assert!(!keyboard_focus());
        keyboard_moved();
        assert!(keyboard_focus());
        assert!(clicked());
        assert!(!keyboard_focus() && !clicked());
    }
    /// A page of 100 lines 20 points high in a list 200 points high, its bar
    /// beside it: as the host's Logs page is.
    struct Lines {
        state: ListState,
    }

    impl Render for Lines {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let items = gpui::list(self.state.clone(), |_, _, _| {
                div().w_full().h(px(20.0)).into_any_element()
            });
            div().size_full().child(
                div()
                    .w(px(300.0))
                    .h(px(200.0))
                    .flex()
                    .flex_col()
                    .child(scrolled_list(items, "bar", &self.state, Theme::dark())),
            )
        }
    }

    #[gpui::test]
    fn a_lists_bar_scrolls_it_and_holds_its_height_while_held(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, MouseButton};
        let state = ListState::new(100, gpui::ListAlignment::Top, px(0.0)).measure_all();
        let (_, cx) = cx.add_window_view(|_, _| Lines {
            state: state.clone(),
        });
        cx.run_until_parked();
        let scrolled = || -state.scroll_px_offset_for_scrollbar().y;
        let none = Modifiers::none();
        // 2000 points in 200: the thumb is 28 points high (its least), at the
        // top. Pressed below it, it comes there by its middle: the end.
        cx.simulate_mouse_down(point(px(294.0), px(186.0)), MouseButton::Left, none);
        cx.run_until_parked();
        assert_eq!(scrolled(), px(1800.0));
        assert!(
            state.is_scrollbar_dragging(),
            "held, the list's height holds"
        );
        // Dragged halfway up the bar's room, halfway down the page.
        cx.simulate_mouse_move(point(px(294.0), px(100.0)), MouseButton::Left, none);
        cx.run_until_parked();
        assert_eq!(scrolled(), px(900.0));
        cx.simulate_mouse_up(point(px(294.0), px(100.0)), MouseButton::Left, none);
        cx.run_until_parked();
        assert!(!state.is_scrollbar_dragging(), "let go");
        assert_eq!(scrolled(), px(900.0));
    }
}
