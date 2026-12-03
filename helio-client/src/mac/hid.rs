//! A controller's Home (Xbox, PS) button, read from its raw HID reports.
//!
//! macOS 26 keeps the Home button from apps: its Games overlay opens and the
//! GameController framework never reports the press, whatever an app asks
//! (`preferredSystemGestureState`). The HID reports still carry it, and
//! Moonlight gets it that way, through SDL. This watches every game pad's
//! reports on a thread of its own and says whether a Home button is down.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use parking_lot::{Condvar, Mutex};

type IOHIDManagerRef = *mut c_void;
type IOHIDValueRef = *mut c_void;
type IOHIDElementRef = *mut c_void;
type CFRunLoopRef = *mut c_void;
type CFRunLoopObserverRef = *mut c_void;
type CFRunLoopObserverCallBack = extern "C" fn(CFRunLoopObserverRef, usize, *mut c_void);

const K_CF_RUN_LOOP_ENTRY: usize = 1 << 0;

#[repr(C)]
struct CFRunLoopObserverContext {
    version: isize,
    info: *mut c_void,
    retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<extern "C" fn(*const c_void)>,
    copy_description: Option<extern "C" fn(*const c_void) -> *const c_void>,
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOHIDManagerCreate(allocator: *const c_void, options: u32) -> IOHIDManagerRef;
    fn IOHIDManagerSetDeviceMatching(manager: IOHIDManagerRef, matching: *const c_void);
    fn IOHIDManagerRegisterInputValueCallback(
        manager: IOHIDManagerRef,
        callback: extern "C" fn(*mut c_void, i32, *mut c_void, IOHIDValueRef),
        context: *mut c_void,
    );
    fn IOHIDManagerScheduleWithRunLoop(
        manager: IOHIDManagerRef,
        run_loop: CFRunLoopRef,
        mode: *const c_void,
    );
    fn IOHIDManagerOpen(manager: IOHIDManagerRef, options: u32) -> i32;
    fn IOHIDManagerClose(manager: IOHIDManagerRef, options: u32) -> i32;
    fn IOHIDValueGetElement(value: IOHIDValueRef) -> IOHIDElementRef;
    fn IOHIDValueGetIntegerValue(value: IOHIDValueRef) -> isize;
    fn IOHIDElementGetUsagePage(element: IOHIDElementRef) -> u32;
    fn IOHIDElementGetUsage(element: IOHIDElementRef) -> u32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopRun();
    fn CFRunLoopStop(run_loop: CFRunLoopRef);
    fn CFRunLoopObserverCreate(
        allocator: *const c_void,
        activities: usize,
        repeats: u8,
        order: isize,
        callout: CFRunLoopObserverCallBack,
        context: *mut CFRunLoopObserverContext,
    ) -> CFRunLoopObserverRef;
    fn CFRunLoopAddObserver(rl: CFRunLoopRef, observer: CFRunLoopObserverRef, mode: *const c_void);
    fn CFRunLoopRemoveObserver(
        rl: CFRunLoopRef,
        observer: CFRunLoopObserverRef,
        mode: *const c_void,
    );
    fn CFRelease(cf: *const c_void);
    static kCFRunLoopDefaultMode: *const c_void;
}

/// Consumer page, AC Home: Xbox controllers over Bluetooth; Generic
/// Desktop, System Main Menu: some others.
const HOME: [(u32, u32); 2] = [(0x0C, 0x223), (0x01, 0x85)];
/// Pages and usages the GameController framework already reports (sticks,
/// triggers, hat, numbered buttons): not logged.
fn known(page: u32, usage: u32) -> bool {
    page == 0x09
        || (page == 0x01 && (0x30..=0x39).contains(&usage))
        || (page == 0x02 && matches!(usage, 0xC4 | 0xC5))
}

#[derive(Default)]
struct HidState {
    /// `CFRunLoopRef` as `usize`, published once `CFRunLoopRun` has entered so
    /// `CFRunLoopStop` can never race ahead of it.
    run_loop: Option<usize>,
    stop: bool,
    done: bool,
}

pub struct HomeButtons {
    pressed: Arc<AtomicBool>,
    state: Arc<(Mutex<HidState>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl HomeButtons {
    pub fn start() -> HomeButtons {
        let pressed = Arc::new(AtomicBool::new(false));
        let state = Arc::new((Mutex::new(HidState::default()), Condvar::new()));
        let thread = {
            let (pressed, state) = (pressed.clone(), state.clone());
            std::thread::Builder::new()
                .name("helio-hid".into())
                .spawn(move || watch(pressed, state))
                .ok()
        };
        if thread.is_none() {
            state.0.lock().done = true;
        }
        HomeButtons {
            pressed,
            state,
            thread,
        }
    }

    /// A game pad's Home button is down.
    pub fn pressed(&self) -> bool {
        self.pressed.load(Ordering::Relaxed)
    }
}

impl Drop for HomeButtons {
    fn drop(&mut self) {
        {
            let mut s = self.state.0.lock();
            s.stop = true;
            let deadline = Instant::now() + Duration::from_millis(500);
            while s.run_loop.is_none() && !s.done {
                if self.state.1.wait_until(&mut s, deadline).timed_out() {
                    break;
                }
            }
            if let Some(rl) = s.run_loop.take() {
                // SAFETY: `rl` was published inside `CFRunLoopRun` and the
                // watcher thread cannot exit until it acquires `self.state.0`.
                unsafe { CFRunLoopStop(rl as CFRunLoopRef) };
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

extern "C" fn on_run_loop_entry(
    _observer: CFRunLoopObserverRef,
    _activity: usize,
    info: *mut c_void,
) {
    // SAFETY: `info` is `Arc::as_ptr(&state)` from `watch`, kept alive for the
    // entire duration of `CFRunLoopRun`.
    let state = unsafe { &*(info as *const (Mutex<HidState>, Condvar)) };
    let rl = unsafe { CFRunLoopGetCurrent() };
    let mut s = state.0.lock();
    if s.stop {
        // SAFETY: `rl` is the currently running loop on this thread.
        unsafe { CFRunLoopStop(rl) };
    } else {
        s.run_loop = Some(rl as usize);
    }
    state.1.notify_all();
}

extern "C" fn on_value(
    context: *mut c_void,
    _result: i32,
    _sender: *mut c_void,
    value: IOHIDValueRef,
) {
    let pressed = unsafe { &*(context as *const AtomicBool) };
    let (page, usage, v) = unsafe {
        let element = IOHIDValueGetElement(value);
        (
            IOHIDElementGetUsagePage(element),
            IOHIDElementGetUsage(element),
            IOHIDValueGetIntegerValue(value),
        )
    };
    if HOME.contains(&(page, usage)) {
        pressed.store(v != 0, Ordering::Relaxed);
        tracing::debug!(page, usage, value = v, "controller Home button");
    } else if !known(page, usage) {
        tracing::trace!(page, usage, value = v, "controller HID input");
    }
}

fn mark_done(state: &(Mutex<HidState>, Condvar)) {
    let mut s = state.0.lock();
    s.run_loop = None;
    s.done = true;
    state.1.notify_all();
}

fn watch(pressed: Arc<AtomicBool>, state: Arc<(Mutex<HidState>, Condvar)>) {
    unsafe {
        let manager = IOHIDManagerCreate(std::ptr::null(), 0);
        if manager.is_null() {
            mark_done(&state);
            return;
        }
        // Game pads: Generic Desktop, Game Pad.
        let keys = [
            CFString::from_static_str("DeviceUsagePage"),
            CFString::from_static_str("DeviceUsage"),
        ];
        let values: [CFRetained<CFNumber>; 2] = [CFNumber::new_i32(0x01), CFNumber::new_i32(0x05)];
        let keys: [&CFString; 2] = [&keys[0], &keys[1]];
        let values: [&CFType; 2] = [values[0].as_ref(), values[1].as_ref()];
        let matching = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
        IOHIDManagerSetDeviceMatching(
            manager,
            &*matching as *const CFDictionary<CFString, CFType> as *const c_void,
        );
        IOHIDManagerRegisterInputValueCallback(
            manager,
            on_value,
            Arc::as_ptr(&pressed) as *mut c_void,
        );
        let rl = CFRunLoopGetCurrent();
        IOHIDManagerScheduleWithRunLoop(manager, rl, kCFRunLoopDefaultMode);
        let rc = IOHIDManagerOpen(manager, 0);
        if rc != 0 {
            tracing::warn!(
                error = format!("{rc:#x}"),
                "cannot read controllers' HID reports; the Home button stays with macOS"
            );
            CFRelease(manager);
            mark_done(&state);
            return;
        }
        if state.0.lock().stop {
            IOHIDManagerClose(manager, 0);
            CFRelease(manager);
            mark_done(&state);
            return;
        }
        let mut ctx = CFRunLoopObserverContext {
            version: 0,
            info: Arc::as_ptr(&state) as *mut c_void,
            retain: None,
            release: None,
            copy_description: None,
        };
        let observer = CFRunLoopObserverCreate(
            std::ptr::null(),
            K_CF_RUN_LOOP_ENTRY,
            0,
            0,
            on_run_loop_entry,
            &mut ctx,
        );
        if !observer.is_null() {
            CFRunLoopAddObserver(rl, observer, kCFRunLoopDefaultMode);
            CFRunLoopRun();
            CFRunLoopRemoveObserver(rl, observer, kCFRunLoopDefaultMode);
            CFRelease(observer);
        } else {
            let mut s = state.0.lock();
            if !s.stop {
                s.run_loop = Some(rl as usize);
                state.1.notify_all();
                drop(s);
                CFRunLoopRun();
            }
        }
        IOHIDManagerClose(manager, 0);
        CFRelease(manager);
        mark_done(&state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_buttons_drop_completes_promptly() {
        // Immediate drop (tests stopping before or during CFRunLoopRun entry)
        // and drop after the run loop has settled.
        for delay in [0u64, 0, 0, 30] {
            let buttons = HomeButtons::start();
            if delay > 0 {
                std::thread::sleep(Duration::from_millis(delay));
            }
            let started = Instant::now();
            drop(buttons);
            assert!(
                started.elapsed() < Duration::from_millis(500),
                "HomeButtons::drop took {:?} after {delay} ms",
                started.elapsed()
            );
        }
    }
}
