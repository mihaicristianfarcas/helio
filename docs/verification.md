# How it's built and verified

What stands behind Helio, and what does not, so you can decide how far to
trust it. The counts of commits, pull requests and tests here were taken at
commit `f67defb` on 2026-12-06.

## Built with AI coding agents

Helio is written with AI coding agents, under the rules in
[AGENTS.md](../AGENTS.md): how code, comments, documentation and commits are
written, what has to be measured, what has to stay private. The history
shows it: 360 of the 379 commits on `main` that no bot made, merges aside,
carry a `Co-Authored-By` line naming Claude; the other 19 carry no such
line.

## How changes are reviewed

Every change reaches `main` through a pull request. A review agent checks
it, then the maintainer reads it, and it merges once CI passes.

GitHub enforces the pull request and four of the CI checks below
(Formatting, macOS, Windows and Linux), for administrators too. A pull request merges by rebase only, with its
conversations resolved, so `main`'s history is linear, and `main` takes no
force push or deletion. GitHub does not enforce the review: branch
protection asks for no approvals, and the reviews happen outside GitHub, so
none of the 98 merged pull requests shows one.

The rest of what protects a release:

| What | Rule |
|---|---|
| Actions | Only GitHub's own and `Swatinem/rust-cache` may run, each pinned to a commit |
| Inputs of the Windows release | FFmpeg's build is one fixed BtbN build, copied into a pre-release of this repository so it outlives BtbN's pruning, and checked against a SHA-256 before it is unpacked (`tools/windows/ffmpeg-ci.ps1`), as ViGEmBus's installer is |
| The downloads' upload, which holds the Cloudflare token | wrangler and each of its dependencies at the version and digest `tools/wrangler/package-lock.json` locks, installed without their install scripts |
| Version tags | Once made, a `v*` tag cannot be moved or deleted |
| The `release` environment, with the macOS and Windows signing secrets and the release key | Deploys from `main` only |
| Signing the apps | Each app is built on one runner and signed on another, where none of Helio's dependencies is built: `macos-package` runs no cargo, `windows-package` builds only ssign |
| Packages | Each signed with the release key in a job that runs no build (`sign`); Helio's own update installs none without that signature ([development.md](development.md#release-signing)) |
| Secrets in a push | Secret scanning and push protection are on |
| Vulnerable dependencies | Dependabot alerts are on |

## How changes are tested

### CI

CI runs on every pull request and on `main` after each merge
([ci.yml](../.github/workflows/ci.yml)):

| Check | Runner | What it does |
|---|---|---|
| Formatting | `ubuntu-latest` | `cargo fmt --all -- --check`, and that a version with no tag yet has its release notes |
| Advisories | `ubuntu-latest` | `cargo audit` (cargo-audit 0.22.2, installed with `--locked`): `Cargo.lock` against the [RustSec](https://rustsec.org) advisory database as it stands that day. A known vulnerability fails it; unmaintained, unsound and yanked crates are listed, not failed |
| macOS | `macos-15`, Apple silicon | clippy with warnings as errors, the tests, and the app packaged with the host, `helio` and the crates' licenses inside it. A dependency under a license `tools/notices/about.toml` does not list stops the packaging |
| Windows | `windows-latest`, x64 | The same, and the installer run for real: install, turn hosting on, install again, uninstall, each step checked. The drivers must be as they were afterwards; a driver the runner refuses is reported in the log, not a failure |
| Linux | `ubuntu-24.04`, x86_64 | The same as macOS, the host's crate on its own, and the fuzz targets built |

The release workflow ([release.yml](../.github/workflows/release.yml)) runs
for each new version, not for each merge. It also builds for Intel Macs. It
signs and notarizes the macOS apps, signs the Windows programs, and runs the
same installer test on each Windows package. Run by hand on `main` with no new
version, it does all of that and publishes nothing.

### The tests

The workspace has 906 test functions, and each system runs the ones that
apply to it (CI's run of `f67defb`):

| System | Passed | Ignored | Failed |
|---|---|---|---|
| macOS | 784 | 2 | 0 |
| Windows | 817 | 6 | 0 |
| Linux | 780 | 3 | 0 |

To count them:

```sh
git grep -E '^[[:space:]]*#\[(tokio::)?test\]' -- 'helio-*/*.rs' ':!helio-proto/fuzz' | wc -l
```

The 9 ignored tests need something a CI runner lacks: SudoVDA (5), a KDE
Plasma session (2), a Mac with an AV1 decoder (1), a Developer ID
identity (1).

### Beyond the unit tests

| What | Does |
|---|---|
| `tools/linux/loopback-test` | Streams a Linux host to a Linux client in a container, with scripted input and a tone |
| `tools/linux/virtual-display-test` | GNOME's virtual display in a headless mutter |
| [Test hooks](development.md#test-hooks) | Script input and impair the link, on real machines: loss, bursts, blackouts, lost handshakes |
| `HELIO_UI_DEMO` | Drives the window and saves screenshots ([ui.md](ui.md#checking-it-without-clicking)) |
| [Benchmarks](benchmarks.md) | Criterion benchmarks of the data path, and real streams, each with its conditions |

### Not in CI

These run by hand, when a change needs them, so a pull request's green
checks say nothing about them:

- the 9 ignored tests;
- running the fuzz targets: CI only builds them;
- the loopback and virtual display tests;
- the UI screenshots;
- a real stream between real machines;
- anything on an Intel Mac, which the release workflow builds and notarizes
  but runs no test on;
- Helio's minimum Rust version, 1.96: CI builds with the current stable
  Rust.

## Fuzzing

The parsers that read the stream's network input first have
[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) targets, in
`helio-proto/fuzz`. Each ran for two minutes without a crash, at commit
`c2e75ab` on 2026-10-30, on an Apple silicon Mac with rustc 1.99.0 and no
sanitizer (`cargo fuzz run -s none`):

| Target | Parser | Runs |
|---|---|---|
| `depacketize` | Video datagrams: `Header::decode` and reassembly (`Reassembler::push`) | 425,148 |
| `control` | Control messages (`Control::decode`) | 183,799,658 |
| `input` | Input packets (`input::decode`) | 176,793,828 |
| `clip` | Clipboard messages and copies (`clip::decode`, `clip::decode_items`) | 15,395,693, in one minute rather than two |

Other parsers of network input have no target, and rest on unit tests and
bounds checks: audio datagrams (`helio-proto/src/audio.rs`), pairing messages
(`helio-pairing/src/pair.rs`), STUN replies (`helio-nat/src/stun.rs`) and
rendezvous records (`helio-nat/src/rendezvous.rs`). The DHT's own messages
are parsed by the `mainline` crate, which no target covers; CI's
advisories check watches it with every other dependency.

## What is and isn't verified

Each platform's page has the detail, with its measurements:
[macOS](platforms/macos.md), [Windows](platforms/windows.md),
[Linux](platforms/linux.md).

| | Verified | Not verified |
|---|---|---|
| macOS client | A 14" MacBook Pro with an M4 Pro, on macOS 26 and 27: the figures in [benchmarks.md](benchmarks.md), HDR and 4:4:4 from a Windows host | Intel Macs; a 59.94 Hz display |
| macOS host | The same Mac, client and host on one machine: loss recovery, restarts, HDR, 5.1 and 7.1 through BlackHole 16ch. A macOS 26.6 virtual machine on it, streamed to it: [the release's checks](#the-releases-own-checks) | Intel Macs; a Mac host streamed by another real Mac |
| Windows host | Windows 11 25H2 with an RTX 3070 Ti and SudoVDA: the same figures, long sessions under injected loss, controllers, Wake-on-LAN. Without NVENC or SudoVDA, in a Windows 11 24H2 Arm virtual machine: a still desktop, and keyboard, mouse and a controller from a Mac ([the release's checks](#the-releases-own-checks)). Installing and removing the drivers: on GitHub's x64 runner | AV1 encoding (that GPU has none); a real AMD or Intel GPU; motion at a full frame rate in software |
| Windows client | Streaming the same PC, on Windows 11 25H2. A PC with no video decoder, in a virtual machine: the stream ends with the reason | Keyboard, mouse and controllers streaming another machine; on-glass timing on a real monitor |
| Windows signing | The first signed build: its signatures and the engine's refusals on GitHub's x64 runner; installing over a host with hosting on, through SmartScreen and UAC, on Windows 11 25H2 ([Windows](platforms/windows.md#helio-the-client)). Helio's own update to the signed 0.10.0, with hosting on, in a virtual machine | An update from one signed version to the next; UAC's prompt during an update; a browser's own download warning; Smart App Control turned on |
| Linux client | An Ubuntu 24.04 container: Linux to Linux, and a Windows host over a VPN. Ubuntu 24.04 Arm virtual machines, streaming a Linux, a macOS and a Windows host: [the release's checks](#the-releases-own-checks) | Real hardware: VA-API, controllers, a real compositor, keyboard and mouse through the window |
| Linux host | The container, with X11 and the portal in a nested GNOME. Ubuntu 24.04 Arm virtual machines, streamed to a Linux client and to a Mac: [the release's checks](#the-releases-own-checks). GNOME's virtual display on headless mutter 46 and 50. KDE's on Plasma 6.6.4 in a virtual machine, with whole streams to a Linux client and a Mac | Real hardware: VA-API, NVENC. GNOME with real monitors; the wheel under Wayland; wlroots desktops; sharing the clipboard from a KDE host |

Feature by feature, against Moonlight + Sunshine/Apollo:
[parity.md](parity.md). What Helio does not do:
[known limitations](../README.md#known-limitations).

### The release's own checks

The build the release is made from was checked on 2026-12-06 and 07 in
virtual machines on the Mac above (macOS 27.2.1), with that Mac as the
client: `main` at `f67defb` with macOS 26 and Windows 11 as its minimums,
built with `tools/package-macos` (signed with the Developer ID, not
notarized) and `tools/package-windows.ps1` (in the Windows virtual machine,
not signed). Where a row says so, it also had the decoder fixes of
[#108](https://github.com/mihaicristianfarcas/helio/pull/108), the Linux
clipboard fix of [#110](https://github.com/mihaicristianfarcas/helio/pull/110)
or the macOS host's keyframe after a dropout,
[#111](https://github.com/mihaicristianfarcas/helio/pull/111). Streams
ran with the statistics on, each with data folders of its own
(`HELIO_DATA_DIR`); those to the Mac with no sound, so as to leave its
speakers alone, and with `--no-clipboard` except in the Mac's clipboard
checks at the end.

**macOS 26.6 host** (tart; Helio 0.10.0 from Homebrew, then the release's
build):

| Check | How | Result |
|---|---|---|
| Homebrew | `brew install --cask mihaicristianfarcas/helio/helio` | Installed the published 0.10.0 |
| First run | Setup, hosting turned on, then Screen Recording and Accessibility allowed in System Settings | Setup ran to the end; both permission rows showed each one allowed once its switch was on |
| Pairing | `helio pair` from the Mac, with the host's PIN | Paired |
| A stream | 1280x800, HEVC, 60 fps asked for | 55–59 fps, no loss, 0.5 ms round trip, `host_ms` (capture to the network) about 7 ms; text typed on the Mac arrived |
| Loss | `HELIO_TEST_LOSS=5:3` (5% in bursts of 3) for 20 s | 49–57 fps; no IDR asked for |
| A 3 s blackout | `HELIO_TEST_BLACKOUT=8:3` on the client | The host refreshed from a frame the client never had. The Mac's picture stayed frozen; with #108 it asked for an IDR 13–15 ms after, and the next second showed 56 frames. A Linux client's picture stayed grey where the screen did not change, until the session ended. With #111 the host sends a keyframe: both clients decoded 56 frames the next second, the picture whole |
| An agent | qwen3-vl:4b through Ollama ([ai-agents.md](ai-agents.md#status)) | Took a screenshot, named the window in front, typed into it |
| Update | **Install and Restart** in a build of `main` labelled 0.9.99, to the published 0.10.0 | About 5 s to the new Helio; pairings kept |

**Windows 11 Pro 24H2 Arm64 host** (UTM; the x64 build under Windows'
emulation; VirtIO graphics, so no NVENC, no SudoVDA and no video decoder):

| Check | How | Result |
|---|---|---|
| Install | The release's installer, `/VERYSILENT` | Installed; hosting on runs `HelioHost` as a service |
| First run | Setup, as client and host | Ran to the end |
| A stream | To the Mac, H.264 in software | 12–21 fps of a still desktop, no loss, 0.5–1.7 ms round trip |
| Input from the Mac | `HELIO_TEST_INPUT`: typed text, a click, a controller's buttons and sticks | The text arrived as typed, the click moved the focus, and the virtual pad's XInput state was what was sent |
| A 3 s blackout | `HELIO_TEST_BLACKOUT=8:3` on the Mac | Back within the second: the software encoder answers a loss with a keyframe |
| Update | **Install and Restart** in a build labelled 0.9.99, to the signed 0.10.0, with hosting on and UAC set to elevate without asking | The installer ran in about 13 s; the new engine went to Program Files and `HelioHost` restarted on it; every signature valid; pairings kept |
| No video decoder | `helio stream` from the virtual machine to its own host | With #108, the stream ends at once with "Cannot decode H.264: this PC's graphics have no video decoder Helio can use" |

**Ubuntu 24.04 Arm hosts and clients** (Lima; X11 on Xvfb, with a scene
of moving boxes that logs the input it receives; debug builds of the same
code; H.264 encoded and decoded in software by FFmpeg). Two virtual
machines reach each other only through Lima's forwarded ports, so the
stream between them went through the Mac's loopback:

| Check | How | Result |
|---|---|---|
| Loopback | `tools/linux/loopback-test`, in one virtual machine | 59–61 fps, no loss, `host_ms` 4.9; the click, keys, "Hé!" and the wheel reached the scene; the host's 440 Hz tone, about 95 audio packets a second, played on the client |
| Loss | The same, `HELIO_TEST_LOSS=5:3` for 15 s | 45–61 fps decoded; 18 frames lost, each recovered (16 recoveries) |
| A blackout | The same, `HELIO_TEST_BLACKOUT=6:3` (both ends read it, so the stream went dark twice) | 59–61 fps within the second after each |
| A Linux host to the Mac | 1280x720, H.264, scripted input from the Mac | 60 fps decoded, 0.3–0.5 ms round trip, `host_ms` about 6.2; the click, keys and "Hé!" reached the scene. The Mac's lid was closed, so it presented no frame |
| Between two machines | A Linux host in one virtual machine, a Linux client in the other | 59–61 fps, 0.4–0.5 ms round trip; the tone, about 200 audio packets a second, played on the client's null sink |
| The clipboard | Between the two, copied and read with `xclip` | What the client held as it connected, text copied on either side and an 8x8 PNG copied on the host arrived. A file copied on either side arrived with [#110](https://github.com/mihaicristianfarcas/helio/pull/110); without it, a file in a standard (`\r\n`) list was refused |

**The Linux client to the macOS and Windows hosts above.** The Mac's
virtual machines cannot reach one another, so the client's UDP went to a
relay on its own loopback, which carried it over SSH to the host's virtual
machine and handed it to the host there (`127.0.0.1` on both ends). The
relay adds its own delay to the round trips below. The macOS host ran
0.10.0 for the first stream, then the release's build with #111; the
client, as above, with #110:

| Check | How | Result |
|---|---|---|
| The macOS host | 1280x800, HEVC decoded in software | 55–57 fps, no loss, 0.7–1.1 ms round trip, `host_ms` 6.6–7.5 |
| Loss | `HELIO_TEST_LOSS=5:3` for 15 s | 54–58 fps; 7 losses, the 5 after the first second repaired by refreshes, the 2 in it by keyframes |
| Input to the Mac | `HELIO_TEST_INPUT`: a click in a TextEdit document, "Hé from Linux!", Enter, the keys a and b | The document read "Hé from Linux!" and, on the next line, "Ab" (TextEdit capitalizes a line's first letter) |
| The clipboard with the Mac | `xclip` on the client, `pbcopy`, `pbpaste` and AppleScript on the host | All six arrived: what the client held as it connected, text copied on either side, a file copied on either side, an 8x8 PNG copied on the host |
| Sound from the Mac | A system sound played with `afplay` on the host mid-stream | The client played the stream; its level was 0 before the sound, 0.37 in the second it played, and 0.0007 in the next |
| The Windows host | H.264 in software | 11–13 fps of a still desktop, no loss, 2.3–4.0 ms round trip |
| Input to Windows | "Hé from Linux!" and Enter, typed into a PowerShell prompt that saves its line | The file holds "Hé from Linux!", in UTF-8 |
| The clipboard with Windows | `xclip` on the client; `Get-Clipboard` and `Set-Clipboard` run in the desktop session | All five arrived: what the client held as it connected, text copied on either side, a file copied on either side |

**The Mac as a client, with the clipboard shared.** The release's build,
made with `tools/package-macos` and signed with the Developer ID, streamed
each host above at 1280x800 with no sound. On the Mac, copies were made and
read with `pbcopy`, `pbpaste` and AppleScript; each was read on the other
side 4–5 s after it was made. Seven copies to each host: what the Mac held
as it connected, and text, a file and an 8x8 picture, each copied on either
side:

| Host | Copied and read there with | Result |
|---|---|---|
| The macOS host (the release's build with #111) | `pbcopy`, `pbpaste` and AppleScript | All seven arrived |
| The Windows host (the release's build) | `Get-Clipboard`, `Set-Clipboard` and Windows Forms, run in the desktop session | All seven arrived, with UTM's clipboard agent (`vdservice`) stopped. With it running, UTM copies the Mac's clipboard into Windows by itself: of a file, it gave Windows only the file's icon, which took the place of the file Helio had delivered |
| The Linux host (a debug build with #110 and #111) | `xclip`, on Xvfb | All seven arrived |

Not run for this release: Linux on real hardware (VA-API, a real
compositor, Wayland's clipboard); sound on the Mac as a client (left
alone, as above); a Windows client streaming another machine (its virtual machine has no
video decoder); sound from a Windows host (its virtual machine has no
sound device); HDR; NVENC or any real GPU; Intel Macs; the figures in
[benchmarks.md](benchmarks.md), which are Helio 0.10.0's.

## Not audited

Helio has not been externally audited: not its code, not its pairing, not
its tunnel. [SECURITY.md](../SECURITY.md) sets out its security model, and
what is out of scope.

## Reporting

Report a security problem privately, as [SECURITY.md](../SECURITY.md) says.
Anything else goes in an
[issue](https://github.com/mihaicristianfarcas/helio/issues/new/choose).
