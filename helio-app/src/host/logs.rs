//! The host's log, newest first.
//!
//! The host sends its log's last 400 lines. The page scrolls as a whole, as
//! every page does, its header first (Copy, the log in its own order), then
//! the entries on the window's glass, the newest on top: each a stamped line
//! and the lines under it that have no stamp (a backtrace), in their order.
//! It is a GPUI list, which lays out only what shows, each line a whole
//! number of lines high. A scrolled div lays out every child on each frame
//! of a scroll, and 400 lines took most of a frame at 120 Hz.

use std::rc::Rc;

use gpui::{
    div, list, prelude::*, px, AnyElement, ClipboardItem, Context, ListAlignment, ListState,
};
use helio_ui::{button, IconName, Ink, Metrics, Theme, Type};

use super::HostPages;

/// The list's items before the entries (the page's header) and after them
/// (the page's room at its foot).
const BEFORE: usize = 1;
const AFTER: usize = 1;

/// The Logs page's list: drawn from the top, every entry measured once
/// (and again at another width), so its bar knows the page's length.
pub(super) fn list_state() -> ListState {
    ListState::new(BEFORE + AFTER, ListAlignment::Top, px(200.0)).measure_all()
}

/// How many of `old`'s lines are gone from the front of `new`: `new` goes on
/// from where `old`'s other lines end. All of them when nothing carries on.
fn dropped(old: &[String], new: &[String]) -> usize {
    (0..=old.len())
        .find(|&k| new.starts_with(&old[k..]))
        .unwrap_or(old.len())
}

/// Where each entry of the log starts: at each stamped line, and at the
/// first line, stamped or not (the rest of an entry cut by the 400).
fn entry_starts(lines: &[String]) -> Vec<usize> {
    (0..lines.len())
        .filter(|&i| i == 0 || stamped(&lines[i]).is_some())
        .collect()
}

/// How the list's entries, newest first, change as the log moves on.
#[derive(Debug, PartialEq)]
struct Moved {
    /// Taken off its foot (the oldest), and put on there in their place
    /// (what is left of an entry whose first lines went).
    oldest_gone: usize,
    oldest_new: usize,
    /// The newest entry kept has more lines (its backtrace was still being
    /// written).
    newest_grew: bool,
    /// Put on its top, under the header.
    newest_new: usize,
}

/// `old` and `new` as the host sent them, with their `entry_starts`. Lines
/// keep their place as the log moves on (`dropped` says by how many), so
/// an entry is the same one where it starts at the same line.
fn moved(old: &[String], old_starts: &[usize], new: &[String], new_starts: &[usize]) -> Moved {
    let gone = dropped(old, new);
    // Entries whose first line went from the front.
    let oldest_gone = old_starts.iter().filter(|&&s| s < gone).count();
    let kept = old_starts.len() - oldest_gone;
    // New entries before the oldest kept one: all of them, if none is.
    let first_kept = old_starts.get(oldest_gone).map(|s| s - gone);
    let oldest_new = new_starts
        .iter()
        .filter(|&&s| first_kept.is_none_or(|k| s < k))
        .count();
    let entry = |lines: &[String], starts: &[usize], i: usize| {
        lines[starts[i]..starts.get(i + 1).copied().unwrap_or(lines.len())].to_vec()
    };
    let newest_grew = kept > 0
        && entry(old, old_starts, old_starts.len() - 1)
            != entry(new, new_starts, oldest_new + kept - 1);
    Moved {
        oldest_gone,
        oldest_new,
        newest_grew,
        newest_new: new_starts.len() - oldest_new - kept,
    }
}

/// `m` done to the list of `old` entries, newest first: GPUI's splices move
/// the place scrolled to along with what is put on or taken off above it.
fn splice(list: &ListState, old: usize, m: &Moved) {
    list.splice(BEFORE + old - m.oldest_gone..BEFORE + old, m.oldest_new);
    if m.newest_grew {
        list.splice(BEFORE..BEFORE + 1, 1);
    }
    list.splice(BEFORE..BEFORE, m.newest_new);
}

impl HostPages {
    /// The log as the host last sent it: the list loses the oldest entries
    /// at its foot and gains the newest under the header, so the entries
    /// scrolled to stay where they are while the log moves on, and the top
    /// of the page shows the newest as they come.
    pub(super) fn take_logs(&mut self, text: &str) {
        let new: Vec<String> = text.lines().map(str::to_string).collect();
        if *new == **self.log_lines {
            return;
        }
        let starts = entry_starts(&new);
        let m = moved(&self.log_lines, &self.log_starts, &new, &starts);
        splice(&self.logs, self.log_starts.len(), &m);
        self.log_lines = Rc::new(new);
        self.log_starts = Rc::new(starts);
    }

    pub(super) fn logs(&mut self, t: Theme, _cx: &mut Context<Self>) -> AnyElement {
        let (lines, starts) = (self.log_lines.clone(), self.log_starts.clone());
        let copy: Rc<str> = lines.join("\n").into();
        let items = list(self.logs.clone(), move |ix, _, _| {
            // The newest entry first.
            let entry = ix
                .checked_sub(BEFORE)
                .and_then(|i| starts.len().checked_sub(i + 1));
            let item = if ix < BEFORE {
                header(copy.clone(), lines.is_empty(), t)
            } else if let Some(e) = entry {
                let end = starts.get(e + 1).copied().unwrap_or(lines.len());
                div()
                    .flex()
                    .flex_col()
                    .children(lines[starts[e]..end].iter().map(|l| log_line(l, t)))
            } else if lines.is_empty() {
                div()
                    .pb(px(32.0))
                    .text_size(px(Type::BODY))
                    .text_color(t.tertiary)
                    .child("Reading the log…")
            } else {
                // The page's room at its foot, as every page has.
                div().h(px(32.0))
            };
            column(item)
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(helio_ui::page_strip())
            .child(helio_ui::scrolled_list(items, "logs-bar", &self.logs, t))
            .into_any_element()
    }
}

/// An item in the page's column, as every page's content is: centred, as
/// wide as a page at most. One element around it: only the lines on
/// screen are laid out, but each frame of a scroll lays out those.
fn column(item: gpui::Div) -> AnyElement {
    div()
        .w_full()
        .flex()
        .justify_center()
        .px(px(28.0))
        .child(item.w_full().min_w_0().max_w(px(Metrics::PAGE)))
        .into_any_element()
}

/// The page's title, what it shows and Copy, over the lines.
fn header(copy: Rc<str>, empty: bool, t: Theme) -> gpui::Div {
    let actions = helio_ui::page_actions(vec![button("copy-logs", "Copy", t)
        .icon(IconName::Copy)
        .disabled(empty)
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))
        })
        .into_any_element()]);
    div().pb(px(14.0)).child(helio_ui::page_header(
        "Logs",
        Some("The last 400 lines of helio-host.log, the newest first.".into()),
        Some(actions),
        t,
    ))
}

/// A stamped line of the log, "2026-09-29T07:23:36.084844Z  INFO
/// helio_host::host: …", as the time of day, the level and the rest.
fn stamped(l: &str) -> Option<(&str, &str, &str)> {
    let mut parts = l.splitn(2, ' ');
    let stamp = parts.next().unwrap_or_default();
    let rest = parts.next().unwrap_or_default().trim_start();
    let (level, message) = rest.split_once(' ').unwrap_or(("", rest));
    let time = stamp
        .get(11..19)
        .filter(|_| stamp.len() > 20 && stamp.as_bytes()[10] == b'T')?;
    Some((time, level, message))
}

/// One line of the log: a stamped one as its time of day, level and the
/// rest; any other line as it is.
fn log_line(l: &str, t: Theme) -> gpui::Div {
    // In the log's own type; laid out on its own, at the column's width:
    // long lines wrap.
    let text = || {
        div()
            .font_family(helio_ui::mono_font())
            .text_size(px(Type::SMALL))
            .line_height(px(18.0))
    };
    let Some((time, level, message)) = stamped(l) else {
        return text().text_color(t.primary).child(l.to_string());
    };
    let tint = match level {
        "ERROR" => t.ink(Ink::DANGER),
        "WARN" => t.ink(Ink::ATTENTION),
        _ => t.secondary,
    };
    text()
        .flex()
        .gap(px(10.0))
        .child(
            div()
                .flex_none()
                .text_color(t.secondary)
                .child(time.to_string()),
        )
        .child(
            div()
                .flex_none()
                .w(px(44.0))
                .text_color(tint)
                .child(level.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(t.primary)
                .child(message.trim_start().to_string()),
        )
}

#[cfg(test)]
mod tests {
    use super::{dropped, entry_starts, list_state, moved, splice, Moved, AFTER, BEFORE};
    use gpui::{px, ListOffset};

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

    /// Lines as the host writes them: stamped ones by their second, `+`
    /// for one with no stamp under the line before.
    fn log(s: &str) -> Vec<String> {
        s.split(' ')
            .filter(|l| !l.is_empty())
            .map(|l| match l.strip_prefix('+') {
                Some(rest) => format!("    at {rest}"),
                None => format!("2026-12-05T14:00:{l:0>2}.000000Z  INFO {l}"),
            })
            .collect()
    }

    fn change(old: &str, new: &str) -> Moved {
        let (old, new) = (log(old), log(new));
        moved(&old, &entry_starts(&old), &new, &entry_starts(&new))
    }

    #[test]
    fn an_entry_is_a_stamped_line_and_those_under_it() {
        assert_eq!(entry_starts(&log("1 2 +a +b 3")), [0, 1, 4]);
        // The rest of one cut by the 400 is an entry of its own.
        assert_eq!(entry_starts(&log("+a 1 2")), [0, 1, 2]);
        assert!(entry_starts(&log("")).is_empty());
    }

    #[test]
    fn the_newest_entries_come_in_on_top_and_the_oldest_go_from_the_foot() {
        let m = |oldest_gone, oldest_new, newest_grew, newest_new| Moved {
            oldest_gone,
            oldest_new,
            newest_grew,
            newest_new,
        };
        // Two more lines, two gone: two on top, two off the foot.
        assert_eq!(change("1 2 3 4", "3 4 5 6"), m(2, 0, false, 2));
        // Before the log was full: only on top.
        assert_eq!(change("1 2", "1 2 3"), m(0, 0, false, 1));
        assert_eq!(change("", "1 2"), m(0, 2, false, 0));
        // A backtrace still being written: the newest entry grew.
        assert_eq!(change("1 2 +a", "1 2 +a +b 3"), m(0, 0, true, 1));
        // An entry losing its first line: off the foot, what is left of it
        // put back there.
        assert_eq!(change("1 +a +b 2", "+a +b 2 3"), m(1, 1, false, 1));
        // A log started again: every entry replaced, at the foot.
        assert_eq!(change("1 2", "7 8 9"), m(2, 3, false, 0));
    }

    #[test]
    fn what_is_read_stays_put_and_the_top_shows_the_newest() {
        let list = list_state();
        let mut old = log("1 2 3 4 5 6");
        list.splice(BEFORE..BEFORE, entry_starts(&old).len());
        let next = |list: &gpui::ListState, old: &mut Vec<String>, new: &str| {
            let new = log(new);
            let m = moved(old, &entry_starts(old), &new, &entry_starts(&new));
            splice(list, entry_starts(old).len(), &m);
            *old = new;
        };
        // At the top: the header, then the two new entries under it.
        next(&list, &mut old, "3 4 5 6 7 8");
        assert_eq!(list.logical_scroll_top().item_ix, 0);
        assert_eq!(list.item_count(), BEFORE + 6 + AFTER);
        // Scrolled down to "5", three entries under the header: two more on
        // top, two off the foot, and "5" is still the one read.
        list.scroll_to(ListOffset {
            item_ix: BEFORE + 3,
            offset_in_item: px(4.0),
        });
        next(&list, &mut old, "5 6 7 8 9 10");
        let top = list.logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (BEFORE + 5, px(4.0)));
        assert_eq!(list.item_count(), BEFORE + 6 + AFTER);
    }
}
