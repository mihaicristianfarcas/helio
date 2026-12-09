# Development

How to build, test and check Helio across its three platforms, and the
tools and hooks that make that possible without three desks. The rules for
changes themselves — code style, comments, docs, commits — are in
[AGENTS.md](../AGENTS.md).

## The repository

```
Cargo.toml            the workspace (every crate below but tools/rawinput-probe and tools/bench/scene)
helio-app/            the app's window (GPUI), This computer   ─┐
helio-client/         the client: session, stream, platforms   │ the app
helio-cli/            `helio`, the command line                │
helio-agent/          AI agents: MCP server, runners           ─┘
helio-host/           the host: sessions, pipelines, its API   ─┐ the host
helio-host-data/      its data folder, identity, clients       ─┘
helio-*/              the libraries both share (see docs/architecture.md)
Casks/                the Homebrew cask, written at each release (see below)
docs/                 documentation
site/                 the landing page (Astro), not part of the workspace (below)
tools/                build, deploy and test scripts (below)
vendor/               GPUI's patched crates, two no-op crates GPUI names
```

Most crates have an `examples/` directory of probes — small programs that
exercise one platform API and print what it does (a virtual display's mode,
what the NAT does, the pointer the host sees). Each says at its top what it
shows and how to run it.

## Building

Rust 1.96 or newer, and the platform packages in
[install.md](install.md#building-from-source).

```sh
cargo build                         # everything for this platform (debug)
cargo build --release -p helio-app  # one crate
```

- **Linux: build `helio-host` on its own**, not in one `cargo` invocation with the
  GPUI apps (a dependency is asked for two async runtimes; one build cannot
  have both). `cargo build --workspace --exclude helio-host` and
  `cargo build -p helio-host` are fine.
- **GPUI's Metal shaders** (macOS) compile at startup by default (the
  `runtime-shaders` feature), so no Xcode is needed; `--no-default-features`
  compiles them ahead of time with Xcode's Metal toolchain, as
  `tools/build-helio-app` does when Xcode is there.
- **Helio on Windows** needs FFmpeg and LLVM: use `tools/build-helio-win.ps1`
  (see [install.md](install.md#helio-on-windows)).

## Checking a change

Before sending a change, on your platform:

```sh
cargo fmt --all
cargo clippy --workspace --all-targets     # no warnings
cargo test --workspace
```

and on the platforms you cannot run, at least type-check:

```sh
tools/xcheck-windows                              # cargo check for Windows, from a Mac
tools/xcheck-windows clippy --workspace --all-targets
tools/linux-dev cargo clippy --workspace --exclude helio-host --all-targets
tools/linux-dev cargo clippy -p helio-host --all-targets
```

`tools/xcheck-windows` uses a private rustup under
`~/.local/share/helio-xcheck` (it never touches your own toolchain) and
MinGW; the script's header has the one-time setup. The Windows client's
FFmpeg bindings need an FFmpeg 8 build's headers copied to
`~/.local/share/helio-xcheck/ffmpeg`. `tools/xcheck-linux` does the same
for crates that need no system libraries; everything else is checked in the
Linux container.

Tests that need hardware are `#[ignore]`d and say how to run them (for
example `helio-display/tests/windows_display.rs`, which must run in the
host's interactive desktop session).

### Linux

`tools/linux-dev CMD` runs a command in an Ubuntu 24.04 container with the
build dependencies (`tools/linux/Dockerfile`; on a Mac, Docker through
colima). The tree is mounted at `/src`; the build, the registry and git
checkouts live in named volumes, so rebuilds are incremental.

```sh
tools/linux-dev                                  # cargo build -p helio-app -p helio-cli
tools/linux-dev cargo test -p helio-host
tools/linux-dev cargo test --workspace --exclude helio-host -j 1
tools/linux-dev tools/linux/loopback-test        # a Linux host streaming to a Linux client
tools/linux-dev tools/linux/virtual-display-test # GNOME's virtual display, headless
```

- Link the GPUI apps one at a time (`-j 1` for tests): two at once can run
  the container out of memory.
- `tools/linux/loopback-test` runs Helio Host on one virtual X screen (a scene of
  moving boxes that logs the input it receives) and Helio on another, pairs
  them by hand, streams with scripted input and a tone, and leaves the logs,
  a picture and the input log in `target/linux-out/loopback`. With
  `HELIO_DOCKER_ARGS="-e LOOPBACK_PERMISSIONS=view,mouse"` the client is
  paired with those permissions, and the input log shows what the host
  let through (here the click and the wheel, no keys).
- `tools/linux/virtual-display-test` runs Helio Host in a headless mutter
  (its own session bus and PipeWire) and Helio on an X screen: the host
  makes a monitor of the client's size for the session, arranges it as the
  whole desktop and leaves mutter to put the desktop back; the logs, a
  picture and mutter's monitors after the session land in
  `target/linux-out/virtual-display`. KDE's virtual display needs KWin with
  OpenGL and a seat: a Plasma desktop, by hand, with `helio-host` installed
  by `tools/linux/install-apps` (KWin gives its virtual output only to a
  program its desktop entry names).
- `tools/linux/gnome-desktop` runs a GNOME desktop (mutter nested in an X
  screen, the portal, PipeWire) to test the Wayland host by hand;
  `helio-capture`'s `x11-poke` example answers its dialogs.
- `tools/linux/agent-desktop` is a small desktop (openbox, a terminal, an
  editor, a calculator, a file manager) with a Linux Helio Host, for AI agents to
  work on; `tools/linux/agent-tests/` has scripted clients for it.
- `tools/linux/real-hardware-verify [--host | --client | --all]` runs the
  end-to-end real-hardware checks between a Mac and a Linux desktop (GNOME
  Wayland) over SSH using isolated temporary `HELIO_DATA_DIR` folders
  (cleaning up its temporary pairings and files on exit). Set `LINUX_HOST`,
  `LINUX_SSH` and (for `--client`/`--all`) `MAC_HOST`; pass
  `LINUX_SOFTWARE_DECODE=1` on Ubuntu 24.04 with `nvidia-vaapi-driver` 0.0.8.

### A Windows host from a Mac

- `tools/dev-sync [build ARGS]` mirrors the working tree to a Windows machine
  over SSH (tracked and untracked files, not ignored ones), and optionally
  runs `cargo build --release ARGS` there. Set `HELIO_SSH=user@host` and
  `HELIO_HOST_DIR` in the environment or in `tools/dev.env` (not
  committed).
- `target\release\helio.exe host enable`, on the host, installs the built
  engine beside it as `HelioHost` (Windows asks for an administrator; the
  engine copies itself to `C:\Program Files\Helio Host` and runs the service
  from there, and installs SudoVDA and ViGEmBus where they are missing:
  ViGEmBus only from a `drivers\ViGEmBus_setup.exe` beside the engine, which
  `tools/build-helio-win.ps1` puts in `target\Helio`); run it again after a
  build, and `helio host disable` removes it, and the drivers it
  installed. A built Helio's switch does the same with the `helio-host.exe` beside
  it (`tools/build-helio-win.ps1` puts it in `target\Helio`).
- `tools/host-run.ps1 -Command '…'` runs a command in the interactive
  console session and prints its output: SSH lands in session 0, where there
  is no desktop to capture and no display to configure.
  `tools/run-interactive.ps1` does the same for longer runs.
- `tools/set-resolution.ps1` sets the primary display's mode (for
  measurements on a host without a monitor); `tools/rawinput-probe` reports
  what raw input — the API games read — actually received.
- `tools/windows/real-hardware-verify [--host | --client | --all]` runs the
  end-to-end real-hardware checks between a Mac and a Windows 11 PC over SSH
  using isolated temporary `HELIO_DATA_DIR` folders (cleaning up its
  temporary pairings on exit). Set `WIN_HOST`, `WIN_SSH` and (for
  `--client`/`--all`) `MAC_HOST` and `WIN_REPO_DIR`.

### macOS signing

macOS ties the permissions it grants (Screen Recording, Accessibility, local
network) to an app's signature, and an ad hoc signature changes with every
build. `tools/dev-signing-identity` creates one self-signed code-signing
identity ("helio dev") in your login keychain; `tools/build-helio-app`
signs the app and the host's helper inside it with it when it exists, so
the permissions survive rebuilds. The first signing asks to use the key: **Always Allow**.
`HELIO_SIGN_IDENTITY` names another identity to sign with, as a release
is ([Releases](#releases)).

## Test hooks

Environment variables that let a stream, or a window, be driven and impaired
without a person or a network tool. They are for tests; none is needed in
normal use.

| Variable | Does |
|---|---|
| `HELIO_TEST_INPUT="wait 3000; key 1e; click; text Hé!; quit"` | Scripted input once a stream is up (the steps are listed in `helio-cli/src/script.rs`) |
| `HELIO_TEST_SNAPSHOT=PATH[@FRAMES]` | The Windows and Linux client save what is on screen as a PNG after that many frames |
| `HELIO_TEST_LOSS=N[:B]` | The client drops N% of incoming media datagrams, in bursts of B (after decryption) |
| `HELIO_TEST_WIRE_LOSS=N[:B]` | Any endpoint drops N% of all tunnel datagrams, in bursts of B (before decryption; handshakes included) |
| `HELIO_TEST_HANDSHAKE_LOSS=N` | Any endpoint drops N% of handshake datagrams (rekeys under loss) |
| `HELIO_TEST_BLACKOUT=S:D` | Any endpoint sends and receives nothing from S seconds after it opened, for D seconds |
| `HELIO_UI_DEMO=…` | Drive the window and save screenshots ([ui.md](ui.md#checking-it-without-clicking)) |
| `HELIO_HOST_PROGRAM=PATH` | The `helio-host` the hosting switch and `helio host` run (a test host), instead of the one beside the app |
| `HELIO_UI_DEMO_SCREEN=PATH` | The picture the sample agent sessions show |
| `HELIO_HOST_APP_URL`, `HELIO_HOST_APP_CERT`, `HELIO_HOST_APP_TOKEN` | Point This computer at another host's API |
| `HELIO_UPDATE_API=URL` | The update check, and **Install and Restart**, ask this instead of `https://api.github.com`, and take a release's files only from it (the paths are GitHub's: `/repos/OWNER/NAME/releases/latest`, `/OWNER/NAME/releases/download/vVERSION/FILE`); see [Checking an update](#checking-an-update) |
| `HELIO_RELEASE_KEY=KEY` | At build time: the minisign public key (the key line of a `.pub` file) whose signature an update's package must carry, instead of `helio-update/release-signing.pub`'s; for installing test releases, see [Checking an update](#checking-an-update) |
| `HELIO_COMMIT=SHA`, `HELIO_RELEASE=1` | At build time: the commit the update check compares with `main` (else the checkout's), and a release build (follows releases only, and installs them). `cargo run -p helio-update --example check [releases\|main]` asks GitHub as the apps would; `--example install -- FOLDER` installs the latest release into FOLDER as an update would (on a Mac, over an older release's app there; on Windows, the installer checked and copied there, not run), leaving the installed app and its host alone |
| `HELIO_HOST_NO_PROMPTS=1` | A bundled Mac host does not ask for permissions at start |
| `HELIO_HOST_TEST_TAP_ONLY=PID[,PID]` | A Mac host's surround capture hears only these processes (a test signal's player): a client streaming the Mac to itself would otherwise send its own playback round again |
| `HELIO_AGENT_MCP="CMD … mcp"` | Agent runs start this MCP server instead of their own (e.g. one inside the Linux container) |
| `HELIO_AGENT_PATH_MAP=LOCAL=REMOTE` | Rewrites paths passed to such a server |
| `HELIO_AGENT_FREE_ONLY=1` | OpenRouter runs use free models only |
| `HELIO_PORTMAP_TEST=1` | Run the port-mapping test against this network's real router |

Per-second statistics: `RUST_LOG=info,helio_client::stats=debug` on the client
(`lost_frames` and `recoveries` in that line are cumulative), and the host's
`helio-host.log`.

## Benchmarks

`tools/bench` measures Helio against Moonlight streaming from Sunshine and
from Apollo, from the client's side and the same way for each: a Mac
client, a Windows host. The results, the machines they were taken on and
what the figures leave out are in [benchmarks.md](benchmarks.md).

| Tool | Runs on | Does |
|---|---|---|
| `scene/` | the host | The picture every stack streams, drawn by one shader: a flash while the mouse button is held, a frame counter, noise in every pixel. Not a workspace member: `cargo build --release` in its folder |
| `bench-host.ps1` | the host | The host's side of a run, over SSH: which host runs, the scene, the display's mode, Sunshine's and Apollo's LAN encryption, and samples of the GPU, its encoder, power and the host's processes |
| `probe-mac/main.swift` | the client | `bench-probe`: posts clicks and times each flash, or reads the counter in every frame macOS composites; `film` clicks with nothing recording, lighting the Caps Lock LED with each click, for a camera |
| `run-mac` | the client | One run: the host, the client full screen, each scene in turn, the client quit as a person would |
| `run-linux-mac` | the client | The same against a Linux host over SSH (`BENCH_HOST`, `BENCH_SSH`, `BENCH_IFACE`), sampling `/proc` and `nvidia-smi` in `analyze`'s format |
| `moonlight-quit` | the client | Quits the app a Moonlight host streams with the request Moonlight's own Quit sends, signed with Moonlight's client certificate (copied for it into a folder only you can read, then deleted) |
| `calibrate` | anywhere | Helio's bitrate setting that puts Moonlight's rate on the wire, for each mode, from a calibration series (`plans/calibrate.txt`) |
| `series-mac` | the client | A plan's runs, a number of times, each repetition starting one line later |
| `series-linux-mac` | the client | Helio-only Linux host suite (Series A, game clicks F, unrecorded, starts and idle) built on `run-linux-mac` and analyzed with `analyze` |
| `local-mac` | the client | The probe against the scene drawn on the client itself, with no stream: what the measurement takes by itself (the scene built on the client too) |
| `plans/` | | The series behind benchmarks.md, a run per line |
| `starts-mac`, `soak-mac` | the client | Starts and ends a stream N times; one stream for N minutes, read every minute |
| `rig`, `preflight` | the client | What both machines are and how they are set, read from them (versions, display modes, links, power, logging), saved in every run; and whether that is the rig a series names, checked before its first run |
| `impair`, `profiles/` | the client | A link that loses, delays or narrows, made in the Mac's network stack (dummynet) the same way for every stack; a profile per file. Needs a sudoers rule for `dnctl` and `pfctl` |
| `check-link`, `rtt` | the client | Known answers for the link: the wire-rate counter against iperf3, and each profile's loss, delay and capacity as measured; `rtt` times TCP connections to the host (a round trip each) |
| `analyze`, `analyze-soak`, `compare`, `report` | anywhere | A row of figures per run or medians per setting (click to frame, frames shown, hitches, freezes, damaged frames, wire rate, load); a soak's minutes; two settings' difference with a 95% interval; a series as benchmarks.md's tables |
| `test_tools.py` | anywhere | Known answers for `analyze` and `compare`: synthetic runs whose figures are known |
| `pi/clicker.py`, `pi/install-gadget` | a Raspberry Pi 5 | The Pi as the client's USB mouse, its LED lit with each click, for filming |
| `film-clicks` | anywhere | Click to photon from a film of an LED lit with each click (the Pi's, or the Caps Lock key's from `bench-probe film`) and the client's screen (FFmpeg) |

To set one up:

1. On the host: Helio Host with hosting on, Sunshine and Apollo installed,
   and an OpenSSH server. Copy `tools/bench/bench-host.ps1`,
   `tools/set-resolution.ps1` and `tools/bench/scene` into one folder,
   build the scene there, and make a `runs` folder beside them.
2. On the client: Helio and Moonlight in `/Applications`, each paired with
   the host (Moonlight with Sunshine and with Apollo, under a name for
   each), and the probe built:

   ```sh
   mkdir -p target/bench
   swiftc -O -o target/bench/bench-probe tools/bench/probe-mac/main.swift
   ```

   The program you start it from (the terminal) needs **Screen Recording**
   and **Accessibility** in **System Settings → Privacy & Security**.
3. Describe the bench in the environment, then run a plan and read it:

   ```sh
   export BENCH_HOST=192.168.1.20 BENCH_SSH="ssh user@192.168.1.20" BENCH_HOST_DIR='C:\path\to\bench'
   export BENCH_IFACE=en7 HELIO_HOST_NAME=gaming-pc MOONLIGHT_SUNSHINE=gaming-pc-sunshine MOONLIGHT_APOLLO=gaming-pc-apollo
   tools/bench/series-mac 5 runs/defaults < tools/bench/plans/defaults.txt
   tools/bench/analyze --table runs/defaults/*/
   tools/bench/compare runs/defaults/*-helio-2560x1440-120-44000-*/ -- runs/defaults/*-apollo-2560x1440-120-57000-*/
   ```

| Variable | Does |
|---|---|
| `BENCH_HOST` | The host's address, which Moonlight paired with; Helio dials it too (`--via`) |
| `BENCH_SSH` | A command that reaches the host's shell |
| `BENCH_HOST_DIR` | The host's folder from step 1 |
| `BENCH_IFACE` | The client's network interface to the host, whose bytes are counted |
| `HELIO_HOST_NAME`, `MOONLIGHT_SUNSHINE`, `MOONLIGHT_APOLLO` | The host's name in Helio, and in Moonlight for Sunshine and for Apollo |
| `BENCH_CLICKS`, `BENCH_SECONDS`, `BENCH_WARMUP` | Clicks a run (40), seconds each frame read takes (20), seconds after the stream starts before the first scene (5) |
| `BENCH_PHASES` | The scenes a run shows, of `flash,counter,noise` (all three), `unrecorded` (the counter scene with nothing recording the screen, so each client's own stats are read without ScreenCaptureKit), or `film`: the flash with `bench-probe film`, the Mac speaking `BENCH_FILM_CUE` before the clicks and "Stop filming" after |
| `BENCH_IMPAIR` | A profile of `profiles/` applied after the warm-up and cleared after the scenes |
| `BENCH_PROBE_SOURCE=window` | The probe captures only the client's full-screen window instead of the display |
| `BENCH_FLASH_FPS=1` | The flash scene draws every refresh, as a game does, instead of once per click |
| `BENCH_CAP=1` | The scenes that draw every refresh are capped at the stream's frame rate |
| `BENCH_SCENE_ARGS` | More arguments for the counter and noise scenes, commas between them: `--present,immediate,--heavy,1200` is a game that keeps the GPU busy |
| `BENCH_HOST_MODE`, `BENCH_HOST_MODE_AFTER` | The host monitor's mode for a run (`2560x1440@120`), and the one to put back after it |
| `BENCH_TAG` | In a plan, ends the run's folder name: it tells apart lines that differ only in their variables |
| `BENCH_HELIO` | Another build's `helio` for Helio's runs, to check against an older client (default: `/Applications/Helio.app`'s) |
| `BENCH_HELIO_KEEP_DISPLAYS=1` | Helio's runs stream with `--keep-host-displays`: the host's monitors stay on |

## Releases

A **version** is released by merging the change that sets it: the
workspace's version in `Cargo.toml` (`[workspace.package]`), which every
program has. When a push to `main` has a version with no `vVERSION` tag
yet, `.github/workflows/release.yml` builds the app, with the host's engine
inside it, on an Apple silicon and an Intel Mac, on Windows and on Linux:
one archive for each system and architecture, and Windows' installer. Once
they are signed, the same files become the website's downloads, then the
GitHub release `vVERSION`, whose text is `.github/release-notes/VERSION.md`,
and the workflow opens a pull request that brings the Homebrew cask,
`Casks/helio.rb`, to it (`tools/update-casks`); `brew upgrade` sees the release
once that is merged. The notes are written by hand and come with the change
that sets the version: CI fails that pull request without them, and the
workflow's first job stops without them. They are shown on GitHub, so their
links are full addresses. GitHub holds CI on a pull
request a workflow opened until it is approved: the workflow approves it, or
says on the pull request that it needs approving by hand.

No other push publishes anything. The website's downloads are the newest
released version, never `main`: one file per system stays up for as long as
a version lasts, which is how a file gathers SmartScreen's reputation
([Windows](platforms/windows.md#limits-and-known-issues)). A push that
changes `Cargo.toml` but not the version stops at the workflow's first job;
any other push starts no run.

The tag is made last, after the downloads. Until it exists, a release that
failed can be run again, by hand on `main`
(`gh workflow run release.yml --ref main`).

The website, [helio.mihaicristian.dev](https://helio.mihaicristian.dev), is not on
`main`: it lives on the `landing-page` branch, which is rebased on `main`
when it needs to be and never merged into it.

| Script | Makes |
|---|---|
| `tools/package-macos` | `Helio-VERSION-macos-ARCH.zip`: Helio.app, with the host inside it as a helper app, `Contents/Helpers/Helio Host.app` (`tools/build-helio-app`; `tools/sign-helio-app` signs the helper, then the app), and `helio`, the command line: `Contents/Resources/bin/helio`, a link to the app's program, the folder Settings > General names in `/etc/paths.d/helio`. `--stage-only` only builds, into `target/stage/Helio.app.zip`; `--from ZIP` only signs, notarizes and archives that, and runs no build |
| `tools/package-windows.ps1` | `Helio-VERSION-windows-x86_64-setup.exe`, the installer (`tools/windows/helio.iss`, Inno Setup 6.6 or newer): per user, no administrator, Helio in the Start menu and Settings > Apps, whose **Uninstall** turns hosting off first and takes `bin` off the user's `PATH` if Settings > General put it there; Helio's own update runs it again, silently. And `Helio-VERSION-windows-x86_64.zip`, the same files, unpacked: Helio.exe beside FFmpeg's DLLs and license and the host's engine, `helio-host.exe`; `bin\helio.exe`, the `helio` command (helio-app's `helio-console`, which runs `Helio.exe cli`). `-Sign` signs them all (below) |
| `tools/windows/test-install.ps1 -Setup FILE` | Not a package: installs the installer silently, turns hosting on, installs again (as a person does, then as Helio's update does, `/HELIOUPDATE`, which leaves the host's engine alone), uninstalls, and checks each step and that nothing is left; `-Signed` also verifies every signature, and `-UnsignedEngine` that the engine refuses an unsigned and a changed copy. As an administrator, for a user without Helio. CI runs it on each pull request, the release workflow on each package |
| `tools/linux/package` | `Helio-VERSION-linux-ARCH.tar.gz`: a folder with `helio-app`, `helio-host`, the host's unit `helio-host.service`, the launcher entry, its icon and `install.sh` (`tools/linux/install-release`; its `--uninstall` also removes the `~/.local/bin/helio` link Settings > General makes) |
| `tools/third-party-notices OUT [TARGET]` | `THIRD-PARTY-NOTICES.txt`, which every package holds: each crate built into the programs for that target, with the text of the license it is used under. The three scripts above run it (`tools/package-windows.ps1` runs its command itself), and `--from` and `-From` refuse a build without the file. It needs cargo-about at the version in `tools/notices/cargo-about.version`: `cargo install --locked cargo-about --version VERSION --features cli`. `tools/notices/about.toml` lists the licenses accepted, in the order of choice for a crate that offers several; one it does not list fails the run, so read that license before adding it |
| `tools/publish-downloads DIST` | The downloads: each archive at `https://download.helio.mihaicristian.dev/latest/Helio-OS-ARCH.EXT`, then `latest/SHA256SUMS` and `latest.json` (version, commit, sizes, checksums), in the Cloudflare R2 bucket `helio-downloads`, with the wrangler `tools/wrangler` locks (`npm ci`, no install scripts); last, the archives the previous `latest.json` listed and this one does not are deleted |

All of them build with `HELIO_RELEASE=1`, so the programs follow
releases, not `main`. With `HELIO_PROFILE=dev` the three packaging
scripts build the debug profile instead, which is how CI checks on every
pull request that the app still packages, the host inside it. The downloads keep their names from one version to the
next, so the website links them as they are and reads `latest.json` for
what they are. The workflow signs in to Cloudflare with the repository's
secret `CLOUDFLARE_API_TOKEN` (an API token with **Workers R2 Storage:
Edit**) and variable `CLOUDFLARE_ACCOUNT_ID`; by hand, `wrangler login` is
enough.

On Windows, `helio-host enable` checks the Authenticode signature of the engine
it copies to `C:\Program Files\Helio Host` before HelioHost runs it as SYSTEM.
A build with `--features require-signature` (`tools/package-windows.ps1
-RequireSignature`, the release workflow's whenever it signs) and
`HELIO_HOST_WINDOWS_PUBLISHER` set to the signing certificate's whole subject,
as `(Get-AuthenticodeSignature helio-host.exe).SignerCertificate.Subject` prints
it (`CN=…, O=…, L=…, S=…, C=…`), refuses an unsigned, changed or
otherwise-signed engine, including one whose certificate shares only the
common name; any other build only prints a warning. The feature does not
build without the publisher; a debug build never requires the
signature.

An MSVC build of `helio-host.exe` is linked with `/DEPENDENTLOADFLAG:0x800`
(`helio-host/build.rs`): the DLLs it imports load from System32 only, never from
beside it, which matters when `helio-host enable` runs elevated from a folder its
user can write to. A MinGW cross-build (`tools/xcheck-windows`) cannot set
this; use one for checks, not for an install.

To build the archives of a branch without publishing them, run the
workflow on it (`gh workflow run release.yml --ref BRANCH`): they are the
run's artifacts. Run on `main` with no new version, it also signs them all,
with the `release` environment's secrets, and publishes nothing: that checks
the secrets before a release needs them. To try the cask before a release, write it against the
local archives
(`CASKS_DIR=DIR tools/update-casks VERSION target/dist file://$PWD/target/dist`),
put it in a local tap (`brew tap-new`), and `brew install --cask
--appdir=DIR` from it.

On the runners the macOS app is built on one Mac of each architecture,
signed ad hoc and without secrets (`tools/package-macos --stage-only`),
and signed on another runner, where no build script of any dependency has
run: the job `macos-package`, in the environment `release`, on `main` only
(`tools/package-macos --from`). It signs the app with a Developer ID, the
helper inside it first, with the hardened runtime and a secure timestamp,
has Apple notarize it in one submission and staples the ticket, so macOS
opens it from a download. It takes the certificate and an App Store
Connect API key from five secrets of that environment
(`MACOS_CERTIFICATE_P12`, the certificate and its key in base64;
`MACOS_CERTIFICATE_PASSWORD`; `APPLE_API_KEY_P8`, `APPLE_API_KEY_ID`,
`APPLE_API_ISSUER`), and a release on `main` fails without them. By hand,
with the Developer ID in your keychain:

```sh
HELIO_SIGN_IDENTITY="Developer ID Application: NAME (TEAMID)" \
APPLE_API_KEY_PATH=path/to/AuthKey_KEYID.p8 APPLE_API_KEY_ID=KEYID APPLE_API_ISSUER=ISSUER \
tools/package-macos
```

Without the API key the app is signed but not notarized; without
`HELIO_SIGN_IDENTITY` it is signed as a development build is (below).

`main` takes changes only through pull requests: work on a branch, push it,
and open one (`gh pr create`). They merge by rebase, the only method the
repository allows (`gh pr merge --rebase`), with their conversations
resolved.

A ruleset keeps `v*` tags from being moved or deleted once they are made, for
administrators too: a release that went wrong gets a new version, not the same
tag again. It cannot keep others from making one: on a personal account's
repository, GitHub takes no GitHub Actions bypass, which the release workflow
would need.

### Windows signing

The Windows programs are signed with a Certum open-source code-signing
certificate, whose key stays in Certum's cloud (SimplySign; every new
certificate's key must stay with its issuer, in a hardware module or the
issuer's cloud, and Microsoft's Artifact Signing issues to individuals only
in the US and Canada). [ssign](https://docs.rs/ssign), an unofficial client
for SimplySign's API pinned at 0.1.8, signs them on the runner:
`tools/package-windows.ps1 -Sign` signs every `.exe` and `.dll` it ships,
FFmpeg's included (Smart App Control may block an unsigned DLL), then
builds the zip and the installer from the signed files and has Inno
Setup sign the installer, its uninstaller and the uninstaller's copies of
itself (helio.iss's `SignTool=ssign`). Every signature is timestamped
(Certum's timestamp authority, ssign's default).

The release workflow builds on one runner and signs and packages on
another, where no build script of any dependency has run: the job
`windows-package`, in the environment `release`, on `main` only. It needs,
once:

1. **Settings → Environments → `release`**: deployment branches `main`
   only, and required reviewers if every signing run should wait for one.
2. Its secrets `CERTUM_EMAIL` (the SimplySign account) and `CERTUM_OTP`
   (the TOTP seed behind its authenticator: base32, or the whole
   `otpauth://` URI). The seed signs as you for as long as it is valid:
   keep it nowhere else, and issue a new one in SimplySign if it leaks.
3. The repository variable `HELIO_HOST_WINDOWS_PUBLISHER`: the
   certificate's subject, exactly. A signing run without it fails and
   prints the subject to copy; a run with it but without the secrets fails
   too, since its engine would refuse itself.

The certificate, from Certum Code Signing 2021 CA, is valid until 5 November
2027, and its subject is
`CN=Open Source Developer Farcaș Mihai-Cristian, O=Open Source Developer, L=Alba Iulia, S=Alba, C=RO`.
Its `ș` is U+0219: typed by hand it easily becomes `ş`, U+015F, a different
subject, so copy it from the certificate or from the run. Certum's rules for
this kind of certificate
([required documents](https://www.support.certum.eu/en/required-documents/)):
it is issued to a person only, "Open Source Developer" goes into its name and
organization, and it is revoked if it signs software distributed commercially.

Replacing it needs care. The signatures already made stay valid, by their
timestamps. But each build compares the whole subject, so every installed copy
refuses an update signed under another one, a different town included, and the
people using them have to install the next version by hand. Keep the subject
when renewing, and say in the release if it could not be kept. Changing the
certificate also affects the publisher's reputation with SmartScreen
([Windows](platforms/windows.md#limits-and-known-issues)).

With neither the secrets nor the variable, the Windows release is unsigned
and its run says so. Signed, the run checks with `signtool verify /pa /v`
every signature and its timestamp, and that the engine refuses an
unsigned copy of itself and a signed copy changed after signing
(`tools/windows/test-install.ps1`). By hand, with a code from the
authenticator rather than the seed:

```powershell
$env:CERTUM_EMAIL = 'you@example.com'; $env:CERTUM_TOKEN = '123456'
powershell -ExecutionPolicy Bypass -File tools\package-windows.ps1 -Sign
```

To try the signature check without Certum, in a VM: a self-signed
certificate (`New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=Helio
Test Signing' -CertStoreLocation Cert:\LocalMachine\My`), trusted in the
VM's `Root` and `TrustedPublisher` stores, a build with
`HELIO_HOST_WINDOWS_PUBLISHER='CN=Helio Test Signing'` and
`-RequireSignature`, and `SSIGN` naming a script that takes ssign's
command line (`-n NAME -u URL FILES`) and signs with `signtool sign /sm
/sha1 THUMBPRINT /fd sha256 /tr TIMESTAMP_URL /td sha256`. Then
`test-install.ps1 -Signed -UnsignedEngine` with the engine as built.

The same variable makes Helio's own update require it
(`helio-update/src/install/authenticode.rs`): a build given
`HELIO_HOST_WINDOWS_PUBLISHER` runs a newer release's installer only if it
carries a valid signature by that subject, so the first signed release
is the one from which every Windows update is checked for its publisher.

### Release signing

Every package of a release is signed with the release key, in minisign's
format, and Helio's own update installs nothing without that signature
(`helio-update/src/signature.rs`, on every system). The key's public half
is `helio-update/release-signing.pub`, built into Helio. The signature's
trusted comment names the package's file
(`file:Helio-1.0.1-linux-x86_64.tar.gz`), and the update requires that
name, so an older package, or another system's, cannot pass for the one
offered. GitHub's SHA-256 says only that a file is the one uploaded; on
Linux the release key's signature is the only check of who made it.

The release workflow's `sign` job signs every package after the builds and
before anything is published, on `main` only, in the environment
`release`. It runs no build, and the job that writes the release never
holds the key. It needs two secrets of the environment, once:

1. `MINISIGN_SECRET_KEY`: the secret key file as `minisign -G` wrote it
   (`gh secret set MINISIGN_SECRET_KEY --env release < KEYFILE`).
2. `MINISIGN_PASSWORD`: that file's password (`gh secret set
   MINISIGN_PASSWORD --env release`, which asks for it).

Without them a push to `main` publishes nothing. The job checks each
signature against `release-signing.pub`, so a secret that is not that
key's pair fails there rather than in every update. A copy of Helio
trusts only the key it was built with, so after a new pair (`minisign -G
-p helio-update/release-signing.pub -s KEYFILE`, and the secrets set
again) the copies built before it no longer update themselves: their
users download the next release by hand. Keep a copy of the secret key
and its password outside GitHub, and replace the pair only if it leaks.

### Checking an update

`cargo test -p helio-update --test fake_release` serves a fake latest
release from this computer through `HELIO_UPDATE_API`, with this system's
package signed with a key made for the test, and has a 1.0.0 build given
that key download, check and put it in place in a folder of the test's
(`install::rehearse`). A changed package, one without a signature or
signed with another key, one served from another server, and the release
the build already is, are refused.
On a Mac, with a Developer ID identity in the keychain,
`HELIO_TEST_DEVELOPER_ID="Developer ID Application: …" cargo test -p
helio-update --test fake_release -- --ignored` also installs one signed by
the same team and refuses one signed ad hoc.

By hand, on each system, an installed release updates to a fake newer
one:

1. Make a test key without a password: `minisign -G -W -p test.pub -s
   test.key`.
2. Build twice with `HELIO_RELEASE=1` and `HELIO_RELEASE_KEY` set to
   test.pub's key line (its second), the workspace's version set to, say,
   1.0.0 and then 1.0.1 (put it back after): `tools/build-helio-app` with
   `HELIO_SIGN_IDENTITY` a Developer ID (macOS; zip the second with `ditto
   -c -k --keepParent`), `tools/package-windows.ps1`, `tools/linux/package`
   (`HELIO_PROFILE=dev` is quicker).
3. Install the first as the downloads install it, turn hosting on, pair
   something.
4. Sign the second's package as the release does, `minisign -S -s test.key
   -m PACKAGE -t file:NAME` (NAME is PACKAGE's file name), lay both out as
   a release, and serve it: `tools/fake-release http://ADDRESS:8080 DIR
   1.0.1 PACKAGE PACKAGE.minisig`, then `python3 -m http.server 8080 --bind
   ADDRESS --directory DIR`.
5. Start the installed Helio with `HELIO_UPDATE_API=http://ADDRESS:8080`
   and `HELIO_UI_DEMO=install` (as **Install and Restart**). It opens
   again as 1.0.1; the host, while hosting is on, restarts on the new
   engine; pairings and settings stay. To see a refusal, change the
   package in DIR after `fake-release` listed it, leave out its
   `.minisig`, or serve one signed by someone else.

On Windows, the installer's signature is checked without Certum the way
the engine's is above: build with `HELIO_HOST_WINDOWS_PUBLISHER='CN=Helio
Test Signing'` and `-RequireSignature` (`-StageOnly`), sign every program
in the stage folder and, after Inno Setup, the installer with the test
certificate (`Set-AuthenticodeSignature -TimestampServer
http://timestamp.digicert.com`), in a VM that trusts it. A second
self-signed certificate, trusted as well, signs the installer that must be
refused for its publisher; an unsigned one and a signed one changed after
signing (a byte of its DOS stub) are refused too. With hosting on, Windows
asks when the update starts; answering in a VM from a Mac:
`osascript -e 'tell application "UTM" to input keystroke (virtual machine
"NAME") text "y" with modifiers {option}'` (Alt+Y; Alt+N for No).

## Benchmarks and fuzzing

`cargo bench -p helio-proto`, `-p helio-transport` and
`-p helio-decode` run the Criterion benchmarks; the results and what the
end-to-end numbers are live in [benchmarks.md](benchmarks.md).

The protocol parsers that read network input are fuzzed (cargo-fuzz,
nightly Rust):

```sh
cd helio-proto/fuzz
cargo +nightly fuzz run depacketize   # also: control, input
```

The fuzz crate is not in the workspace, so `cargo build` and `cargo check`
leave it out. CI builds it, on Linux, and runs none of it. To build it
yourself after changing a fuzzed parser:

```sh
cargo check --manifest-path helio-proto/fuzz/Cargo.toml --bins
```

[verification.md](verification.md#fuzzing) lists what the targets cover and
what they do not.

## The website

`site/` is Helio's website, built with [Astro](https://astro.build) (Node
22.12 or newer): the landing page, and the documentation. It reads the
repository rather than copies of it: the UI's icons in
`helio-ui/assets/icons/`, and this documentation, which it serves at
`/docs/`. `src/lib/docs.mjs` lists the pages, in the groups
[docs/README.md](README.md) uses: `README.md` as `/docs/`, every page in
`docs/` and `docs/platforms/` at its name (`/docs/platforms/windows/`), and
`AGENTS.md`, `CONTRIBUTING.md` and `SECURITY.md`. A new page in `docs/`
gets a line there too; the site's tests fail without it. A link between
pages stays on the site, its `#anchor` kept, and one to any other file in
the repository goes to that file on GitHub. Pictures next to the Markdown
are Astro's to size, and code is shown without highlighting, in the page's
colours.

The documentation has a search, the field above its list of pages (or ⌘K
on a Mac, Ctrl+K elsewhere), whose results drop down under it as you type:
`npm run build` runs [Pagefind](https://pagefind.app) after Astro, which
indexes the text of each page of the documentation (its article is
`data-pagefind-body`, so the landing page and the lists beside the text
stay out) into `dist/pagefind/`. The page loads it from there the first
time the field is reached, and fetches only the parts of the index a
search needs (`src/components/Search.astro`). `npm run dev` builds no index:
try the search with `npm run build` and `npm run preview`.

Its downloads are the newest released version ([Releases](#releases)): the
page links their fixed names (`src/lib/downloads.ts`), and the build writes
in `latest.json`'s version, sizes and commit (`src/lib/release.ts`), so the
hero's Download button and the download card do not move as the page loads.
On a supported desktop system whose build is available, the hero's Download
button starts that download directly; without script, on an unknown system
or phone, or when that build is missing, it falls back to `#install`. As it
loads, the page reads `latest.json` again and updates both the card and the
hero button only for a newer release; a build that cannot read it leaves
them to the page.
The GitHub button in the header shows the repository's stars: the build
reads them from GitHub's API (`src/lib/stars.ts`, with the workflow's
token; a build that cannot reach GitHub leaves the button without a count)
and the page refreshes them as it loads, at most once an hour per browser.

The site lives on the `landing-page` branch only, rebased on `main` and
never merged into it. Each push to that branch that changes `site/` or the
icons runs `.github/workflows/site.yml`, which builds the site and deploys
it with wrangler to the Cloudflare Worker `helio-site`
(`site/wrangler.jsonc`): static assets only, at
[helio.mihaicristian.dev](https://helio.mihaicristian.dev), a custom
domain whose DNS record the Worker owns. The workflow signs in with the
repository's secret `CLOUDFLARE_SITE_TOKEN`, an API token from the **Edit
Cloudflare Workers** template for the account and the zone
`mihaicristian.dev`. The documentation it serves is the documentation of
the commit it was built from.

```sh
cd site
npm install
npm run dev       # http://localhost:4321, reloading as you edit
npm run build     # astro check, the site in site/dist/, then its search index
npm run preview   # serves site/dist/
npm test          # builds the site, then checks it (tests/keyboard.test.mjs)
npx wrangler deploy   # after a build: deploys site/dist/, as the workflow does
```

`SITE_URL` (default `https://helio.mihaicristian.dev`) and `BASE_PATH`
(default `/`) set the deployment URL and path. The canonical URL,
link-preview image URLs, software structured data, `robots.txt` and
`sitemap.xml` all use that deployment URL. The sitemap lists the landing
page and every page of the documentation, without section anchors or a
build-time last-modified date. Preview deployments should use their host's
indexing controls to keep previews out of search results.

`npm test` checks, on the built site, the landing page's keyboard order,
its downloads for each system and on phones, the star count, and that every
page of the documentation is built, listed beside the others and in the
sitemap, that each of its links leads to a page and a section that
exist, and that the search index holds every page of it and nothing else. It runs in a simulated DOM (happy-dom), not a browser: rendering and
screen readers are checked by hand.

What it shows is made from the app, by scripts in `site/scripts/`:

| Script | Makes |
|---|---|
| `capture-hero.sh` | The pictures of the app in `src/assets/hero/`, 2700x1800, each a window over a desktop's default wallpaper as macOS composites it: the hero's real stream and its host's **This computer → Overview**, each made a whole screen (a MacBook's menu bar and Dock, Windows 11's taskbar; `hero/screens.html`) for the devices the page draws round them, and for the cards the Hosts page (`hosts-sample`), an agent's session and **This computer → Devices**. Then the window alone, cut from the cards' three (`crop-windows.mjs`). The script's header says how each is made; `hero/` holds what runs there. |
| `crop-windows.mjs` | The window alone from each picture in `src/assets/hero/`, into `src/assets/windows/`, for the sections' cards. |
| `og-card.html` | The link preview, `public/og.jpg`: the hero's title beside its pair, the PC's monitor and the MacBook drawn with Hero.astro's CSS round the hero's two pictures. Any headless browser renders it at 1200x630. |

The pictures name no version: under `HELIO_UI_DEMO` the window leaves it
out, and the install section is the one place the site says it, from
`latest.json`. The agent's session (`src/assets/windows/agent.webp`) shows
a real screenshot of a Windows desktop holding the files it talks about
(`hero/windows/agentshot.ps1`). `src/assets/helio.svg` and
`public/favicon.svg` are the site's `helio.svg` from `make-icon`
([Assets](#assets)).

The landing page's colours are the logo's: its ink and the app's five
accent blues (`helio-ui/src/theme.rs`), and nothing else
(`src/styles/global.css`). Every figure on it is one from
[benchmarks.md](benchmarks.md), with the conditions it was measured under,
and lives in `src/lib/facts.ts` with where it comes from. When a figure
there changes, change it on the page too.

## Assets

- The app's icon has one source, `helio-app/assets/icon.svg`: a lowercase h
  on Apple's icon grid. `cargo run -p helio-app --example make-icon --
  OUTDIR` draws every other icon from it: the macOS iconset (`AppIcon`, for
  the app and Helio Host's helper alike), the Windows `.ico`, the Linux
  icon theme's sizes (`hicolor/`, which a Linux panel's tray icon also
  shows), the host's menu bar mark (`tray.png`, `tray@2x.png`), the h alone for the welcome page (`mark.svg`, tinted with
  the text's colour) and the site's `helio.svg` (favicon and logo, for the
  `landing-page` branch). Everything but the iconset and the site's file is
  committed in `helio-app/assets/`; after changing the source, refresh it
  with `cp -R OUTDIR/assets/. helio-app/assets/`. `tools/build-helio-app`
  draws the iconset again when the source or the example changes.
- The UI's icons are SVG files in `helio-ui/assets/icons/`, 24×24 with
  1.75 pt round strokes in `currentColor`, embedded in the binary.
- `helio-decode/tests/fixtures/testsrc.h264` is the known stream the
  decoder tests use (regenerate it with the FFmpeg command at the top of
  `helio-decode/tests/decode_known_stream.rs`).
