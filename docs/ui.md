# The window (GPUI)

One app, Helio, with one window, drawn with
[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui), Zed's UI
framework. Everyone gets the client; hosting is a switch in it, off by
default. Its look: glass the window blurs what is behind it through, warm
grays in dark mode and white in light mode, one hairline weight, a glass pill
behind what is selected that slides to the next, settings as cards of rows
that each say what they do, controls (fields, buttons, choices) in the
cards' own fill and outline so they look alike on the window and on a card,
with one solid step above it for what is hovered and what is set in a
surface (a segmented control's track, a switch turned off, an icon's
square, a picture's well), colour kept for status (green live, amber
attention, red danger), and a soft blue (`#c2d6f6`) for the one main
action on a page. Light and dark follow the system
(`HELIO_APPEARANCE=light|dark` overrides it).

- **`helio-ui`**: the theme (`Theme`, `Ink`, `Radius`, `Type`,
  `Metrics`), the glass (`glass`), how things move (`motion`: what opens
  fades in 140 ms, rising a few points; a width eases in 100 ms; both eased
  out, cubic; `Glide`, the sliding pill), the keyboard (`focus`: Tab order,
  the ring shown only after a key moved the focus, arrows in groups, the
  scroll bar, and what scrolls fading out over 20 points toward an edge it
  goes on past: `scrolled`, `scrolled_list`, `Metrics::EDGE_FADE`), the window's parts
  (`chrome`: sidebar, rows, pages), one line-icon family (24×24, 1.75 pt round strokes), the controls (buttons,
  icon buttons, switch, segmented control, select menu, slider, stepper,
  text field with IME, menus, sheets, cards and setting rows, choice rows,
  chips, status dots, spinner, keycaps, stats, notices; the spinner is the
  refresh arrow turning, and a button that refreshes turns its own arrow
  while it works), and Markdown
  rendering for the agents' words. Also what the app needs of the desktop:
  the menu bar a Mac app has (`menus`), the tray icon (`tray`), one running
  copy per data folder (`instance`), starting at login (`login`), the About
  panel and the Dock (`desktop`), and the update check's notice, sheet and
  settings (`updates`, over `helio-update`).
  Where a window was and how big, to open it there again (`placement`),
  and the line between two panels that drags one wider (`chrome::divider`).
- **`helio-app`**: the app. `host/` is This computer: the host's pages, a
  client of its API on localhost (`api.rs`, `worker.rs`, `grants.rs`, `link.rs`), the hosting
  switch (`switch.rs`) and the host's icon (`tray.rs`).

## The glass, on each system

| System | Window | Surfaces |
|---|---|---|
| macOS | `WindowBackgroundAppearance::Blurred`: an `NSVisualEffectView` under GPUI's view blurs what is behind the window; GPUI's Metal pipelines blend alpha "over" (`glass::blend_alpha_over`), so what fades in over the glass never hides the blur first | The theme's tints over the blur |
| Windows 11 (22H2, build 22621, and later) | The system's acrylic backdrop (`DWMSBT_TRANSIENTWINDOW`): GPUI is asked for Mica, which makes it draw the window see-through over a system backdrop, then `glass::dress` makes that backdrop acrylic. GPUI's own blur, the older acrylic, thins out where the window meets the screen's edge, until what is behind shows nearly sharp there | The same tints |
| Windows 10 (1809 and later), Windows 11 21H2 | `Blurred`: GPUI's acrylic (`SetWindowCompositionAttribute`) | The same tints |
| Linux, Wayland, where the compositor offers `org_kde_kwin_blur_manager` (KWin with its blur, compositing with OpenGL) | `Blurred`: KDE's `org_kde_kwin_blur`. The app asks the compositor's registry once, at the start | The same tints |
| Linux, elsewhere (GNOME, X11, KWin drawing with QPainter) | Opaque: GPUI has no blur there, and a "blurred" window would only be see-through | The same colours, solid (`Theme::solid_surfaces`) |

No GPUI shadows on glass: under a translucent element a shadow fills under
it too, and turns it near black. Menus, tooltips and sheets are solid, and
keep a soft shadow.

The stream's window is not GPUI's and has none of this: it stays opaque,
with no blur and no animation, and nothing here runs as a frame is
presented. `blend_alpha_over` changes only pipelines that add alpha; the
stream's renderer draws video without blending, and its overlays blend
alpha "over" already.

## The window

The title bar is the window's own strip along the top, over the glass:
where nothing is on it, it moves the window. On a Mac the traffic lights sit
over the sidebar; on Windows the app draws minimize, maximize and close at
the top right in Windows' own glyphs (`chrome::caption_buttons`), and
Windows handles them as its own (snap layouts on maximize, the double-click
maximizing), since its title bar would sit opaque and dark above the glass.
On Linux the system's title bar stays where the compositor draws one (KDE,
X11 window managers). Where it leaves that to the app (GNOME under Wayland:
mutter draws no title bars for other programs), the app draws close at
the top right, with minimize and maximize where the compositor offers them,
and the window resizes from its edges and corners; the strip along the top
moves it, a double click maximizes and a right click opens the window
menu, which the app starts itself, as GPUI's Linux backend does not take
the strip as Windows does.

The first time, the window opens 1240 × 780 points in the middle of the
main display, smaller on a screen that has no room for that. After that it
opens where it was left, as big, on the display it was on (on a
Mac, in that display's middle if the place is off it since; in the middle of
the main display if that display is gone), maximized or full screen if it
was. The sidebar, and an agent session's side panel (what the agent sees),
are as wide as they were dragged, by the line beside them: a double click
on the line puts it back where it was at first. The sidebar is 180 to 280
points wide; the side panel 340 to 760, and it gives way first in a narrow
window, the conversation beside it keeping 320. All of this is kept in
`window.toml` in the app's data folder (`app/layout.rs`), written a quarter
second after the window stops moving and as a divider is let go; under
`HELIO_UI_DEMO` the window keeps its first layout and writes nothing.
While this computer's own host has a session, nothing is kept: its virtual
display makes the desktop move and rescale windows. When the session ends,
the window takes back the size it held for 2 s before the session (the
host's status, which says a session began, is read every second), 450 ms
after the end, once the desktop has removed the virtual display; a window
maximized or in full screen is left as it is. A Windows host keeps its
virtual display for a minute after the session
([architecture.md](architecture.md#sessions)): the window keeps its size
on it, and Windows puts the window back where it was when the display goes.

A sidebar on the glass: **Hosts**; **This computer**; **Agents**
(**New Session**, the Agents page) and the open **Sessions**; the
**Settings** pages; at its foot the version,
or "Looking for hosts…", and above it a line when a newer Helio exists. A
plain dot at a row's end says what is happening on its page, by its colour
alone: green a stream, or an agent's session at work or connected; amber
an agent waiting for you; the soft blue a device asking to pair. The
pages are one stop for Tab, the arrows going up and down them, each shown as
the keyboard comes to it; each page fades in as it is picked, as the pill
slides to it. ⌘1, ⌘2 and ⌘3 go to Hosts, This computer and Agents; ⌘4 to
⌘0 to General, Video, Audio, Input, Agent setup, Hosting and Updates; ⌘,
to Settings (Ctrl on Windows and Linux). The keyboard goes with them to
the page's row in the sidebar, so the arrows go on from there, as they do
after Escape takes a settings page back to Hosts.

From the keyboard, Tab and ⇧Tab go through everything that can be clicked:
the controls, the text fields, links, cards and rows. A group is one stop,
its arrows going through it: the sidebar, the host cards, a choice of
answers (Setup's, Agent setup's model), a segmented control, an agent
session's strip of steps. Return or Space clicks what has the keyboard.
While a sheet is open, Tab goes round what is in it alone; it takes the
keyboard as it opens and gives it back as it closes. The ring shows only
after a key moved the keyboard.

On a Mac the menu bar is a Mac app's: **Helio** (About, Check for Updates,
Settings, Services, Hide, Quit), **File** (Add Host ⌘N, Look for Hosts
Again ⌘R, Close Window ⌘W), **Edit** (cut, copy and paste in the text
fields), **View** (the pages), **Window** and **Help** (the documentation,
the logs, reporting an issue).

- **Hosts**: a card per host with its system's mark (Windows, Apple,
  Ubuntu, or Tux for another Linux; a monitor for a host that never said)
  and its status, this computer's own host left out. Hovering says what a click does (Stream, Wake, Pair); the card's "…"
  or a right click has the rest (Steam Big Picture, Wake, Unpair). Under the cards, what a click streams at, and how to change it.
  From the keyboard the cards are one stop, the arrows going across and
  down them; ⇧F10 (or the menu key) opens a card's menu, whose items the
  arrows go through and Return picks, and ⌘⌫ (Ctrl+Backspace) asks to
  unpair it.
- **This computer**: while hosting is off, one page (**Overview**) that says
  so, what hosting is, and leads to Settings → Hosting, where the switch
  is. While it is on, the host's pages:
  - **Overview**: a pairing request as a banner when there is one; an
    agent someone stopped, with **Allow Again**; the session (who, the
    mode, End Session; an agent's with Pause, Hand Back, Stop) with its
    numbers (frames, bitrate, host latency, round trip,
    loss, recoveries); this host (ID, tunnel port, internet address, the
    router's port mapping, devices, version); the agent's recent actions.
  - **Devices**: pairing requests first, each with its PIN field (Return
    pairs) and what the device may do once paired; then the paired devices
    and agents, each with a button that names what it may do and opens the
    sheet that sets each permission, and unpairable.
  - **Logs**: the last 400 lines of the host's log, on the page itself,
    the newest first: new lines come in under the header (Copy copies the
    log in its own order), and those scrolled to stay where they are.
- **Settings**: Helio's own pages, **Hosting** with the switch and what the
  system must allow for it. While hosting is on, the host's own settings
  follow Helio's on the page of their kind (`HostPages::settings_for`): its
  name, taking over and network on Hosting, its encoder and limits on
  Video, its clipboard on Input, what agents may do on it on Agent setup.
  They save as they change (text fields on Return); encoder settings a Mac
  host does not have (NVENC, AV1) are not shown. Each setting is in one
  place, and a computer that only plays has none of the host's. One the
  host reads only when it starts (its name, its ports, the NVIDIA ones)
  restarts it, and a line over the settings says so until it is back:
  restarting, or restarting when the stream ends.

Every page has the same column (`Metrics::PAGE`), and what is on it fills
the column. On every system a page's actions (Add Host, Copy) sit beside
its title, not in the strip along the top: on Windows, and on Linux where
the app draws them, the caption buttons end that strip; elsewhere on Linux
the system's title bar is above it.
- **Agents** starts agent sessions; **Sessions** lists them and your own
  desktop streams ([ai-agents.md](ai-agents.md#2-work-with-it-sessions)).
- **Settings**, each row naming a setting and saying in a line what it does:
  **General** (opening at login, setting up again, reporting a bug and the
  logs), **Video**, **Audio**,
  **Input**, **Agent setup**, **Hosting** (the switch, what it needs, This
  computer a click away) and **Updates** ([usage.md](usage.md#updates)).
- **A stream** opens in a window of its own (see [usage.md](usage.md)).
  A stream window that goes away without being closed ends its stream
  as it goes, as closing it does: on a Mac when it is ordered out (and is
  not minimized, in full screen's other window, or hidden with the app),
  on Windows when it is destroyed. On Linux the stream's window is its own
  process's, which ends with it.

### Setup

The first time the app opens (and from Settings → General → **Set Up
Again**), setup takes the whole window: its steps
along the top, the step, and Back, Skip and Continue at the bottom.

1. **Welcome**: Set Up, or Skip and keep the defaults.
2. **What do you want to do on this computer?** Play my other computers
   from here (the client only), Let my devices play this one, or Both.
3. **Permissions**, for hosting only: the switch, and what the system must
   allow, each said in a line before it is asked. On a Mac, Screen
   Recording and Accessibility for the host (Helio Host), which macOS asks for as
   the host starts, each with a button to its pane of System Settings and
   marked Allowed as soon as the host says so (the host restarts to have
   Screen Recording as soon as macOS allows it). The first not allowed
   says what to do there, turn on the switch beside Helio Host: macOS's
   prompts for these two have no Allow button. On Windows, the administrator
   UAC asks for once, whether there are NVIDIA graphics (else it streams
   in software H.264), and SudoVDA (else the main display, scaled) and
   ViGEmBus (else no controllers), which turning hosting on installs.
4. **Pairing**: playing, the hosts this computer is paired with, and in
   a line how to pair another; hosting, the devices asking to pair, each
   with its PIN field, and the devices paired; both, both.
5. **Done**.

The step reached is saved as it is reached (`setup_step` in the settings),
so setup goes on from there after a restart. Skipped, the defaults stay
(play only, hosting as it was), and each permission is asked for when it is
first needed. Playing only never asks for the screen, the input, or an
administrator.

### Hosting, and the app's icon

The switch runs the host's own commands: `helio-host enable`, `helio-host disable` and
`helio-host status --json`, found and run by `helio_cli::engine`, as `helio host`
runs them ([cli.md](cli.md#helio-host-the-hosts-program)). The host is `Helio Host.app` on a
Mac, inside this app's bundle under `Contents/Helpers` (for a build run
from `target/`, inside `target/Helio.app`), `helio-host.exe` beside the app or in
`C:\Program Files\Helio Host` on Windows, and `helio-host` beside the app or on the
`PATH` on Linux. On Windows,
when `helio-host` says it needs an administrator (exit code 740), the app runs it
again through UAC and says it waits for Windows meanwhile. The state is
asked again when something says it may have changed (the app starting, a
switch made, the host's API coming or going, the window coming forward),
never on a timer.

While hosting is on, the app shows the host's icon, in the menu bar on a Mac,
the notification area on Windows and the panel's system tray on Linux (a
StatusNotifierItem): what the host is doing, a device asking to pair (also
a system notification, unless the window is in front), Open Helio, Check
for Updates, Report a Bug, Quit Helio. With the icon there, closing the
window leaves the app running behind it (on a Mac, without a Dock tile until
the window opens again); with hosting off, or on a Linux desktop whose panel
shows no tray icons, closing the window quits. Quitting the app never stops
the host.

With the window open the host is asked every second; with only the icon
looking, every three seconds, and not for its devices or the agent's log.
What macOS allows a Mac host is never asked on a timer: the app keeps a
request waiting that the host answers when macOS changes a permission
(`host/grants.rs`, `/api/grants/next` below). Until its first answer, and
from a host older than the app, which has no such request, the Hosting
rows show what the status says.

### How This computer reaches the host

Over the host's API, HTTPS on localhost (the only place it answers),
trusting only the certificate
the host made for itself (`web-cert.pem` in its data folder), with a bearer
token:

- **The local token.** The host writes a fresh one at every start
  (`local-token` in its data folder), readable only by its own user on a
  Mac or Linux, where the host runs as that user; on Windows, where the
  host is a service, by SYSTEM, Administrators and the user who turned
  hosting on (`helio-host enable --owner`, which Helio's switch runs with
  that user's SID). The app uses it and asks nothing.

There is no account and no other token: every user of the computer can
reach localhost, so an account made through the API would have been
whoever asked first's. Every endpoint but `/api/state` takes the local
token. A Helio that cannot read it (another user's host, or on Windows
one another user turned on) shows **Another user's host**, and on Windows
**Turn On Here**, which turns hosting on from this account.
`/api/status` says, on a Mac, what macOS allows the host (`grants`: Screen
Recording, Accessibility), and whether a restart is ahead (`restart`) and
when the host started (`started_unix`): the settings pages say "restarting"
until another host answers. `GET /api/grants/next?screen=…&accessibility=…`
answers with the grants once they are not those: at once if they are not
already, else when macOS changes one (without the query, at once). The
window keeps one waiting while hosting is on, and asks again after each
answer. `POST /api/grants/check` asks a Mac host to look again whether
Screen Recording was allowed since it started (the window does when it
comes back to the front with Screen Recording missing), and
`POST /api/restart` restarts the host.

## Logs

Each program writes its own, and never a PIN, password, key or token:
[logs.md](logs.md) says where, and how to turn on debug logging. The app
keeps its own under `helio_client::logging::logs_dir()`; This computer's
**Logs** page reads the host's through its API.

## GPUI

GPUI is a git dependency pinned to one Zed revision (in the workspace
`Cargo.toml`). Five of its crates are built from patched copies in
`vendor/`: [vendor/gpui/PATCHES.md](../vendor/gpui/PATCHES.md) says what each
patch does and why, and how to carry them to another revision
(`tools/vendor-gpui` copies the crates as Zed has them). Its Metal shaders are compiled when the app starts (the
`runtime-shaders` feature, on by default), so a build needs only the Command
Line Tools; the app-bundle scripts compile them ahead of time when Xcode's
Metal toolchain is installed. `vendor/ztracing*` are no-op stand-ins
(Apache-2.0) for Zed's GPL-licensed profiling shim, which GPUI names but does
not use. On Linux GPUI needs fontconfig, freetype, xkbcommon, Wayland and
xcb development packages (see [install.md](install.md#building-from-source)).

A scrolled `div` lays out every child on each frame of a scroll, shown or
not: a long one is GPUI's `list` instead, which lays out only what shows
(`scrolled_list`, with the same fades and bar as `scrolled`). The Logs page
is one, its header the list's first item and each entry one more (its 400
lines took most of a frame at 120 Hz); as the log moves on, it splices
entries in under the header and off its foot, and GPUI keeps the place
scrolled to.

## Checking it without clicking

`HELIO_UI_DEMO` drives the window through a list of steps and can save it as
a PNG (on a Mac, `screencapture` of the window), so a change to the UI can
be checked, and compared with before, without a person:

```sh
HELIO_UI_DEMO=settings=video,snapshot=/tmp/video.png,quit target/debug/helio-app
HELIO_UI_DEMO=agents=sample,snapshot=/tmp/session.png,quit target/debug/helio-app
HELIO_UI_DEMO=setup=use,snapshot=/tmp/setup.png,quit target/debug/helio-app
HELIO_UI_DEMO=hosting=on,host-sample,host=devices,snapshot=/tmp/devices.png,quit target/debug/helio-app
HELIO_UI_DEMO=hosting=on,host-sample,host=devices,permissions=macbook,open=permissions-preset,snapshot=/tmp/menu.png,quit target/debug/helio-app
```

The steps: `settings[=general|video|audio|input|agents|hosting|updates]`,
`agents[=setup|sample|sample-live|sample-ask]`, `chat=MESSAGE` (to the open
session, or a new one on the first host the agent may use), `login`,
`pair=HOST:PORT`, `add`, `alone` (hosts found on the network are left
out: the Hosts page as it is with none), `hosts-sample` (made-up hosts
instead of the real ones, one card of each state), `size=WxH` (the window that size,
in points, to see a long page whole), `sidebar=W` and `panel=W` (the
sidebar and an agent session's side panel that wide, in points, as if
dragged, within their limits), `menu=NAME`, `open=ID` (the select
with that id, open: `fps`, `codec`, `permissions-preset`), `unpair=NAME`,
`stream=NAME`, `desktop` (that stream's page, while it runs),
`stop-after=SECS`, `wait=SECS`, `close-login`, `vanish-login`, `step=N`,
`panel-end`, `update` and `update-main` (the update check says there is a
newer release, or newer commits on main), `installs` (this copy installs
updates, as a release does), `installing` and `install-failed` (an
installation under way, or one that did not take), `install` (installs the
latest release, for real, as **Install and Restart** does), `updates` (its
sheet), `menus` (the menu bar and the host's icon's menu, to the log),
`scroll=DY` (the page under the window's middle scrolled as a touchpad
scrolls it: 60 events 8 ms apart, DY points each, down when positive),
`key=KEYS` (keys pressed and let go, as GPUI writes them: `tab`,
`shift-tab`, `down`, `enter`, `cmd-1`, `shift-f10`; through the key
bindings to what has the keyboard, as a keyboard sends them),
`snapshot=PATH`, `close` (the window closes as its button closes it; with
hosting on, the app stays behind its icon), `quit`,
`command=on|off|elsewhere|taken|unavailable|busy` (General's Command line
row in that state, made up: its button then changes nothing on the
system), `command-install` and `command-remove` (its button pressed, for
real: `helio` on or off the PATH).

Setup and hosting: `setup[=welcome|use|permissions|pairing|done]` (setup
open at that step), `hosting=off|on|starting|failed|switching|elevating`
(hosting made up, and the switch runs nothing), `switch=on|off` (the switch
turned, for real), `hosting-page` (This computer with hosting off).

This computer's host: `host=overview|devices|logs` (its pages; its
settings are on the settings pages, `settings=hosting|video|input|agents`), `host-sample` (a made-up session, request, devices and
settings; on a Mac, Screen Recording allowed and Accessibility not), `host-not-allowed`, `host-offline` (the real host made another
user's, or not answering),
`host-restart=now|after_session` (a restart the host has ahead, as its
settings pages say it), `host-stopped` (its paired agents stopped, as the
overview says it),
`permissions=NAME` (the permissions sheet of the
paired device called NAME). `HELIO_HOST_DATA_DIR` points the app at a test host's
data folder; `HELIO_HOST_APP_URL`, `HELIO_HOST_APP_CERT` and `HELIO_HOST_APP_TOKEN` at another
host altogether; `HELIO_HOST_PROGRAM` at the `helio-host` the switch runs.
`HELIO_UI_DEMO_SCREEN=PATH` gives the sample sessions a screenshot to show.

Built with the `frame-times` feature, each `scroll=` writes to the log how
long GPUI took to draw the frames meanwhile (`demo: drawing while
scrolling`, with the median, 95th percentile and longest), to compare a
change with before; at 120 Hz a frame has 8.3 ms:

```sh
cargo build --release -p helio-app --features frame-times
HELIO_UI_DEMO=alone,hosting=on,host-sample,host=logs,wait=2,scroll=8,scroll=-8,quit target/release/helio-app
```

`tools/capture-docs-images` makes the documentation's screenshots this way,
in the dark appearance over macOS Tahoe's wallpaper, as the website's are.
The README's first picture, `docs/images/helio.jpg`, is the website's link
preview (`site/scripts/og-card.html`, on the `landing-page` branch).

With `HELIO_UI_DEMO` set, the update check asks GitHub nothing on its own
(`update` makes up its answer), the app runs beside a copy that is already
running rather than showing it, and the window names Helio and Helio Host
without their version, so a screenshot does not date with the next release.

Use an empty `HELIO_DATA_DIR` for checks, so they neither read nor change
your own hosts, settings and logs (`onboarded = true` in its `settings.toml` skips
setup, which an empty folder opens on), and a throwaway `HELIO_HOST_DATA_DIR` with
`internet_access = false` and `port_mapping = false` in its `config.toml`
before turning the switch on for real. An occluded window is not redrawn, so
the demo driver brings its window to the front first. A snapshot is the
window alone, with nothing behind its glass: dark pages come out lighter
than on screen. To see it as it is on screen, capture the screen where the
window is (`screencapture -R`).
