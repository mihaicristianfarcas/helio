# Linux

Helio and Helio Host both run on Linux, under X11 and Wayland. Linux support is the
youngest: it is developed and tested in a container (Ubuntu 24.04, Xvfb,
Mesa's software renderer), and verified on real hardware on Ubuntu 24.04.5
(GNOME 46 Wayland, Ryzen 7 5700X, NVIDIA RTX 3070 Ti; see
[Measured (real hardware)](#measured-real-hardware) and
[Not verified yet](#not-verified-yet) below).

## Helio, the client

The same app as on the other systems. Because winit allows one event loop
per process and the app's window has it, a stream runs in a second process
of the app (`helio-app --helio-stream`), which tells the app how it ended on a
line of its standard output. That process is `helio_client::linux`:

- **Window and input.** A winit window (X11 or Wayland). Keys go as
  scancodes through the shared keyboard handling (Moonlight's
  Ctrl+Alt+Shift chords); the pointer is captured by locking or confining
  the cursor. A wheel goes in notches. A touchpad goes as the distance it
  moved under Wayland, and as wheel units under X11, where winit gives
  XInput 2's smooth scrolling as parts of a line.
- **Decode.** FFmpeg, trying CUDA (NVDEC, on NVIDIA) first, then VA-API
  (Intel, AMD), else four slice threads in software. `HELIO_SOFTWARE_DECODE=1`
  skips hardware decode. A 4:4:4 stream (**YUV 4:4:4**, which a Linux client
  asks for when set) decodes in software where the hardware decoder does not
  take it. Trying CUDA before VA-API avoids Ubuntu 24.04's `nvidia-vaapi-driver`
  0.0.8, whose default EGL backend deadlocks in `nvSyncSurface` when FFmpeg
  transfers surfaces to system memory.
- **Present.** wgpu (Vulkan or GL), drawing the planes (NV12, I420 or I444)
  with the same colour maths as the Windows renderer.
- **Controllers.** gilrs (evdev), rumble included.
- **Sound.** cpal (ALSA; PipeWire and PulseAudio through it).
- **In the launcher.** `tools/linux/install-apps` (from a checkout) and the
  download's `install.sh` install Helio for the user with a desktop entry
  and an icon, named after the window's app id (`dev.mihaicristian.helio`), so
  the dock and the task switcher show it under its own icon, under Wayland
  and X11.
- **The window's buttons.** Under GNOME's Wayland session, where mutter
  draws no title bar for the app, Helio draws minimize, maximize and close
  itself and resizes from its edges; elsewhere the desktop's own title bar
  stays ([../ui.md](../ui.md#the-window)). A session this computer hosts
  leaves the window at the size it had before it.
- **The window's glass.** GPUI blurs behind a window only under Wayland,
  where the compositor offers KDE's blur (KWin, its blur effect on and
  compositing with OpenGL); elsewhere, KWin drawing without a GPU
  included, the window is opaque, in the same colours
  ([../ui.md](../ui.md#the-glass-on-each-system)).
- **The window's scrolling.** Under Wayland a touchpad scrolls the window
  as far as the fingers move, and as they leave it moving the page scrolls
  on, slowing as in GTK's apps, until a scroll, a wheel or a click stops
  it: on Wayland that is each app's to do, and GPUI scrolled three times
  as far and stopped dead (a patch, `vendor/gpui/PATCHES.md`).
- **The icon while hosting.** With hosting on, Helio's icon is in the
  panel's system tray, as a StatusNotifierItem with its menu on the session
  bus (`helio-ui/src/tray/linux.rs`, through the `ksni` crate): KDE Plasma
  shows it, as do XFCE's, Cinnamon's and MATE's panels, and GNOME's top bar
  only with the AppIndicator extension, which Ubuntu turns on. A left click
  opens the window on KDE; on GNOME it opens the menu, and a double click
  the window. The window comes to the front, a minimized one included,
  with the activation token the panel hands over with the click (GNOME's
  extension does; without one, GNOME shows "Helio is ready" instead of the
  window). The picture is the app's
  own icon in colour, which reads on a dark panel and a light one. While a
  panel shows it, closing the window leaves Helio behind the icon, as on
  Windows; without one (GNOME without the extension), closing the window
  quits, and the host runs on as its user unit. **Open at login** writes
  `~/.config/autostart/dev.mihaicristian.helio.desktop`, which starts Helio
  as its icon only (`--background`); a desktop starts its login items
  before its panel (on Ubuntu 24.04 the tray came up about 6 s later), so
  Helio waits up to 30 s for one, and quits if none comes. The hosting
  switch runs `helio-host enable` (`systemctl --user`), as `helio host
  enable` does, which asks for nothing.
- **`helio` in a terminal.** **Settings → General → Command line** links
  `~/.local/bin/helio` to the app's program, which most distributions put
  on the `PATH` (Fedora's `~/.bashrc`, Ubuntu's `~/.profile`); a `helio`
  there that is not Helio's is left as it is. `install.sh --uninstall`
  removes the link.

## Hosting: Helio Host

The same host — sessions, pairing, the API, the bitrate controller, the
internet path — with `helio-host/src/linux/` where Windows and macOS have theirs.
On GNOME and KDE under Wayland, each session gets a virtual display at the
client's mode, made by the desktop's compositor (below). Elsewhere it
streams the screen as it is, scaled to the client's size (letterboxed when
the shapes differ, the pointer mapped to match).

### A virtual display (GNOME, KDE)

As SudoVDA does on Windows and `CGVirtualDisplay` on macOS, the desktop
makes a monitor of the client's size and rate for the session, and removes
it when the session ends; the client sees that monitor alone, its pointer
drawn in, at its own density where the client says it (a Retina Mac's
200 %). It needs nothing installed beyond the desktop
(`helio-host/src/linux/virtual_display.rs`):

- **GNOME** (tested with mutter 46 and 50): mutter's own screen cast and remote
  desktop (`org.gnome.Mutter.ScreenCast`, `RecordVirtual`, and
  `org.gnome.Mutter.RemoteDesktop`), what gnome-remote-desktop uses, open to
  the session's own programs — so there is no dialog to answer. mutter 50
  takes the mode as asked; earlier ones size the monitor from the stream,
  which asks for exactly the client's size (`helio-host/src/linux/mutter.rs`).
  For the session the virtual monitor is the whole desktop, the host's own
  monitors off, so windows open where the client sees them, as on Windows
  (unless **Keep this PC's monitors on while streaming**: then it extends
  the desktop beside them). The arrangement is mutter's temporary one: when
  the monitor goes, mutter puts back the one it keeps for the host's own
  monitors (`helio-host/src/linux/mutter_layout.rs`).
- **KDE Plasma** (KWin 6): KWin's own screen cast makes a virtual output
  (`zkde_screencast_unstable_v1`), and input goes through KWin's fake input
  (`org_kde_kwin_fake_input`), as krfb's virtual monitor and KDE's portal do
  (`helio-host/src/linux/kwin.rs`). KWin offers both only to a program whose
  desktop entry asks for them (`X-KDE-Wayland-Interfaces`), found by the
  program's path: Helio's `install.sh` installs `helio-host`'s own,
  `dev.mihaicristian.helio.host.desktop`, hidden from the launcher. The
  output extends the desktop; the host's monitors stay on. Text goes by
  the keys that type it on the host's layout, read from KWin's keymap, with
  Shift pressed around a capital, as the X11 host types: KWin's own keysym
  typing sets the modifiers out of step with the key (a capital came out
  small, the next letter capital).

Typed text reaches characters on the host's keyboard layout only (mutter
types a keysym with the layout's keys; one KWin types on a keymap of its
own did not reach Konsole), as through the portal.
Under X11, and on other Wayland desktops (wlroots), there is no virtual
display. The host's log says which it uses (`a Wayland session: sessions
get a virtual display of the desktop's own`, or `... go through the desktop
portal`).

### Under X11

- **Capture.** MIT-SHM into memory shared with the X server, XDamage to
  know when the screen changed, the pointer drawn in from XFixes
  (`helio-capture/src/x11.rs`; x11rb, no C libraries).
- **Encode.** FFmpeg, trying NVENC (NVIDIA), then VA-API (Intel, AMD), then x264
  (H.264 only, in software), then OpenH264 (H.264 at 4:2:0, in software:
  Fedora's FFmpeg has it in place of x264, and Fedora's VA-API encodes no
  H.264; `sudo dnf install openh264` installs Cisco's library it loads),
  set up as Sunshine sets them up: no B-frames, an endless GOP, a VBV of
  about a frame, an IDR on a loss (none of these encoders invalidates
  references). swscale converts to BT.709 4:2:0 and
  scales (`helio-encode/src/ffmpeg.rs`): at the stream's own size, in up
  to six bands of rows at once (the first on the encoding thread, the rest
  on worker threads), because one
  conversion of a 3024x1890 picture on one core took 16.0 ms on a Ryzen 3
  5300U, which held the stream to 25–29 fps whatever the encoder could do.
  A picture the capture has not changed is encoded again from the one
  already converted (and uploaded to VA-API). To 4:4:4 for a client that asks
  for it, where NVENC or x264 encodes (VA-API takes 4:2:0 only). No HDR:
  the X server and the portal share SDR pictures. OpenH264 and VA-API keep
  the bitrate a session opened with. OpenH264 also adds IDRs of its own at
  scene changes, and goes over the bitrate on a picture of noise, so use
  it on a wired network or a generous bitrate.
- **Input.** XTest: keys by position, text by the layout's own keys (spare
  key codes remapped only for characters the layout lacks), the wheel as
  buttons 4–7, and a client's trackpad as those buttons too, a notch per
  120 of the desktop's device-independent pixels, about as far as a browser
  goes ([measured](../benchmarks.md#on-a-linux-host)). The desktop's scale
  comes from its settings daemon (XSETTINGS) as a session starts: one changed
  during a session counts from the next, and a scale only one app has
  (`GDK_SCALE`, a browser's flag) is not seen. Only whole notches go, so at
  200% the first 240 stream pixels of a scroll move nothing
  (`helio-input/src/x11.rs`).
- **Sound.** The default output's monitor through libpulse-simple, which
  PipeWire serves too; stereo.
- The screensaver and DPMS are held off during a session.

### Under Wayland

Where the desktop makes no virtual display for the host, the screen and
the input go through the desktop portal, the way desktop sharing is meant
to work there (`helio-host/src/linux/portal.rs`): a RemoteDesktop
session with a screen cast in it (GNOME, KDE), or a ScreenCast session alone
where the desktop has no RemoteDesktop portal (wlroots: sway, Hyprland — no
input from the client there). Frames come over PipeWire with the pointer
drawn in by the compositor; keys go as Linux key codes, text as keysyms,
the pointer as the portal's motion and buttons, the wheel and a client's
trackpad as its wheel steps (a trackpad's at a whole step per 120 of the
desktop's logical pixels, on GNOME's virtual display too, at the monitor's
scale).

The first time, the desktop asks whoever is at the host — Helio Host asks as it
starts, not when a client connects. On GNOME, switch on **Allow Remote
Interaction** in that dialog for the keyboard and mouse. The portal then
gives a restore token (kept as `portal-token` in Helio Host's data folder), and
later sessions start without asking. The screen is kept on through the
Inhibit portal. `HELIO_HOST_CAPTURE=x11|portal` overrides the choice where the
environment does not make it clear.

Under Wayland every stream, the virtual display's and the portal's, comes
over PipeWire, and PipeWire's session manager, WirePlumber, connects it to
Helio Host. When it never does, the session ends after 5 s and the client
says so: **got no picture from its desktop: PipeWire there never connected
the screen to Helio Host** (in Helio Host's log, `PipeWire never linked the
screen cast`). Restarting Helio Host does not help there. WirePlumber 0.4.17
on Ubuntu 24.04 did this while it ran at 100 % of a core, because the sound
card reported a headset jack plugged and unplugged some 400 times a second;
restarting WirePlumber did not help while the jack did that.

### AI agents

Two of the rules the host holds an agent to
([../ai-agents.md](../ai-agents.md#the-rules-the-host-holds-agents-to))
depend on what the desktop tells the host, and a Linux host is told less
than a Windows or Mac one:

- **A locked screen** holds the agent only when the lock screen tells
  logind: the host follows logind's `LockedHint` on your graphical session
  (`helio-host/src/linux/screen_lock.rs`), which GNOME's and KDE Plasma's
  lock screens set. A lock screen that does not set it, or a system without
  systemd's logind, is not seen: the agent's input reaches the lock screen.
  Where logind cannot be asked, the log says `this host cannot tell when its
  screen is locked`. There is no sign-in screen to guard: Helio Host starts
  with your desktop session (`graphical-session.target`), after you sign in.
- **Someone at the host** holds the agent only under X11, where the host
  reads the X server's idle time. Under Wayland no program may read it, so
  someone using the host's own keyboard or mouse does not hold an agent;
  pause it from **This computer** or take over from a watching device
  instead. The log says so as the host starts (`under Wayland this host
  cannot tell when its own keyboard and mouse are used`).

### Running it

Helio Host runs in the desktop session, as the user: `tools/linux/helio-host.service` is
a systemd user unit for that, which Helio's `install.sh` installs beside the
app without turning it on, with the host's desktop entry and the
libraries the programs need that the system lacks
([../install.md](../install.md#on-linux)),
and which turning hosting on and off (the switch, or `helio host enable` and
`disable`) enables and disables (`systemctl --user enable|disable --now
helio-host`; no root).
Data and logs are in `~/.config/helio-host`.

## Measured (real hardware)

Ubuntu 24.04.5 LTS (`x86_64`, kernel `7.0.0-44-generic`, GNOME 46 / mutter 46
Wayland, Ryzen 7 5700X, NVIDIA GeForce RTX 3070 Ti with open driver `620.73.04`,
real 2560x1440 144 Hz DisplayPort monitor) and a 14" MacBook Pro (M4 Pro,
macOS 27.2.1), release builds of `ec1c8c7` on 2026-12-08 over 1 Gbit/s Ethernet
(full Linux host benchmarks in
[../benchmarks.md#linux-host-real-hardware](../benchmarks.md#linux-host-real-hardware)):

| What | Result |
|---|---|
| GNOME virtual display with a real monitor, to the Mac | mutter 46 created `Meta-0` at 60 Hz with 200% HiDPI scale matching the Mac and disabled the physical 144 Hz DisplayPort monitor; after the session, `Meta-0` was removed and the DisplayPort monitor returned at 100% scale |
| NVENC HEVC 2560x1440 and 3024x1890 (banded CPU conversion) + PipeWire stereo audio | 2560x1440: 57–58 fps, 4.1–5.0 ms capture to encoded (p50; p99 ~5.3 ms), 11.9–15.0 ms capture to screen, 0 loss, 200 audio packets/s. 3024x1890 (200% HiDPI): 55–56 fps, 6.4–7.5 ms capture to encoded (p50; p99 8.0–8.4 ms), 16.5–17.5 ms capture to screen, 0 loss. Under continuous 60 fps `bench-scene`, mutter 46's virtual monitor delivered 51–53 new frames/s even with 2.4–4.1 ms host capture-to-encode time |
| NVENC H.264 and HEVC YUV 4:4:4 (1920x1080) | H.264: 54 fps, 3.2–3.5 ms host, 14.1–14.5 ms capture to screen, 0 loss; HEVC 4:4:4: 54–56 fps, 3.3–3.7 ms host, 13.0–13.6 ms capture to screen, 0 loss |
| Input, loss, blackout and Wayland clipboard (Linux host ↔ Mac) | Click, typed text (characters on the host US layout; `é` dropped as documented), Enter, keys, wheel notches (`wheel -360`, `wheel 240`) and trackpad scroll (`scroll -240 120`) reached a native GTK 3 Wayland window. 5% burst loss (7 lost, 6 recoveries) and a 3 s blackout recovered within 1 s. All 7 clipboard copies (initial, text, file, 8x8 PNG both ways) arrived |
| `logind` screen lock, window size and GNOME AppIndicator tray | `loginctl lock-session` / `unlock-session` logged `locked=true` and `locked=false`; Helio's GPUI window ran on Vulkan (RTX 3070 Ti), kept `window.toml` at `1240x780` across a GNOME-hosted session, and registered its `StatusNotifierItem` tray icon |
| Linux client (Ubuntu Wayland, RTX 3070 Ti CUDA NVDEC + Vulkan) → real Mac host | Out of the box (`backend="cuda" hardware=true`, `0b2deea`): HEVC (1.22–1.30 ms decode), H.264 (1.85–1.96 ms) and HEVC 4:4:4 (1.18–1.24 ms) at 1920x1080@60, rendered on Vulkan in 0.2–0.3 ms (9.1–10.3 ms capture to screen, 0 loss) with 3 s blackout recovery and 1920x1045 snapshots. Also verified with PipeWire stereo audio, TextEdit input (`"Hé from Linux!\nab"`), all 7 bidirectional Wayland clipboard copies, and 5% burst loss (3 lost, 3 recoveries) |

Across five consecutive 2560x1440 and 3024x1890 NVENC sessions with
`malloc_trim(0)` on session end (`0b2deea`), `helio-host`'s RSS stayed flat
(`188.3 → 171.4 → 172.3 → 173.8 → 216.5 → 183.2 MB`).

## Measured (in the container)

| What | Result |
|---|---|
| Linux host to Linux client, 1920x1080 screen to a 1280x720@60 stream, x264 in software | 60 fps; 4.2 ms capture to encoded; client decode 0.3 ms; 8.5 ms capture to screen; clicks, keys, typed text ("Hé!") and the wheel arrive; a 440 Hz tone at 200 packets a second |
| The same at 4:4:4 (`--yuv444`: x264 High 4:4:4 Predictive) | 60 fps; 5.7 ms capture to encoded; client decode 0.34 ms in software; 10.4 ms capture to screen; no loss |
| The same through the Wayland portal (GNOME 46, nested, software rendering) | frames at the 42 fps the nested compositor draws; 4.7 ms capture to encoded; 10–11 ms capture to screen; input arrives; later sessions start from the restore token without asking |
| Linux client streaming a Windows host over a VPN, 1280x720@60 | H.264 and HEVC; 60 fps received, decoded and presented; 1 ms decode (software); 14–20 ms capture to screen |
| Offscreen decode and present of the 600-frame test stream (`helio-client/examples/linux-render-check.rs`) | every colour bar matches FFmpeg's own BT.709 conversion exactly |
| GNOME's virtual display: Ubuntu 26.04's mutter 50.1, headless (no GPU), to a client in the same VM, x264 in software, release build | a 1600x900@60 monitor made for the session and removed at its end; the host's monitor off for the session and back after it; 2.9 ms capture to encoded (p50), 4.2 ms capture to screen; a still desktop sends 12 fps; a click, keys and typed text reach a terminal opened on it |
| The same with Ubuntu 24.04's mutter 46.2 (no `modes`), in the container, debug build | a 1440x900 monitor sized from the stream; arranged and restored the same |
| KDE's virtual display: Fedora 44's Plasma 6.6.4 under Wayland (a virtual machine, virtio GPU), `kwin.rs`'s desktop tests | a 1280x800 output at 200 % made, its frames received at 1280x800, the pointer drawn where it was moved, the output gone with its stream; a Konsole opened on it receives `ls from Helio!` typed as keys and text |
| A whole stream from that desktop: Helio Host installed by `install-apps` and running as its user service, OpenH264 in software, release build, a Linux client in a container on another computer, FFmpeg decoding in software | a 1600x900 output made for the session and gone within 2 s of its end; a click and typed text reach a Konsole on it; a terminal of random text scrolling, as fast as the VM draws: 23 fps, 11 Mbps of 15, 5.0 ms capture to encoded (p50; p99 6.8), no frame lost, no IDR after the first |
| The same to a Mac, 1280x720, VideoToolbox decoding | 45 fps, 11 Mbps of 10, 3.0 ms capture to encoded (p50), 1.2 ms decode, 27 ms capture to screen, no frame lost |
| Sharing the clipboard between two Ubuntu 24.04 virtual machines (Lima on a Mac, X11 on Xvfb, `xclip` copying and reading), a Linux host on one and a Linux client on the other, debug build | Read back on the other side: what the client held as it connected, text copied on either side, a file copied on either side (its `text/uri-list` with the `\r\n` line ends RFC 2483 gives it), an 8x8 PNG copied on the host |
| OpenH264 alone: 1920x1080, 600 pictures, 60 fps asked for, six Arm cores of a VM (Fedora's OpenH264 2.6.0) | a smooth picture scrolling: 212 fps at 19.8 Mbps of 20 with the 4 slices it is given (94 fps with 1); 5.0 Mbps of 5; only the IDRs asked for. A fine texture scrolling 12 pixels a frame: an IDR of its own every 17 frames, 20.6 Mbps of 20, 9.9 of 5. Noise over most of the frame: 164 Mbps of 20 |

`tools/linux/virtual-display-test` repeats the row for Ubuntu 24.04's mutter.

`tools/linux/loopback-test` repeats the first row; see
[../development.md](../development.md#linux).

## Not verified yet

- Sharing the clipboard from a KDE host: in the virtual machine above, once
  a Konsole was open, each read of the clipboard through XWayland timed out
  (`Time-out hit while reading the clipboard`, about a minute a look). A
  session's end does not wait for it (`helio-clipboard`'s `STOP_WITHIN`);
  whether a copy gets through, on that machine or on real hardware, is
  untried.
- Real hardware: Intel and AMD VA-API decode and encode, controllers, and
  interactive keyboard and mouse through the client's window (real-hardware
  client runs used `HELIO_TEST_INPUT`).
- The portal's wheel: the nested test desktop gives X clients no wheel events
  at all, so the portal's scroll is sent but unseen. Mutter's own, on a virtual
  monitor, reached native Wayland windows on real hardware and browsers in
  the container.
- How far a client's trackpad scrolls KDE, and through the portal: the figure
  is [measured](../benchmarks.md#on-a-linux-host) in browsers on X11 and on
  GNOME's virtual monitor, with scripted input in a container. KDE and the
  portal are unit-tested only, and what KDE writes for its scale on X11 was read
  from its source. No real trackpad has run against a Linux host.
- A touchpad on a Linux client, under X11 or Wayland: no real one has
  scrolled a host.
- KDE Plasma and wlroots desktops on real hardware (Ubuntu 24.04's wlroots
  portal needs a GPU to share the screen, and the container has none).
- The tray icon on KDE's, XFCE's, Cinnamon's and MATE's panels: it ran on
  Ubuntu 24.04's GNOME 46 with the AppIndicator extension (the icon, its
  menu, Open Helio, Quit Helio, the window closed to the icon). A double
  click bringing a minimized window to the front with the panel's token has
  not run with a real click.

## Not built yet

- Holding back a password manager's copy of the clipboard: macOS and Windows
  do not send a copy marked concealed, Linux sends it. The mark there is the
  `x-kde-passwordManagerHint` MIME type, and the clipboard library in use
  (`arboard`) can set it but not read a clipboard's types.
- Input on wlroots desktops (no RemoteDesktop portal there): uinput, or
  their virtual keyboard and pointer protocols.
- The host at the client's resolution under X11 (RandR modes) rather than
  scaled, and on wlroots desktops (`swaymsg create_output`).
- The host's monitors off for a session on KDE (KWin's output management),
  as on GNOME.
- Controllers on a Linux host (uinput gamepads).
- Someone at a Wayland host holding an agent: the desktop's own idle
  readings (mutter's `IdleMonitor`, the `ext-idle-notify-v1` protocol) are
  not read.
- Packages: there is a systemd unit, a release archive and a per-user
  install script (which installs the libraries it needs with apt), but no
  `.deb` or Flatpak.
