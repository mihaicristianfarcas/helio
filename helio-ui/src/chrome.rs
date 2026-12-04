//! The window's parts: a sidebar
//! on the glass, its rows on a glass pill that slides to the page picked, a
//! header over each group and a foot; and pages, a strip along the title bar
//! over a column that scrolls, with its bar.
//!
//! The window's root paints nothing: the sidebar tints the glass with
//! `Theme::sidebar`, the page column with `Theme::background` (setup with
//! `Theme::reading`).
//!
//! The sidebar and a page's side panel are as wide as they were dragged
//! ([`divider`]): the app keeps the widths, within what it allows.
//!
//! The strips along the top are the title bar: where nothing is on them,
//! they move the window ([`drag_area`]). On Windows the app draws the
//! caption buttons too ([`caption_buttons`]); Windows itself moves,
//! snaps and maximizes the window from them, as it does from its own title
//! bar (GPUI's `WindowControlArea`).

#[cfg(target_os = "linux")]
use gpui::MouseButton;
#[cfg(any(windows, target_os = "linux"))]
use gpui::Pixels;
use gpui::{
    div, prelude::*, px, AnyElement, CursorStyle, Div, ElementId, FontWeight, Rgba, ScrollHandle,
    Stateful, Window, WindowControlArea,
};

use crate::controls::dot;
use crate::focus::{focus_ring, scrolled};
use crate::icon::{icon, IconName};
use crate::motion::Glide;
use crate::theme::{hex, rgba, Metrics, Radius, Theme, Type, ACCENT_DEEP};

/// The air above the sidebar's rows and below its foot, where nothing else
/// sits there (no traffic lights).
const SIDEBAR_EDGE: f32 = 14.0;
/// The air the rows' list keeps above its first row.
const NAV_TOP: f32 = 6.0;

/// The sidebar's column, `width` wide: the title bar's lane, then what goes
/// in it. On a Mac the lane holds the traffic lights; elsewhere (the caption
/// buttons are over the page on Windows, the system's title bar above on
/// Linux) the first row is as far from the top as the foot's line is from
/// the bottom.
pub fn sidebar(width: f32, t: Theme) -> Div {
    div()
        .flex_none()
        .w(px(width))
        .h_full()
        .flex()
        .flex_col()
        .bg(t.sidebar)
        .border_r_1()
        .border_color(t.hairline)
        .child(drag_area().flex_none().h(px(if cfg!(target_os = "macos") {
            Metrics::TITLE_BAR
        } else {
            SIDEBAR_EDGE - NAV_TOP
        })))
}

/// Where the window is moved from: an empty part of a strip along the top.
/// Nothing on it may be clickable: Windows takes a press there for its own
/// (a move, a double-click maximizing), and Linux starts a compositor move or
/// maximize/window menu directly (GPUI's Linux backends ignore
/// `WindowControlArea` hit-testing).
pub fn drag_area() -> Div {
    let strip = div().window_control_area(WindowControlArea::Drag);
    #[cfg(target_os = "linux")]
    let strip = strip
        .on_mouse_down(MouseButton::Left, |e, window, _| {
            if e.click_count == 2 {
                window.zoom_window();
            } else {
                window.start_window_move();
            }
        })
        .on_mouse_down(MouseButton::Right, |e, window, _| {
            window.show_window_menu(e.position);
        });
    strip
}

/// How wide the strip a divider is dragged by is, over the line between two
/// panels.
const DIVIDER_GRIP: f32 = 6.0;

/// Which edge of what it is in a divider is measured from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Left,
    Right,
}

/// What a divider drags (GPUI's drag: it follows the pointer out of the
/// window, and ends as the button is let go anywhere). The view's root
/// takes `on_drag_move::<DividerDrag>` and moves the line.
pub struct DividerDrag;

/// The line between two panels, `at` points from `edge` of what it is in
/// (which is `relative()`), as a strip the pointer drags it by. Over the
/// rows beside it, only the divider is under the pointer. The caller adds
/// what a press does (note where it started; a double click, back to the
/// first width), and draws it after the panels it is between, to be over
/// them.
pub fn divider(id: impl Into<ElementId>, edge: Edge, at: f32) -> Stateful<Div> {
    let from = px(at - DIVIDER_GRIP / 2.0);
    div()
        .id(id)
        .absolute()
        .top_0()
        .bottom_0()
        .map(|d| match edge {
            Edge::Left => d.left(from),
            Edge::Right => d.right(from),
        })
        .w(px(DIVIDER_GRIP))
        .occlude()
        .cursor(CursorStyle::ResizeLeftRight)
        .on_drag(DividerDrag, |_, _, _, cx| cx.new(|_| gpui::Empty))
}

/// The caption buttons' height, as Windows 11 draws them.
#[cfg(any(windows, target_os = "linux"))]
const CAPTION_HEIGHT: Pixels = px(32.0);
/// The caption buttons' glyphs' size: Windows 11 draws Segoe Fluent Icons'
/// at 10 pt in its own title bars.
#[cfg(windows)]
const CAPTION_GLYPH: f32 = 10.0;

/// Window caption buttons (minimize, maximize/restore, close) at the window's
/// top right, over everything (sheets too: the window can always be closed).
///
/// - Windows: Windows' own glyphs (Segoe Fluent Icons; Segoe MDL2 Assets before
///   Windows 11) and `WindowControlArea` so Windows handles clicks and snap
///   layouts.
/// - Linux with client-side decorations (`Decorations::Client`, e.g. GNOME
///   Wayland where Mutter does not offer server-side title bars): buttons
///   respecting the compositor's advertised `WindowControls`.
/// - macOS and Linux with server-side decorations: none (the system draws them).
pub fn caption_buttons(window: &Window, t: Theme) -> Option<AnyElement> {
    #[cfg(windows)]
    let buttons = windows_caption_buttons(window, t);
    #[cfg(target_os = "linux")]
    let buttons = linux_caption_buttons(window, t);
    #[cfg(not(any(windows, target_os = "linux")))]
    let buttons = {
        let _ = (window, t);
        None
    };
    buttons
}

#[cfg(windows)]
fn windows_caption_buttons(window: &Window, t: Theme) -> Option<AnyElement> {
    let font = if crate::glass::windows_build() >= 22000 {
        "Segoe Fluent Icons"
    } else {
        "Segoe MDL2 Assets"
    };
    let ink = if window.is_window_active() {
        t.primary
    } else {
        t.tertiary
    };
    let button = |id: &'static str, glyph: &'static str, area: WindowControlArea| {
        let close = area == WindowControlArea::Close;
        div()
            .id(id)
            // The strip under it moves the window; this one does not.
            .occlude()
            .window_control_area(area)
            .w(px(Metrics::CAPTION_BUTTON))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(CAPTION_GLYPH))
            .text_color(ink)
            .hover(move |s| {
                if close {
                    // Windows 11's close red, with a white glyph.
                    s.bg(crate::theme::hex(0xc42b1c, 1.0))
                        .text_color(gpui::white())
                } else {
                    s.bg(t.hover)
                }
            })
            .active(move |s| {
                if close {
                    s.bg(crate::theme::hex(0xc42b1c, 0.9))
                        .text_color(gpui::white())
                } else {
                    s.bg(t.pressed)
                }
            })
            .child(glyph)
    };
    Some(
        div()
            .absolute()
            .top_0()
            .right_0()
            .h(CAPTION_HEIGHT)
            .flex()
            .font_family(font)
            .child(button(
                "caption-minimize",
                "\u{e921}",
                WindowControlArea::Min,
            ))
            .child(if window.is_maximized() {
                button("caption-restore", "\u{e923}", WindowControlArea::Max)
            } else {
                button("caption-maximize", "\u{e922}", WindowControlArea::Max)
            })
            .child(button(
                "caption-close",
                "\u{e8bb}",
                WindowControlArea::Close,
            ))
            .into_any_element(),
    )
}

#[cfg(target_os = "linux")]
fn linux_caption_buttons(window: &Window, t: Theme) -> Option<AnyElement> {
    if !matches!(
        window.window_decorations(),
        gpui::Decorations::Client { .. }
    ) {
        return None;
    }
    let controls = window.window_controls();
    let ink = if window.is_window_active() {
        t.primary
    } else {
        t.tertiary
    };
    let maximized = window.is_maximized();
    let base = |id: &'static str, close: bool| {
        div()
            .id(id)
            .occlude()
            .w(px(38.0))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .hover(move |s| {
                if close {
                    s.bg(crate::theme::hex(0xc42b1c, 1.0))
                } else {
                    s.bg(t.hover)
                }
            })
            .active(move |s| {
                if close {
                    s.bg(crate::theme::hex(0xc42b1c, 0.9))
                } else {
                    s.bg(t.pressed)
                }
            })
    };
    let mut row = div().absolute().top_0().right_0().h(CAPTION_HEIGHT).flex();
    if controls.minimize {
        row = row.child(
            base("caption-minimize", false)
                .child(icon(IconName::Minus, 13.0, ink))
                .on_click(|_, window, _| window.minimize_window()),
        );
    }
    if controls.maximize {
        let glyph: AnyElement = if maximized {
            // Layered squares for restore.
            div()
                .relative()
                .size(px(10.0))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .size(px(8.0))
                        .rounded(px(1.5))
                        .border_1()
                        .border_color(ink),
                )
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .size(px(8.0))
                        .rounded(px(1.5))
                        .bg(t.background)
                        .border_1()
                        .border_color(ink),
                )
                .into_any_element()
        } else {
            div()
                .size(px(9.0))
                .rounded(px(1.5))
                .border_1()
                .border_color(ink)
                .into_any_element()
        };
        row = row.child(
            base(
                if maximized {
                    "caption-restore"
                } else {
                    "caption-maximize"
                },
                false,
            )
            .child(glyph)
            .on_click(|_, window, _| window.zoom_window()),
        );
    }
    row = row.child(
        base("caption-close", true)
            .child(icon(IconName::Close, 13.0, ink))
            .on_click(|_, window, _| window.remove_window()),
    );
    Some(row.into_any_element())
}

/// Interactive resize grips along the window's edges and corners on Linux when
/// the compositor uses client-side decorations (`Decorations::Client`).
pub fn resize_handles(window: &Window) -> Option<AnyElement> {
    #[cfg(target_os = "linux")]
    {
        use gpui::ResizeEdge;

        let gpui::Decorations::Client { tiling } = window.window_decorations() else {
            return None;
        };
        if window.is_maximized() || window.is_fullscreen() {
            return None;
        }
        const EDGE: f32 = 5.0;
        const CORNER: f32 = 10.0;
        let grip = |edge: ResizeEdge, cursor: CursorStyle| {
            div().absolute().cursor(cursor).on_mouse_down(
                MouseButton::Left,
                move |_, window, cx| {
                    cx.stop_propagation();
                    window.start_window_resize(edge);
                },
            )
        };
        let mut layer = div().absolute().inset_0();
        if !tiling.top {
            layer = layer.child(
                grip(ResizeEdge::Top, CursorStyle::ResizeUpDown)
                    .top_0()
                    .left(px(CORNER))
                    .right(px(CORNER))
                    .h(px(EDGE)),
            );
        }
        if !tiling.bottom {
            layer = layer.child(
                grip(ResizeEdge::Bottom, CursorStyle::ResizeUpDown)
                    .bottom_0()
                    .left(px(CORNER))
                    .right(px(CORNER))
                    .h(px(EDGE)),
            );
        }
        if !tiling.left {
            layer = layer.child(
                grip(ResizeEdge::Left, CursorStyle::ResizeLeftRight)
                    .left_0()
                    .top(px(CORNER))
                    .bottom(px(CORNER))
                    .w(px(EDGE)),
            );
        }
        if !tiling.right {
            layer = layer.child(
                grip(ResizeEdge::Right, CursorStyle::ResizeLeftRight)
                    .right_0()
                    .top(px(CORNER))
                    .bottom(px(CORNER))
                    .w(px(EDGE)),
            );
        }
        if !tiling.top && !tiling.left {
            layer = layer.child(
                grip(ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight)
                    .top_0()
                    .left_0()
                    .size(px(CORNER)),
            );
        }
        if !tiling.top && !tiling.right {
            layer = layer.child(
                grip(ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft)
                    .top_0()
                    .right_0()
                    .size(px(CORNER)),
            );
        }
        if !tiling.bottom && !tiling.left {
            layer = layer.child(
                grip(ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft)
                    .bottom_0()
                    .left_0()
                    .size(px(CORNER)),
            );
        }
        if !tiling.bottom && !tiling.right {
            layer = layer.child(
                grip(ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight)
                    .bottom_0()
                    .right_0()
                    .size(px(CORNER)),
            );
        }
        Some(layer.into_any_element())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window;
        None
    }
}

/// The sidebar's rows, the glass pill behind the one `selected` (its index
/// among those noted with `glide`), sliding to the next.
pub fn nav_list(glide: &Glide, selected: Option<usize>, t: Theme) -> Div {
    div()
        .flex_1()
        .min_h_0()
        .px(px(8.0))
        .pt(px(NAV_TOP))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .relative()
        .child(glide.layer(selected, t.selected, t.selected_stroke, Radius::ROW))
}

/// A sidebar row: its icon and name, `index` among the rows the pill slides
/// between; `on` is the page shown. Hovered, it stays so once picked, as the
/// pill slides to it. `ring`: the keyboard has it.
#[allow(clippy::too_many_arguments)]
pub fn nav_row(
    id: impl Into<ElementId>,
    label: impl Into<gpui::SharedString>,
    glyph: IconName,
    on: bool,
    index: usize,
    glide: &Glide,
    ring: bool,
    t: Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex_none()
        .h(px(Metrics::NAV_ROW))
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .rounded(px(Radius::ROW))
        .border_1()
        .border_color(rgba(0.0, 0.0, 0.0, 0.0))
        .text_size(px(Type::BODY))
        .text_color(if on {
            t.primary
        } else {
            t.primary.opacity(0.78)
        })
        .child(glide.item(index))
        .hover(|s| s.bg(t.hover))
        .when(!on, |d| d.cursor_pointer())
        .child(icon(glyph, 15.0, if on { t.primary } else { t.secondary }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(label.into()),
        )
        .when(ring, |d| d.child(focus_ring(t, Radius::ROW, 0.0)))
}

/// A sidebar row's status, at its right: a plain dot in the status's
/// colour (an [`Ink`] hue, or the accent), deepened on light surfaces. No
/// halo and no count inside, so every mark along the sidebar is one kind
/// and only its colour says what it is.
pub fn nav_dot(hue: Rgba, t: Theme) -> Div {
    let ink = if hue == t.accent && !t.dark {
        // On light surfaces the soft blue is faint, and pulled toward the
        // text, as `ink` pulls other hues, it reads as gray: the deeper
        // accent, as a focus ring there is.
        hex(ACCENT_DEEP, 1.0)
    } else {
        t.ink(hue)
    };
    dot(ink, NAV_DOT)
}

/// A sidebar dot's size, in points: the size of the status dots elsewhere
/// (a session's "waiting for you").
const NAV_DOT: f32 = 7.0;

/// A sidebar row's count, at its right.
pub fn nav_count(n: usize, t: Theme) -> Div {
    div()
        .text_size(px(Type::META))
        .text_color(t.tertiary)
        .child(n.to_string())
}

/// The name over a group of the sidebar's rows.
pub fn sidebar_header(label: impl Into<gpui::SharedString>, t: Theme) -> Div {
    div()
        .flex_none()
        .pt(px(14.0))
        .pb(px(4.0))
        .px(px(9.0))
        .text_size(px(Type::META))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.tertiary)
        .child(label.into())
}

/// The sidebar's foot: a line of small text (the version, or what the app
/// is doing).
pub fn sidebar_foot(t: Theme) -> Div {
    div()
        .flex_none()
        .px(px(17.0))
        .pb(px(SIDEBAR_EDGE))
        .pt(px(6.0))
        .text_size(px(Type::SMALL))
        .text_color(t.tertiary)
}

/// A page's strip along the top, above its title ([`Metrics::TITLE_BAR`]):
/// nothing is on it, so all of it moves the window.
pub fn page_strip() -> Div {
    drag_area().flex_none().h(px(Metrics::TITLE_BAR))
}

/// A page: its strip along the top, then its content in a column,
/// scrolling with a bar beside it.
pub fn page(
    id: &'static str,
    scroll: &ScrollHandle,
    width: f32,
    t: Theme,
    content: impl IntoElement,
) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(page_strip())
        .child(scrolled(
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
                        .child(div().w_full().min_w_0().max_w(px(width)).child(content)),
                ),
            ElementId::Name(format!("{id}-bar").into()),
            scroll,
            t,
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, Context, DragMoveEvent, Modifiers, MouseButton, TestAppContext};

    /// A panel and the page beside it, the panel as wide as its divider is
    /// dragged: as the app's sidebar is.
    struct Panels {
        width: f32,
        pressed: Option<(f32, f32)>,
        let_go: bool,
    }

    impl Render for Panels {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if self.pressed.is_some() && !cx.has_active_drag() {
                self.let_go = true;
            }
            let width = self.width;
            div()
                .size_full()
                .relative()
                .flex()
                .on_drag_move(cx.listener(|this, e: &DragMoveEvent<DividerDrag>, _, cx| {
                    if let Some((from, width)) = this.pressed {
                        this.width = width + f32::from(e.event.position.x) - from;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .id("panel")
                        .w(px(width))
                        .h_full()
                        .on_click(|_, _, _| {}),
                )
                .child(div().id("page").flex_1().h_full().on_click(|_, _, _| {}))
                .child(divider("divider", Edge::Left, width).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, _, _| {
                        this.pressed = Some((f32::from(e.position.x), width));
                    }),
                ))
        }
    }

    #[gpui::test]
    fn a_divider_dragged_moves_its_panel_edge_with_the_pointer(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Panels {
            width: 200.0,
            pressed: None,
            let_go: false,
        });
        let none = Modifiers::none();
        // On the line, a point to the right of it: still the divider's.
        cx.simulate_mouse_down(point(px(202.0), px(100.0)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(px(230.0), px(110.0)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(px(262.0), px(120.0)), MouseButton::Left, none);
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.width), 260.0);
        cx.simulate_mouse_up(point(px(262.0), px(120.0)), MouseButton::Left, none);
        cx.run_until_parked();
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(
            view.read_with(cx, |v, _| v.let_go),
            "the drag ends as it is let go"
        );
    }

    #[gpui::test]
    fn away_from_the_line_a_press_is_the_panels(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Panels {
            width: 200.0,
            pressed: None,
            let_go: false,
        });
        cx.simulate_mouse_down(
            point(px(150.0), px(100.0)),
            MouseButton::Left,
            Modifiers::none(),
        );
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.pressed.is_none()));
    }
}
