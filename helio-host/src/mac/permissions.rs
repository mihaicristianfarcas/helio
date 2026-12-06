//! What a Mac host needs macOS to allow: Screen Recording, to capture at all,
//! and Accessibility, for the client's keyboard and mouse to act. Both are
//! granted per app in System Settings > Privacy & Security, to the host's
//! helper app (Helio Host, run from its copy outside Helio.app:
//! `hosting/mac.rs` says why), or, run from a terminal, to the terminal. Sound in surround (a Core Audio
//! tap, see `sound`) needs System Audio Recording besides, asked for the
//! first time a client wants surround.
//!
//! Checked at start. As the helper app, missing ones are asked for with
//! macOS's own prompts; from a terminal, only reported (the prompt would be
//! for the terminal, which is the user's to decide). `HELIO_HOST_NO_PROMPTS` has
//! the helper only report them too (tests run it while someone works at the
//! Mac).
//!
//! A grant made while the host runs does not reach what the host asks
//! itself, for either permission:
//!
//! - Screen Recording: macOS answers a process what it answered when the
//!   process first asked (on macOS 26.5, a host started before the grant
//!   still read "not allowed" minutes after it, and one started after it
//!   read "allowed"), and capture has the process's grant too: the host
//!   restarts to have a new one, or to be without one taken away.
//! - Accessibility: `AXIsProcessTrusted` keeps its first answer until the
//!   distributed notification `com.apple.accessibility.api` reaches the
//!   process, and those arrive only through the main thread's run loop,
//!   which the host's main thread (in `Host::serve`) never runs. (macOS
//!   27.2, traced in a test program under lldb: HIServices observes that
//!   notification to forget its answer, and neither its observer nor one of
//!   our own heard it from another thread's run loop.) No restart is needed
//!   for input to act (docs/platforms/macos.md), only for the host to know.
//!
//! So the host asks a process of its own started now, `helio-host grants`
//! ([`follow_grant`]), which no earlier answer binds, keeps what it says
//! ([`grants`]: the session's input check and the API read it, never
//! `AXIsProcessTrusted`), and restarts when its Screen Recording is not the
//! host's ([`restart_for`]).
//! macOS judges a process by the app responsible for it, which for a child
//! of the host is the host (launchd starts it as its own), never Helio's
//! window that asked: a check run by the window would be the window's
//! grant.
//!
//! It asks when macOS says a permission changed: tccd posts the Darwin
//! notification `com.apple.tcc.access.changed` on every change to any
//! app's permissions (macOS 27.2: seen for Screen Recording and
//! Accessibility both), which a thread waits for without a run loop
//! ([`follow`]). It also asks when Helio's window comes back to the front
//! with Screen Recording missing, and when it refuses a session for want of
//! it. The API answers whoever waits on the grants as they change
//! ([`subscribe`]), so Helio's rows follow the switches in System Settings
//! with nothing asked on a timer.

use std::ffi::{c_char, c_int, CStr};
use std::sync::OnceLock;

use objc2_core_foundation::{CFBoolean, CFDictionary, CFString, CFType};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::restart::When;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrustedWithOptions(options: *const std::ffi::c_void) -> bool;
}

extern "C" {
    /// libnotify (`notify.h`, in libSystem): each post of `name` writes the
    /// registration's token, 4 bytes, to `notify_fd`. Returns 0 when done.
    fn notify_register_file_descriptor(
        name: *const c_char,
        notify_fd: *mut c_int,
        flags: c_int,
        out_token: *mut c_int,
    ) -> u32;
}

/// What tccd posts on every change to any app's permissions (see the
/// module's doc).
const TCC_CHANGED: &CStr = c"com.apple.tcc.access.changed";

/// What macOS lets this host do, as the host knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grants {
    /// Screen Recording, as this process has it.
    pub screen: bool,
    /// Accessibility, as macOS answered last.
    pub accessibility: bool,
}

/// Whether macOS lets this process capture the screen.
pub fn screen_capture_allowed() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// The grants the host keeps, with a wakeup for each change.
fn kept() -> &'static watch::Sender<Grants> {
    static KEPT: OnceLock<watch::Sender<Grants>> = OnceLock::new();
    KEPT.get_or_init(|| {
        watch::channel(Grants {
            screen: screen_capture_allowed(),
            accessibility: helio_input::macos::trusted(),
        })
        .0
    })
}

/// What macOS lets this host do, as last asked (see the module's doc).
pub fn grants() -> Grants {
    *kept().borrow()
}

/// The grants, and a wakeup each time they change.
pub fn subscribe() -> watch::Receiver<Grants> {
    kept().subscribe()
}

/// Keep what macOS answered, and wake whoever waits on it if it changed.
fn remember(now: Grants) {
    kept().send_if_modified(|kept| {
        if *kept == now {
            return false;
        }
        if kept.accessibility != now.accessibility {
            tracing::info!(
                granted = now.accessibility,
                "Accessibility permission changed"
            );
        }
        *kept = now;
        true
    });
}

/// The grants as `helio-host grants` says them, and as the host reads them.
fn say(g: Grants) -> String {
    serde_json::to_string(&g).expect("two booleans serialize")
}

fn read(said: &[u8]) -> Option<Grants> {
    serde_json::from_slice(said).ok()
}

/// `helio-host grants`: what macOS lets a host started now do, as JSON, for
/// the host that started it ([`follow_grant`]).
pub fn print_grants() -> std::process::ExitCode {
    println!(
        "{}",
        say(Grants {
            screen: screen_capture_allowed(),
            accessibility: helio_input::macos::trusted(),
        })
    );
    std::process::ExitCode::SUCCESS
}

/// What macOS lets a host started now do: `helio-host grants`, run as this
/// host's child. None when it could not be asked.
fn asked_now() -> Option<Grants> {
    let program = std::env::current_exe().ok()?;
    let out = std::process::Command::new(program)
        .arg("grants")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    read(&out.stdout)
}

/// Ask macOS again what it allows the host (see the module's doc), and keep
/// the answer. Screen Recording allowed or turned off since this host
/// asked, the host restarts for it, through `restart` (the host's
/// `request_restart`). Returns when, if it does.
pub fn follow_grant(restart: impl FnOnce(&str) -> When) -> Option<When> {
    let Some(now) = asked_now() else {
        tracing::warn!("could not ask what macOS allows the host now");
        return None;
    };
    let had = screen_capture_allowed();
    remember(Grants {
        screen: had,
        accessibility: now.accessibility,
    });
    restart_for(had, now.screen).map(restart)
}

/// Why the host restarts, if it does: Screen Recording as this process has
/// it (`had`) is not what macOS answers a process started now (`now`).
fn restart_for(had: bool, now: bool) -> Option<&'static str> {
    match (had, now) {
        (false, true) => Some("Screen Recording was allowed"),
        (true, false) => Some("Screen Recording was turned off"),
        _ => None,
    }
}

/// Ask again each time macOS changes a permission (see the module's doc),
/// on a thread of its own that sleeps until tccd says so. Without the
/// notification, the host still asks when Helio's window comes forward.
pub fn follow(restart: impl Fn(&str) -> When + Send + 'static) {
    let (mut fd, mut token): (c_int, c_int) = (-1, 0);
    // SAFETY: a NUL-terminated name and two out-parameters that live for
    // the call.
    let status =
        unsafe { notify_register_file_descriptor(TCC_CHANGED.as_ptr(), &mut fd, 0, &mut token) };
    if status != 0 {
        tracing::warn!(
            status,
            "cannot follow macOS's permission changes; the host asks again when Helio's \
                window comes forward"
        );
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("grants".into())
        .spawn(move || {
            // A change posts more than once: one read takes what is queued.
            let mut posts = [0u8; 64];
            loop {
                // SAFETY: reads into a local buffer, at most its length.
                let n = unsafe { libc::read(fd, posts.as_mut_ptr().cast(), posts.len()) };
                if n < 0 {
                    let e = std::io::Error::last_os_error();
                    if e.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    tracing::warn!(error = %e, "stopped following macOS's permission changes");
                    return;
                }
                if n == 0 {
                    return;
                }
                tracing::debug!("macOS changed a permission: asking what it allows the host");
                follow_grant(&restart);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "cannot follow macOS's permission changes");
    }
}

fn bundled() -> bool {
    std::env::current_exe().is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"))
}

pub fn check() {
    let bundled = bundled() && std::env::var_os("HELIO_HOST_NO_PROMPTS").is_none();
    let screen = screen_capture_allowed();
    if screen {
        tracing::info!("Screen Recording permission: granted");
    } else {
        if bundled {
            unsafe { CGRequestScreenCaptureAccess() };
        }
        tracing::warn!(
            "no Screen Recording permission: sessions cannot capture this Mac \
                (System Settings > Privacy & Security > Screen & System Audio Recording)"
        );
    }
    let trusted = if bundled {
        let key = CFString::from_static_str("AXTrustedCheckOptionPrompt");
        let yes: &CFType = CFBoolean::new(true);
        let options = CFDictionary::<CFString, CFType>::from_slices(&[&*key], &[yes]);
        unsafe {
            AXIsProcessTrustedWithOptions(
                &*options as *const CFDictionary<CFString, CFType> as *const std::ffi::c_void,
            )
        }
    } else {
        helio_input::macos::trusted()
    };
    if trusted {
        tracing::info!("Accessibility permission: granted");
    } else {
        tracing::warn!(
            "no Accessibility permission: the client's keyboard and mouse will be ignored \
                (System Settings > Privacy & Security > Accessibility)"
        );
    }
    remember(Grants {
        screen,
        accessibility: trusted,
    });
}

/// What the person said to letting Helio Host record the system's sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    Granted,
    Denied,
    NotAsked,
}

/// `TCCAccessPreflight` and `TCCAccessRequest`, from the private TCC
/// framework: macOS has no public way to ask about System Audio Recording
/// before making a tap (which records silence without it). Looked up at
/// run time, so a macOS without them only loses the question.
fn tcc() -> Option<&'static (usize, usize)> {
    static TCC: std::sync::OnceLock<Option<(usize, usize)>> = std::sync::OnceLock::new();
    TCC.get_or_init(|| {
        // SAFETY: dlopen and dlsym with NUL-terminated names; the handle
        // stays open for the process.
        unsafe {
            let lib = libc::dlopen(
                c"/System/Library/PrivateFrameworks/TCC.framework/Versions/A/TCC".as_ptr(),
                libc::RTLD_NOW,
            );
            if lib.is_null() {
                return None;
            }
            let preflight = libc::dlsym(lib, c"TCCAccessPreflight".as_ptr());
            let request = libc::dlsym(lib, c"TCCAccessRequest".as_ptr());
            (!preflight.is_null() && !request.is_null())
                .then_some((preflight as usize, request as usize))
        }
    })
    .as_ref()
}

const AUDIO_CAPTURE: &str = "kTCCServiceAudioCapture";

/// Whether macOS lets this process record the system's sound.
pub fn audio_capture() -> Consent {
    let Some(&(preflight, _)) = tcc() else {
        // Not knowable: let the tap try.
        return Consent::Granted;
    };
    let service = CFString::from_static_str(AUDIO_CAPTURE);
    // SAFETY: TCCAccessPreflight(CFStringRef, CFDictionaryRef) -> int, found
    // above; the string lives for the call.
    let answer = unsafe {
        let f: extern "C" fn(*const CFString, *const std::ffi::c_void) -> i32 =
            std::mem::transmute(preflight);
        f(&*service, std::ptr::null())
    };
    match answer {
        0 => Consent::Granted,
        1 => Consent::Denied,
        _ => Consent::NotAsked,
    }
}

/// Ask for System Audio Recording with macOS's own prompt: as the helper
/// app only, as `check` asks for the others. The answer is for the next
/// session.
pub fn ask_audio_capture() {
    let bundled = bundled() && std::env::var_os("HELIO_HOST_NO_PROMPTS").is_none();
    let Some(&(_, request)) = tcc().filter(|_| bundled) else {
        tracing::warn!(
            "sound in surround needs the System Audio Recording permission (System Settings > \
                Privacy & Security > Screen & System Audio Recording)"
        );
        return;
    };
    let service = CFString::from_static_str(AUDIO_CAPTURE);
    let answered = block2::RcBlock::new(|granted: u8| {
        tracing::info!(granted = granted != 0, "System Audio Recording answered");
    });
    // SAFETY: TCCAccessRequest(CFStringRef, CFDictionaryRef, void (^)(Boolean)),
    // found above; it copies the block and the string lives for the call.
    unsafe {
        let f: extern "C" fn(*const CFString, *const std::ffi::c_void, *mut std::ffi::c_void) =
            std::mem::transmute(request);
        f(
            &*service,
            std::ptr::null(),
            block2::RcBlock::as_ptr(&answered).cast(),
        );
    }
    tracing::info!("asked for System Audio Recording, for sound in surround");
}

/// Whether this Mac runs macOS `major` or later (`kern.osproductversion`).
pub fn macos_at_least(major: u32) -> bool {
    let mut buf = [0u8; 32];
    let mut len = buf.len();
    // SAFETY: sysctlbyname writes at most `len` bytes into `buf`, a live local.
    let ok = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            buf.as_mut_ptr() as *mut libc::c_void,
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } == 0;
    ok && std::str::from_utf8(&buf[..len.min(buf.len())])
        .ok()
        .and_then(|v| {
            v.trim_end_matches('\0')
                .split('.')
                .next()?
                .parse::<u32>()
                .ok()
        })
        .is_some_and(|v| v >= major)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_child_says_is_what_the_host_reads() {
        for screen in [false, true] {
            for accessibility in [false, true] {
                let g = Grants {
                    screen,
                    accessibility,
                };
                // As `print_grants` prints it: a line.
                assert_eq!(read(format!("{}\n", say(g)).as_bytes()), Some(g));
            }
        }
    }

    #[test]
    fn a_child_that_says_nothing_or_half_is_no_answer() {
        assert_eq!(read(b""), None);
        assert_eq!(read(br#"{"screen":true}"#), None);
    }

    #[test]
    fn the_host_restarts_only_when_screen_recording_changed_since_it_asked() {
        assert_eq!(
            restart_for(false, true),
            Some("Screen Recording was allowed")
        );
        assert_eq!(
            restart_for(true, false),
            Some("Screen Recording was turned off")
        );
        assert_eq!(restart_for(true, true), None);
        assert_eq!(restart_for(false, false), None);
    }

    #[test]
    fn only_a_change_wakes_whoever_waits() {
        let mut waiting = subscribe();
        let before = *waiting.borrow_and_update();
        remember(before);
        assert!(!waiting.has_changed().unwrap());
        let changed = Grants {
            accessibility: !before.accessibility,
            ..before
        };
        remember(changed);
        assert!(waiting.has_changed().unwrap());
        assert_eq!(grants(), changed);
        remember(before);
    }
}
