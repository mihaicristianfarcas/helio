# Helio against Moonlight + Sunshine/Apollo

Helio set out to replace a Moonlight + Apollo setup feature for feature,
and measures itself against Moonlight with both hosts: Sunshine, whose
streaming (capture, encoding, pacing, input) Apollo shares, and Apollo, the
Sunshine fork that adds a virtual display at the client's mode, client
permissions, clipboard sync and commands when a client connects. Where the
two behave differently, Helio follows Sunshine's current source:
Sunshine keeps improving, and Apollo has not moved in a long while. This is
the checklist, compared against Moonlight on a 14" MacBook Pro (3024x1890,
120 fps, 100 Mbit/s, V-Sync and frame pacing on, 7.1 audio, connection
warnings, gamepad mouse, keep awake, mute on focus loss) and, on a Windows
11 PC with an RTX 3070 Ti, Apollo (defaults, apps Desktop and Steam Big
Picture), whose video path is Sunshine's. Sunshine's and Apollo's own
source were read for what each does. Numbers are in
[benchmarks.md](benchmarks.md).

Status: **done** (built and verified), **built** (built, not yet run where
it applies), **no** (not built, with the reason), **n/a** (does not apply).

## Connecting

| Moonlight + Sunshine/Apollo | Helio + Helio Host | Status |
|---|---|---|
| Hosts found on the LAN (mDNS) | Same; every address a host announces is kept, LAN first, VPN overlays (such as Tailscale) last | done |
| PIN pairing, the PIN entered in Sunshine's web UI from any browser on the network | PIN shown in Helio, entered in the host's Helio (This computer), or with `helio host pair PIN` on the host; a host nobody sits at takes it through another paired device's stream, or over SSH ([usage.md](usage.md#pairing-a-host-you-cannot-sit-at)); hybrid post-quantum (SPAKE2 + ML-KEM-768) | done |
| Add a host by address | Same | done |
| Encryption (AES-GCM, pairing certificates) | WireGuard tunnel with ML-KEM (post-quantum) | done |
| Reaching the host from outside (UPnP when on, port forwarding, a VPN) | Built in: sealed rendezvous records and hole punching, no port forwarding ([networking.md](networking.md)); from a phone hotspot, no loss, 40 ms round trip. UPnP / NAT-PMP port mapping too, on by default (Sunshine's is off) | done |
| Wake-on-LAN | Helio Host announces its adapters; Helio's Wake (or a click on an offline host), `helio wake NAME`. The test host answered 6 s after the packets and streamed its lock screen 1 s later (see [usage.md](usage.md#wake-on-lan) for what the host's BIOS and adapter need) | done |

## Video

| Moonlight + Sunshine/Apollo | Helio + Helio Host | Status |
|---|---|---|
| 1920x1080, 2560x1440 and 3840x2160 at 60 and 120 fps | Same modes. Matches or beats Moonlight on click latency (interleaved at equal wire; [click to frame](benchmarks.md#click-to-frame-recorded)), uses 35–44% less client CPU and less than half the client RAM ([load](benchmarks.md#load)); unrecorded, Helio and Moonlight + Sunshine both deliver ~100% of frames at 1440p120 while Apollo's default multi-monitor layout drops to 88–91.5% ([frames shown](benchmarks.md#frames-shown)) | done |
| The client display's exact refresh (`clientRefreshRateX100`, 59.94 Hz), the host capturing at it | Same, in millihertz from negotiation to the capture cadence and the encoder; a Windows host's virtual display refreshes at a multiple of it reaching 120 Hz, Apollo's `double_refreshrate` (off by default there), measured in a game at 60 fps ([platforms/windows.md](platforms/windows.md)) | done (no 59.94 Hz display here) |
| HEVC, H.264 | Same | done |
| AV1 | Helio Host encodes it with NVENC on GPUs that have it (not the RTX 3070 Ti); Helio decodes it in hardware on a Mac with an AV1 decoder (M3 and later; its Video codec setting offers AV1 there), and with FFmpeg on Windows and Linux (`--codec av1`, untested) | done on a Mac (decoder tested on an M4 Pro); n/a on an RTX 3070 Ti host |
| HDR (HEVC Main10, BT.2020, PQ) | Same: Helio on a Mac with an HDR display draws it in a BT.2100 PQ layer with the host's metadata; a Windows host switches its virtual display to HDR and converts the FP16 desktop to PQ; a Mac host (macOS 15+) makes an HDR virtual display and captures it in HDR10, which neither Sunshine's nor Apollo's macOS host does | done: Mac to Mac, Windows to Mac (116-120 of 118-120 fps shown at 3024x1890, no loss) |
| YUV 4:4:4 | Same: NVENC (Windows), NVENC or x264 (Linux); Helio decodes it on Apple silicon and Linux. Not with HDR on Windows (NVENC takes 10-bit 4:4:4 only from CUDA; Sunshine uses CUDA there) | done: Windows to Mac (117-119 fps decoded), Linux to Linux |
| NVENC: P1, ultra-low latency, single-frame VBV, quarter-resolution two pass, reference invalidation | Same | done |
| NVENC split-frame encoding on GPUs with two encoders | The driver decides, Sunshine's default | done (one encoder here) |
| The NVIDIA driver set for streaming (full power for the host, OpenGL/Vulkan through DXGI) | Same, put back when Helio Host stops | done |
| V-Sync, frame pacing | Moonlight's pacer: display-link tick, oldest queued frame. With pacing on in both clients, Helio's click to frame matches Apollo's and is 2.6–3.4 ms longer than Sunshine's ([under other conditions](benchmarks.md#under-other-conditions)) | done |
| Loss recovery (reference invalidation) | Same, plus adaptive FEC that learns the link's own loss (Sunshine sends a fixed 20%): with 5% of packets lost, Helio still shows 96.1% of the host's frames at 2560x1440 at 120 fps (Moonlight stays at its recorded baseline of 84–85%; [bad links](benchmarks.md#bad-links)) | done |
| Automatic bitrate | Adapts to congestion, not to random loss: over a 40 s read where the link narrows from 60 to 20 Mbit/s for 20 s, Helio Host averages 24.2 Mbit/s and the client freezes 17 times a minute, against Apollo's 42.0 Mbit/s and 55 freezes and Sunshine's 44.1 Mbit/s and 33 ([bad links](benchmarks.md#bad-links)) | done |
| Statistics overlay (Ctrl-Alt-Shift-S) | Same, plus host capture to glass | done |
| Connection warnings | Same thresholds in spirit; no false warning at start | done (seen rendering) |
| Full screen / window (Ctrl-Alt-Shift-X) | Same | done |
| Session start | About 1.1 s to the first video (1.02–1.23 s over three starts with nothing kept), and 0.42 s for a client back within 60 s, when Helio Host has kept its virtual display; Apollo 2.8–3.0 s and Sunshine 4.2–4.5 s either way (medians, 2560x1440 at 120 fps; [starting a stream](benchmarks.md#starting-a-stream)) | done |
| A still desktop re-encoded so it sharpens | At a fifth of the frame rate (Sunshine: half): Helio needs no steady stream of frames | done |

## Audio

| Moonlight + Sunshine/Apollo | Helio + Helio Host | Status |
|---|---|---|
| Stereo, 5.1, 7.1 | Same, Opus multistream in Moonlight's channel order; a Mac host from a Core Audio tap of a surround output, as Sunshine's from BlackHole | done (Mac host: through BlackHole 16ch) |
| Sound only on the client (host muted) | Virtual sink for the session, default device restored after | done |
| Mute when Moonlight is in the background | Same | done |

## Input

| Moonlight + Sunshine/Apollo | Helio + Helio Host | Status |
|---|---|---|
| Keyboard and mouse capture, Ctrl-Alt-Shift-Z | Same | done |
| A held key repeats (Sunshine repeats on the host, 500 ms then 24.9 a second) | Same, at the delay and rate of the keyboard in front of you (sent with the session) | done: on a Windows host, "a" held 2 s typed 55 at a Mac's 250 ms delay and 33 ms interval |
| The host's pointer drawn into the picture | Same, on every host (Desktop Duplication's pointer drawn in on the GPU, ScreenCaptureKit's, XFixes'); on an HDR desktop at SDR white | done |
| Relative mouse by default; "Optimize mouse for remote desktop" sends positions | Relative by default; positions with the mode toggle | done |
| Mouse mode toggle (Ctrl-Alt-Shift-M) | Same | done |
| Swap mouse buttons, reverse scrolling | Same, Input settings (imported from Moonlight) | done |
| A trackpad scrolls in wheel notches; on macOS at most one an event (`mouse.cpp`) | A trackpad on a Mac client, or a Linux one under Wayland, scrolls by the distance it moved, which the host turns into its own scrolling at its scaling: a browser on a Windows host moves as far as the fingers did ([measured](benchmarks.md#trackpad-scrolling-2026-11-04)), on X11 or GNOME to within a notch ([measured](benchmarks.md#on-a-linux-host)), and on a Mac host as far ([measured](benchmarks.md#on-a-mac-host)). File Explorer moves only on whole notches, so in steps. A Windows client's touchpad, and a Linux one's under X11, go as wheel units. No real trackpad has run against a Mac or Linux host | done |
| Command as the Windows key (option) | Same; always Command on a Mac host | done |
| Paste the clipboard (Ctrl-Alt-Shift-V) | Same, Unicode, survives 10% burst loss | done |
| Clipboard sync (Apollo, with its Artemis client: text, when the client asks) | Both ways as you copy: text, images, files and folders; password managers' copies stay put on macOS and Windows, not on Linux ([usage.md](usage.md#sharing-the-clipboard)) | done, beyond Apollo's |
| Controllers, several, with rumble | Same (virtual Xbox 360 pads); rumble reaches the pad ~7 ms after the game sets it | done (Xbox Wireless Controller) |
| Controller's Xbox button | Reaches the host as Guide (read from the pad's HID reports, as Moonlight does); macOS 26 opens its Games overlay too, as with Moonlight | done |
| Controller as a mouse (hold Start) | Same | done |
| A client that only sends input, with no stream (Apollo) | Not built | no |
| PlayStation controllers as DualShock 4 / DualSense pads, with motion and touchpad | Not built: Xbox 360 pads only | no |
| Windows host input through a virtual HID driver (Sunshine's libvirtualhid) | `SendInput` and ViGEmBus, as Sunshine without its driver: the driver needs a paid, source-available licence, which a GPL-3.0 project cannot ship | n/a |

## Host

| Sunshine/Apollo | Helio Host | Status |
|---|---|---|
| Streams a physical display, changing its mode to the client's (Sunshine); a virtual display at the client's mode (Apollo, Windows only), its driver installed with it | A virtual display at the client's mode on Windows (SudoVDA, Apollo's driver, installed with hosting), macOS (`CGVirtualDisplay`) and Linux (mutter's on GNOME, KWin's on KDE), primary, the host's monitors off for the session (Sunshine's "deactivate other displays"; not on KDE); without one, the main display as it is, scaled (not its mode changed) | done |
| A virtual display identity for each client, so Windows remembers each one's settings (Apollo) | One identity for every client: a session that wants the other HDR state than the last waits 3.8 s while Windows switches it ([platforms/windows.md](platforms/windows.md)) | no |
| Apps: Desktop, Steam Big Picture (closed at the end) | Same | done |
| Apps of your own, with commands before and after; commands when a client connects or disconnects (Apollo) | Not built | no |
| Permissions per client (Apollo): which inputs, the clipboard each way, files, launching apps; the first client may do everything, a later one only watch | Same for every device, set in the host's Helio (This computer) or with `helio host permissions`: seeing the screen, keyboard, mouse, controllers, the clipboard each way, starting apps, plus taking over a running session and watching AI agents; the first device may do everything, later ones see only, with the choice offered at the PIN. Input the host may not take is dropped as it arrives, and taking away seeing ends a running stream, as in Apollo; Helio says what the host holds back. AI agents have the same, and may be allowed to act only while a person watches ([usage.md](usage.md#what-each-device-may-do)). No files beyond the clipboard's, no touch or pen (Helio has neither) | done (Linux host; Windows and Mac hosts type-checked) |
| Runs at boot, streams UAC prompts and the lock screen | Windows service; sessions also start while the host is locked (after sleep) | done |
| Windows asked for streaming: 0.5-1 ms timer, DWM by MMCSS, Wi-Fi in media-streaming mode, Mouse Keys without a mouse | Same (1 ms), undone when the session ends | done |
| A tray icon (Sunshine's `system_tray.cpp`): Open Sunshine, Donate, Restart, Quit; notifications for a pairing request and a stream started, paused or stopped | Helio's icon while hosting is on, in the menu bar, the notification area or a Linux panel's system tray (GNOME only with the AppIndicator extension): what the host is doing, Open Helio, a device asking to pair (also a notification), updates, Report a Bug, Quit Helio (the host keeps running); Open at login starts Helio as the icon only ([usage.md](usage.md#this-computer)) | done (on Linux, run with GNOME's AppIndicator extension only) |
| Web UI: pairing, clients, settings, logs, ending a session, from any browser on the network | Helio's This computer pages on the host do the same; there is no web UI, and the host's API answers that computer only, so nothing on the network can sign in to it | n/a |
| Settings that apply only after a restart: Sunshine's Apply restarts it at once | Helio Host restarts on its own, at once or when the stream that runs ends, for its name, ports and NVIDIA settings, devices changed with `helio host`, and Screen Recording allowed on a Mac; `helio host restart` ([usage.md](usage.md#this-computer)) | done |
| Host shutting down or restarting mid-stream | Helio says so at once | done |
| Host software restarting mid-stream | Helio resumes by itself (~10 s) | done |
| Streams with its monitor asleep, off or unplugged | Yes; sessions end in under 0.1 s with no monitor (6 of 6) | done |
| AMD (AMF) and Intel (QuickSync) encoders on Windows, software encoding | Software: Media Foundation's H.264 encoder where there is no NVENC (Sunshine uses libx264). AMF and QuickSync are not built (FFmpeg's VA-API, NVENC or x264 on Linux) | software only |
| Network priority on Wi-Fi (QoS) | Not possible on Helio Host's dual-stack socket | no |
| A macOS host: AVFoundation capture of a physical display, sound from a loopback device (BlackHole), gamepads through a licensed driver | ScreenCaptureKit of a virtual display at the client's size, HDR, 5.1/7.1 through a tap; no gamepads (Apple grants the virtual HID entitlement on request) | done: see [platforms/macos.md](platforms/macos.md) |
| Linux: KMS, wlroots and KWin capture, uinput keyboard, mouse and pads, Vulkan encoding | X11 (MIT-SHM) and the desktop portal (PipeWire), XTest and the portal's input; no pads | no (beyond X11 and the portal) |

## Beyond Moonlight + Sunshine/Apollo

- Clients and hosts on macOS, Windows and Linux, from one code base.
- Everything in one post-quantum tunnel (WireGuard with ML-KEM), paired
  with a hybrid post-quantum PIN exchange.
- Reaching the host from anywhere without port forwarding or a VPN.
- A virtual display at the client's exact mode on macOS hosts too, in HDR,
  and on Linux hosts (GNOME, KDE) (Apollo's is Windows only).
- Held keys repeat at the client keyboard's own pace.
- The clipboard shared both ways as you copy, images and files included
  (Apollo's: text, when the client asks).
- AI agents as clients of their own, held to the host's rules
  ([ai-agents.md](ai-agents.md)).

## Not built

PlayStation pads with motion and touchpad, apps of your own and commands
when a client connects, clients that only send input, a virtual display identity per client, AMD and Intel
encoders on a Windows host, and Linux capture and input beyond X11, the
portal and GNOME's and KDE's own interfaces. Phones, tablets and TVs are out of scope: Helio is for desktops.
