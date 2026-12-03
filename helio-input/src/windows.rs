//! `SendInput` injection.
//!
//! Keys inject with `KEYEVENTF_SCANCODE`, so Windows derives the virtual key
//! from the scancode using the HOST's active layout. For positional input --
//! WASD, hotkeys, modifiers -- that is exactly right and is why games work.
//! For text entry the character follows the host's layout, not the client's.
//! That tradeoff is deliberate; it is not a bug.
//!
//! A trackpad's scrolling arrives as a distance and goes out as wheel units
//! (`scroll`), from the scaling of the display being streamed and the
//! lines a notch scrolls, both read as each scroll comes in: the user may
//! change either mid-session.

use helio_proto::input::{Button, InputEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
};
// XBUTTON1/XBUTTON2 live under WindowsAndMessaging in `windows` 0.61, not
// beside the MOUSEEVENTF_* flags they are used with. Taken from the SDK rather
// than hand-written as 1 and 2: a magic number here injects the wrong side
// button and nothing about that is visible until a player uses one.
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SystemParametersInfoW, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETKEYBOARDDELAY,
    SPI_GETKEYBOARDSPEED, SPI_GETWHEELSCROLLCHARS, SPI_GETWHEELSCROLLLINES,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, XBUTTON1, XBUTTON2,
};

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::scroll::{windows_notch_pixels, DEFAULT_LINES};
use crate::{
    AbsoluteTransform, DisplayRect, HeldSet, InputError, InputSink, RepeatRate, ScrollDistance,
    VirtualDesktop,
};

impl DisplayRect {
    /// The primary display's rectangle, in virtual-desktop coordinates.
    ///
    /// The primary display *defines* the virtual desktop's origin, so its
    /// top-left is (0, 0) by construction. `activate` makes the virtual display
    /// primary, which is why this is the right rectangle for the session.
    ///
    /// `SM_CXSCREEN` is in the desktop's coordinate space, not in scanned-out
    /// pixels: a display at 125% reports 2419 for a 3024-pixel-wide panel. That
    /// difference is exactly why the transform scales rather than assuming the
    /// stream and the desktop share units.
    pub fn primary() -> DisplayRect {
        // SAFETY: GetSystemMetrics reads global state and cannot fail.
        unsafe {
            DisplayRect {
                left: 0,
                top: 0,
                width: GetSystemMetrics(SM_CXSCREEN).max(0) as u32,
                height: GetSystemMetrics(SM_CYSCREEN).max(0) as u32,
            }
        }
    }
}

impl VirtualDesktop {
    /// The bounding rectangle of every attached display, as Windows reports it.
    ///
    /// This is the space `MOUSEEVENTF_VIRTUALDESK` normalises against, so it is
    /// what the absolute transform must be built from. It is larger than the
    /// captured display whenever the host's physical monitor is still attached,
    /// which is the normal case.
    pub fn current() -> VirtualDesktop {
        // SAFETY: GetSystemMetrics reads global state and cannot fail; an
        // unknown index simply returns 0.
        unsafe {
            VirtualDesktop {
                left: GetSystemMetrics(SM_XVIRTUALSCREEN),
                top: GetSystemMetrics(SM_YVIRTUALSCREEN),
                width: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(0) as u32,
                height: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(0) as u32,
            }
        }
    }
}

/// The E0 extended prefix rides in the scancode's high bit.
const EXTENDED_BIT: u16 = 0x8000;

pub struct SendInputSink {
    held: HeldSet,
    /// The stream's size: what the client's absolute positions are in.
    stream: (u32, u32),
    typist: Typist,
    repeat: RepeatRate,
    scroll: ScrollDistance,
}

impl SendInputSink {
    /// Positions in a `stream`-sized picture of the primary display.
    pub fn new(stream: (u32, u32)) -> SendInputSink {
        SendInputSink {
            held: HeldSet::new(),
            stream,
            typist: Typist::spawn(),
            repeat: keyboard_repeat(),
            scroll: ScrollDistance::new(),
        }
    }

    /// The streamed display's device-independent pixels per stream pixel,
    /// as it is now. `SM_CXSCREEN` and the monitor's DPI are both in this
    /// process's view of the desktop (real pixels and the real DPI when
    /// it is DPI-aware, as capture makes it; 96-dpi units and 96 when not),
    /// so their quotient is the display's width in DIPs either way.
    fn dips_per_stream_pixel(&self) -> f64 {
        let width = DisplayRect::primary().width as f64;
        width * 96.0 / primary_dpi() / self.stream.0.max(1) as f64
    }

    /// Stream pixels -> SendInput's absolute space, from the desktop as it is
    /// now. Not kept from the session's start: a game changes the display's
    /// mode under the session (a lower resolution in its settings), and a
    /// transform from before put every click somewhere else on the screen.
    /// Six `GetSystemMetrics` reads, per position.
    fn absolute(&self) -> AbsoluteTransform {
        AbsoluteTransform::new(
            VirtualDesktop::current(),
            DisplayRect::primary(),
            self.stream,
        )
    }

    /// Now, or behind the text still being typed, so order holds.
    fn send(&self, inputs: Vec<INPUT>) -> Result<(), InputError> {
        if inputs.is_empty() {
            return Ok(());
        }
        if !self.typist.busy() {
            return submit(&inputs);
        }
        match self.typist.queue(inputs, false) {
            None => Ok(()),
            Some(inputs) => submit(&inputs),
        }
    }

    fn push_inputs(&mut self, ev: InputEvent, out: &mut Vec<INPUT>) {
        match ev {
            InputEvent::KeyDown(sc) => out.push(key_input(sc, false)),
            InputEvent::KeyUp(sc) => out.push(key_input(sc, true)),
            InputEvent::MouseMoveRel { dx, dy } => {
                // Relative: no ABSOLUTE flag, so the delta is applied to the
                // current position. This is the path games read as raw motion
                // and it must never carry MOUSEEVENTF_ABSOLUTE.
                out.push(mouse_input(dx as i32, dy as i32, MOUSEEVENTF_MOVE.0, 0));
            }
            InputEvent::MouseMoveAbs { x, y } => {
                // Normalise stream pixels into the 0..=65535 space. The client
                // has already done window -> stream, so this is the
                // only transform the host performs.
                //
                // VIRTUALDESK below means Windows reads this pair across every
                // attached display, so the transform must be built from the
                // virtual desktop's bounds and the captured display's origin
                // within it -- not from the captured display's size alone.
                let (nx, ny) = self.absolute().normalize(x, y);
                out.push(mouse_input(
                    nx,
                    ny,
                    MOUSEEVENTF_MOVE.0 | MOUSEEVENTF_ABSOLUTE.0 | MOUSEEVENTF_VIRTUALDESK.0,
                    0,
                ));
            }
            InputEvent::ButtonDown(b) => out.push(button_input(b, false)),
            InputEvent::ButtonUp(b) => out.push(button_input(b, true)),
            InputEvent::Wheel { dv, dh } => wheel_inputs(dv as i32, dh as i32, out),
            InputEvent::Scroll { dv, dh } => {
                let scale = self.dips_per_stream_pixel();
                let notch = windows_notch_pixels(wheel_lines());
                let (dv, dh) = self.scroll.wheel_units(dv, dh, scale, notch);
                wheel_inputs(dv, dh, out);
            }
            // Text: each UTF-16 unit as a Unicode keystroke (Sunshine's way),
            // so it arrives as typed whatever the host's layout.
            InputEvent::Text(c) => {
                let mut units = [0u16; 2];
                for &unit in c.encode_utf16(&mut units).iter() {
                    for up in [false, true] {
                        let flags = if up {
                            KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                        } else {
                            KEYEVENTF_UNICODE
                        };
                        out.push(INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: Default::default(),
                                    wScan: unit,
                                    dwFlags: flags,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        });
                    }
                }
            }
        }
    }
}

fn submit(inputs: &[INPUT]) -> Result<(), InputError> {
    if inputs.is_empty() {
        return Ok(());
    }
    let mut sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() && sync_thread_desktop() {
        // The input desktop changed under us (a UAC prompt or the lock
        // screen is up): SendInput only reaches the desktop the calling
        // thread is attached to. Re-attach and retry once, as Sunshine's
        // SendInput path does (`misc.cpp`, `syncThreadDesktop`).
        // Works for the secure desktop only when running as SYSTEM.
        sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    }
    if sent as usize != inputs.len() {
        return Err(InputError::SendInput {
            sent,
            expected: inputs.len() as u32,
        });
    }
    Ok(())
}

/// How long after one typed character the next may go. Measured on
/// Windows 11's Notepad: 8 ms garbles, 12 ms and up does not.
const TEXT_GAP: Duration = Duration::from_millis(15);

/// Text, one character at a time. Windows 11's WinUI text fields (the new
/// Notepad) stall for a moment after each word, and read the Unicode
/// keystrokes that queue meanwhile as whichever came last -- "helio
/// rrrrrrrrrrrrown" for a sentence an agent typed. Layout keys fare no better
/// (they are dropped), and the stall is not on the thread a window message
/// would wait for, so the only cure is time: each character alone,
/// `TEXT_GAP` after the one before. On this thread, not the one packets
/// arrive on; whatever follows text while it is still being typed (an Enter,
/// a click) waits behind it.
struct Typist {
    jobs: Option<Sender<Job>>,
    /// Queued and not yet sent.
    pending: Arc<AtomicUsize>,
    /// Notified when `pending` reaches zero so [`Typist::cancel`] does not spin.
    idle: Arc<(Mutex<()>, Condvar)>,
    /// Jobs queued before a bump are dropped (`release_all`).
    generation: Arc<AtomicU64>,
    /// When this thread last sent something.
    sent: Arc<Mutex<Option<Instant>>>,
}

struct Job {
    inputs: Vec<INPUT>,
    /// A character, `TEXT_GAP` after the last.
    paced: bool,
    generation: u64,
}

impl Typist {
    fn spawn() -> Typist {
        let (tx, rx) = mpsc::channel::<Job>();
        let pending = Arc::new(AtomicUsize::new(0));
        let idle = Arc::new((Mutex::new(()), Condvar::new()));
        let generation = Arc::new(AtomicU64::new(0));
        let sent = Arc::new(Mutex::new(None));
        let (p, i, g, s) = (
            pending.clone(),
            idle.clone(),
            generation.clone(),
            sent.clone(),
        );
        let spawned = std::thread::Builder::new()
            .name("typist".into())
            .spawn(move || {
                let mut last: Option<Instant> = None;
                for job in rx {
                    if job.generation == g.load(Ordering::Acquire) {
                        if let (true, Some(wait)) = (
                            job.paced,
                            last.and_then(|t| TEXT_GAP.checked_sub(t.elapsed())),
                        ) {
                            std::thread::sleep(wait);
                        }
                        if let Err(e) = submit(&job.inputs) {
                            tracing::debug!(error = %e, "typing");
                        }
                        let now = Instant::now();
                        *s.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
                        if job.paced {
                            last = Some(now);
                        }
                    }
                    if p.fetch_sub(1, Ordering::AcqRel) == 1 {
                        let _guard = i.0.lock().unwrap_or_else(|e| e.into_inner());
                        i.1.notify_all();
                    }
                }
            });
        if let Err(e) = &spawned {
            tracing::warn!(error = %e, "no typing thread; text goes out at once");
        }
        Typist {
            jobs: spawned.ok().map(|_| tx),
            pending,
            idle,
            generation,
            sent,
        }
    }

    fn busy(&self) -> bool {
        self.pending.load(Ordering::Acquire) > 0
    }

    /// Returns the inputs when there is no thread to take them.
    fn queue(&self, inputs: Vec<INPUT>, paced: bool) -> Option<Vec<INPUT>> {
        let Some(jobs) = &self.jobs else {
            return Some(inputs);
        };
        self.pending.fetch_add(1, Ordering::AcqRel);
        let job = Job {
            inputs,
            paced,
            generation: self.generation.load(Ordering::Acquire),
        };
        if let Err(mpsc::SendError(job)) = jobs.send(job) {
            if self.pending.fetch_sub(1, Ordering::AcqRel) == 1 {
                let _guard = self.idle.0.lock().unwrap_or_else(|e| e.into_inner());
                self.idle.1.notify_all();
            }
            return Some(job.inputs);
        }
        None
    }

    /// Drop what is queued, and wait (briefly) for what is being sent.
    fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        let deadline = Instant::now() + Duration::from_millis(250);
        let mut guard = self.idle.0.lock().unwrap_or_else(|e| e.into_inner());
        while self.busy() {
            let Some(left) = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                break;
            };
            let (g, _) = self
                .idle
                .1
                .wait_timeout(guard, left)
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
        }
    }
}

impl Drop for Typist {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

fn key_input(scancode: u16, up: bool) -> INPUT {
    let extended = scancode & EXTENDED_BIT != 0;
    let mut flags = KEYEVENTF_SCANCODE;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: Default::default(),
                wScan: scancode & !EXTENDED_BIT,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn mouse_input(dx: i32, dy: i32, flags: u32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS(flags),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Wheel units as `SendInput` takes them: as they are, parts of a notch
/// included (Sunshine's `high_resolution_scrolling`, on by default,
/// `input.cpp`).
fn wheel_inputs(dv: i32, dh: i32, out: &mut Vec<INPUT>) {
    if dv != 0 {
        out.push(mouse_input(0, 0, MOUSEEVENTF_WHEEL.0, dv));
    }
    if dh != 0 {
        out.push(mouse_input(0, 0, MOUSEEVENTF_HWHEEL.0, dh));
    }
}

/// The primary display's DPI, as this process sees it (96 when it is not
/// DPI-aware); 96 when Windows cannot say. The primary is the display
/// streamed (`DisplayRect::primary`).
fn primary_dpi() -> f64 {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let (mut x, mut y) = (0u32, 0u32);
    // SAFETY: MonitorFromPoint takes the point by value and, with
    // DEFAULTTOPRIMARY, always returns a monitor; GetDpiForMonitor writes
    // two u32s through pointers to live locals.
    let read = unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y)
    };
    if read.is_err() || x == 0 {
        96.0
    } else {
        x as f64
    }
}

/// Lines a notch scrolls (vertical, horizontal), which Chromium reads too
/// (`web_input_event_builders_win.cc`). Like the keyboard's settings, the
/// SYSTEM account's (Windows' default, 3) for a service, the user's own for
/// a Helio Host run in their session. A notch that scrolls a page has no
/// distance to match: the default stands in for it.
fn wheel_lines() -> (f64, f64) {
    /// WinUser.h's `WHEEL_PAGESCROLL` (`UINT_MAX`), which `windows` 0.61
    /// leaves out.
    const WHEEL_PAGESCROLL: u32 = u32::MAX;
    let (mut lines, mut chars) = (3u32, 3u32);
    // SAFETY: each call writes one u32 through a pointer to a live local.
    unsafe {
        let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
        let _ = SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some(&mut lines as *mut u32 as *mut _),
            none,
        );
        let _ = SystemParametersInfoW(
            SPI_GETWHEELSCROLLCHARS,
            0,
            Some(&mut chars as *mut u32 as *mut _),
            none,
        );
    }
    let as_lines = |n: u32| {
        if n == WHEEL_PAGESCROLL {
            DEFAULT_LINES
        } else {
            n as f64
        }
    };
    (as_lines(lines), as_lines(chars))
}

fn button_input(b: Button, up: bool) -> INPUT {
    let (flags, data) = match (b, up) {
        (Button::Left, false) => (MOUSEEVENTF_LEFTDOWN.0, 0),
        (Button::Left, true) => (MOUSEEVENTF_LEFTUP.0, 0),
        (Button::Right, false) => (MOUSEEVENTF_RIGHTDOWN.0, 0),
        (Button::Right, true) => (MOUSEEVENTF_RIGHTUP.0, 0),
        (Button::Middle, false) => (MOUSEEVENTF_MIDDLEDOWN.0, 0),
        (Button::Middle, true) => (MOUSEEVENTF_MIDDLEUP.0, 0),
        (Button::X1, false) => (MOUSEEVENTF_XDOWN.0, XBUTTON1 as i32),
        (Button::X1, true) => (MOUSEEVENTF_XUP.0, XBUTTON1 as i32),
        (Button::X2, false) => (MOUSEEVENTF_XDOWN.0, XBUTTON2 as i32),
        (Button::X2, true) => (MOUSEEVENTF_XUP.0, XBUTTON2 as i32),
    };
    mouse_input(0, 0, flags, data)
}

impl InputSink for SendInputSink {
    fn inject(&mut self, events: &[InputEvent]) -> Result<(), InputError> {
        let mut inputs = Vec::with_capacity(events.len() + 1);
        let mut result = Ok(());
        for &ev in events {
            self.held.observe(ev);
            if let InputEvent::Text(_) = ev {
                // What came before it first, then the character, paced.
                result = result.and(self.send(std::mem::take(&mut inputs)));
                let mut ch = Vec::with_capacity(4);
                self.push_inputs(ev, &mut ch);
                if let Some(ch) = self.typist.queue(ch, true) {
                    result = result.and(submit(&ch));
                }
            } else {
                self.push_inputs(ev, &mut inputs);
            }
        }
        result.and(self.send(inputs))
    }

    fn release_all(&mut self) -> Result<(), InputError> {
        // Typing that has not gone out yet stops here.
        self.typist.cancel();
        self.scroll.clear();
        let releases = self.held.drain_release_events();
        if releases.is_empty() {
            return Ok(());
        }
        tracing::info!(count = releases.len(), "releasing held input");
        let mut inputs = Vec::with_capacity(releases.len());
        for ev in releases {
            self.push_inputs(ev, &mut inputs);
        }
        submit(&inputs)
    }

    fn last_sent(&self) -> Option<Instant> {
        *self.typist.sent.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `SendInput` keys never repeat: the keyboard driver makes repeats,
    /// and injected keys do not pass through it.
    fn key_repeat(&self) -> Option<RepeatRate> {
        Some(self.repeat)
    }
}

/// This session's keyboard settings: the defaults for the SYSTEM account a
/// service runs as, the user's own for a Helio Host run in their session.
fn keyboard_repeat() -> RepeatRate {
    let (mut delay, mut speed) = (1u32, 31u32);
    // SAFETY: each call writes one u32 through a pointer to a live local.
    unsafe {
        let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
        let _ = SystemParametersInfoW(
            SPI_GETKEYBOARDDELAY,
            0,
            Some(&mut delay as *mut u32 as *mut _),
            none,
        );
        let _ = SystemParametersInfoW(
            SPI_GETKEYBOARDSPEED,
            0,
            Some(&mut speed as *mut u32 as *mut _),
            none,
        );
    }
    RepeatRate::from_windows(delay, speed)
}

/// Attach this thread to whichever desktop currently receives input. Returns
/// whether it succeeded.
pub fn sync_thread_desktop() -> bool {
    use windows::Win32::Foundation::GENERIC_ALL;
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, OpenInputDesktop, SetThreadDesktop, DESKTOP_ACCESS_FLAGS,
        DF_ALLOWOTHERACCOUNTHOOK,
    };
    unsafe {
        match OpenInputDesktop(
            DF_ALLOWOTHERACCOUNTHOOK,
            false,
            DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0),
        ) {
            Ok(desk) => {
                let ok = SetThreadDesktop(desk).is_ok();
                let _ = CloseDesktop(desk);
                ok
            }
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typist_cancel_wakes_immediately_when_pending_reaches_zero() {
        let typist = Typist::spawn();
        // Empty input batches go through the worker without calling SendInput.
        for _ in 0..8 {
            assert!(typist.queue(Vec::new(), true).is_none());
        }
        let started = Instant::now();
        typist.cancel();
        assert!(!typist.busy());
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "typist cancel took {:?}",
            started.elapsed()
        );
    }
}
