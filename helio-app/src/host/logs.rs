//! The host's log, following its end.
//!
//! The host sends its log's last 400 lines; the page lays out only those on
//! screen (a GPUI list), each a whole number of lines high. Every one laid
//! out on each frame of a scroll took most of a frame at 120 Hz.

use std::rc::Rc;

use gpui::{
    div, list, prelude::*, px, AnyElement, ClipboardItem, Context, FollowMode, ListAlignment,
    ListState,
};
use helio_ui::{button, IconName, Ink, Metrics, Radius, Theme, Type};

use super::HostPages;

/// The Logs page's list: drawn from the top, following the end until
/// scrolled away from it, and again once scrolled back.
pub(super) fn list_state() -> ListState {
    let state = ListState::new(0, ListAlignment::Top, px(200.0));
    state.set_follow_mode(FollowMode::Tail);
    state
}

/// How many of `old`'s lines are gone from the front of `new`: `new` goes on
/// from where `old`'s other lines end. All of them when nothing carries on.
fn dropped(old: &[String], new: &[String]) -> usize {
    (0..=old.len())
        .find(|&k| new.starts_with(&old[k..]))
        .unwrap_or(old.len())
}

impl HostPages {
    /// The log as the host last sent it: the list loses the lines gone from
    /// the front and gains those added at the end, so lines scrolled to stay
    /// where they are while the log moves on.
    pub(super) fn take_logs(&mut self, text: &str) {
        let new: Vec<String> = text.lines().map(str::to_string).collect();
        if *new == **self.log_lines {
            return;
        }
        let old = self.log_lines.len();
        let gone = dropped(&self.log_lines, &new);
        let kept = old - gone;
        self.logs.splice(0..gone, 0);
        self.logs.splice(kept..kept, new.len() - kept);
        self.log_lines = Rc::new(new);
    }

    pub(super) fn logs(&mut self, t: Theme, _cx: &mut Context<Self>) -> AnyElement {
        let lines = self.log_lines.clone();
        let copy = lines.join("\n");
        let empty = lines.is_empty();
        let actions = helio_ui::page_actions(vec![button("copy-logs", "Copy", t)
            .icon(IconName::Copy)
            .disabled(empty)
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
            })
            .into_any_element()]);
        let log: AnyElement = if empty {
            div()
                .p(px(12.0))
                .text_color(t.tertiary)
                .child("Reading the log…")
                .into_any_element()
        } else {
            // A list places its lines at its whole width (its own padding
            // is only above and below them): the sides' is around it.
            div()
                .size_full()
                .px(px(12.0))
                .child(
                    list(self.logs.clone(), move |ix, _, _| match lines.get(ix) {
                        Some(line) => log_line(line, t),
                        None => div().into_any_element(),
                    })
                    .size_full()
                    .py(px(12.0))
                    .fade_y(px(Metrics::EDGE_FADE)),
                )
                .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(helio_ui::page_strip())
            // The page's column, as every page's; the log fills the rest of
            // the window's height.
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_center()
                    .px(px(28.0))
                    .pb(px(14.0))
                    .child(div().w_full().min_w_0().max_w(px(Metrics::PAGE)).child(
                        helio_ui::page_header(
                            "Logs",
                            Some("The last 400 lines of helio-host.log.".into()),
                            Some(actions),
                            t,
                        ),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .justify_center()
                    .px(px(28.0))
                    .pb(px(24.0))
                    .child(
                        div()
                            .h_full()
                            .w_full()
                            .min_w_0()
                            .max_w(px(Metrics::PAGE))
                            .rounded(px(Radius::CARD))
                            .border_1()
                            .border_color(t.card_stroke)
                            .bg(t.card)
                            .font_family(helio_ui::mono_font())
                            .text_size(px(Type::META))
                            .line_height(px(16.0))
                            .child(log),
                    ),
            )
            .into_any_element()
    }
}

/// One line of the log: "2026-09-29T07:23:36.084844Z  INFO helio_host::host:
/// …" as the time of day, the level and the rest; any other line as it is.
fn log_line(l: &str, t: Theme) -> AnyElement {
    let mut parts = l.splitn(2, ' ');
    let stamp = parts.next().unwrap_or_default();
    let rest = parts.next().unwrap_or_default().trim_start();
    let (level, message) = rest.split_once(' ').unwrap_or(("", rest));
    let time = stamp
        .get(11..19)
        .filter(|_| stamp.len() > 20 && stamp.as_bytes()[10] == b'T');
    // Each line as wide as the list, laid out on its own: long ones wrap.
    let Some(time) = time else {
        return div()
            .w_full()
            .text_color(t.primary.alpha(0.78))
            .child(l.to_string())
            .into_any_element();
    };
    let tint = match level {
        "ERROR" => t.ink(Ink::DANGER),
        "WARN" => t.ink(Ink::ATTENTION),
        _ => t.tertiary,
    };
    div()
        .w_full()
        .flex()
        .gap(px(10.0))
        .child(
            div()
                .flex_none()
                .text_color(t.tertiary)
                .child(time.to_string()),
        )
        .child(
            div()
                .flex_none()
                .w(px(40.0))
                .text_color(tint)
                .child(level.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(t.primary.alpha(0.82))
                .child(message.trim_start().to_string()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::dropped;

    fn lines(s: &str) -> Vec<String> {
        s.split(' ')
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn the_log_moving_on_drops_lines_from_the_front() {
        // The last 4 lines, then 2 more: 2 gone from the front.
        assert_eq!(dropped(&lines("a b c d"), &lines("c d e f")), 2);
        // Lines added before the log was full: none gone.
        assert_eq!(dropped(&lines("a b"), &lines("a b c")), 0);
        // Unchanged.
        assert_eq!(dropped(&lines("a b"), &lines("a b")), 0);
        // A log started again: every line gone.
        assert_eq!(dropped(&lines("a b"), &lines("x y")), 2);
        assert_eq!(dropped(&lines(""), &lines("x")), 0);
        // Repeated lines carry on from the earliest place they can.
        assert_eq!(dropped(&lines("a a b"), &lines("a b c")), 1);
    }
}
