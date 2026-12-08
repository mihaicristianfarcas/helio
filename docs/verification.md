# How it's built and verified

What stands behind Helio, and what does not, so you can decide how far to
trust it. The counts of commits and pull requests here were taken at commit
`b56c3f0` on 2026-12-08, and the CI test counts from run `48129242652` at
`0b2deea` (the last code change).

## Built with AI coding agents

Helio is written with AI coding agents, under the rules in
[AGENTS.md](../AGENTS.md): how code, comments, documentation and commits are
written, what has to be measured, what has to stay private. The history
shows it: 372 of the 397 commits on `main` that no bot made, merges aside,
carry a `Co-Authored-By` line naming Claude; the other 25 carry no such
line.

## How changes are reviewed

Every change reaches `main` through a pull request. A review agent checks
it, then the maintainer reads it, and it merges once CI passes.

GitHub enforces the pull request and four of the CI checks below
(Formatting, macOS, Windows and Linux), for administrators too. A pull request merges by rebase only, with its
conversations resolved, so `main`'s history is linear, and `main` takes no
force push or deletion. GitHub does not enforce the review: branch
protection asks for no approvals, and the reviews happen outside GitHub, so
none of the 103 merged pull requests shows one.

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

The workspace has 916 test functions, and each system runs the ones that
apply to it (CI's run of `0b2deea`):

| System | Passed | Ignored | Failed |
|---|---|---|---|
| macOS | 793 | 2 | 0 |
| Windows | 818 | 6 | 0 |
| Linux | 782 | 3 | 0 |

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
| macOS client | A 14" MacBook Pro with an M4 Pro, on macOS 26 and 27: the figures in [benchmarks.md](benchmarks.md), HDR, 4:4:4, stereo and 7.1 sound, clipboard and permissions from a Windows host | Intel Macs; a 59.94 Hz display |
| macOS host | The same Mac: streamed to itself (loss recovery, restarts, HDR, 5.1 and 7.1 through BlackHole 16ch) and streamed to a real Windows 11 PC ([the release's checks](#the-releases-own-checks)). A macOS 26.6 virtual machine on it, streamed to it | Intel Macs; a Mac host streamed by another real Mac |
| Windows host | Windows 11 25H2 with an RTX 3070 Ti and SudoVDA: the figures in [benchmarks.md](benchmarks.md), HDR, 4:4:4, stereo and 7.1 sound, long sessions under injected loss, controllers, Wake-on-LAN, clipboard, permissions and the 5 SudoVDA hardware tests. Without NVENC or SudoVDA, in a Windows 11 24H2 Arm virtual machine: a still desktop, and keyboard, mouse and a controller from a Mac ([the release's checks](#the-releases-own-checks)). Installing and removing the drivers: on GitHub's x64 runner | AV1 encoding (that GPU has none); a real AMD or Intel GPU; motion at a full frame rate in software |
| Windows client | Streaming a real macOS host on Windows 11 25H2 with an RTX 3070 Ti (D3D11VA HEVC and H.264, stereo sound, keyboard and mouse input, 5% burst loss, 3 s blackout recovery, clipboard both ways; [the release's checks](#the-releases-own-checks)). Streaming the same PC. A PC with no video decoder, in a virtual machine: the stream ends with the reason | Controllers streaming another machine; on-glass timing on a real monitor; touchpad scroll distance |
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

**Real hardware: macOS (M4 Pro, macOS 27.2.1) and Windows 11 Pro (build
26300.9974, RTX 3070 Ti, SudoVDA, Steam Streaming Speakers).** Both machines
ran `main` at `ec1c8c7` on 2026-12-08 (signed with the Developer ID on macOS;
installed with `tools/package-windows.ps1`'s installer on Windows), over 1
Gbit/s Ethernet:

| Check | How | Result |
|---|---|---|
| Ignored hardware tests | `cargo test -p helio-decode -- --ignored` and `HELIO_TEST_DEVELOPER_ID=... cargo test -p helio-update --test fake_release -- --ignored` on macOS; `cargo test -p helio-display -- --ignored --test-threads=1` in Windows' interactive session | All 7 passed: VideoToolbox AV1 8- and 10-bit decode (1), Developer ID update verification (1), and all 5 SudoVDA display tests |
| Pairing | `helio pair` on the Mac, `helio host pair PIN --permissions all` on Windows | Paired over LAN |
| Windows host → Mac: HEVC & sound | 2560x1440 at 120 fps, 45 Mbit/s, stereo and 7.1 (`--audio-channels 8`) through Steam Streaming Speakers, `counter` scene | 118–121 fps received/decoded/presented, 0 loss, `host_ms` 3.3–3.4, `decode_ms` 1.72–1.76, `end_to_end_ms` 14.1; CoreAudio played stereo and 7.1 (200 audio packets/s, 1728 kbit/s for 7.1) |
| Windows host → Mac: H.264, HDR, 4:4:4 | 2560x1440 at 120 fps, `counter` scene, with `--codec h264`, `--hdr` (HEVC Main10 BT.2020 PQ) and `--yuv444` (HEVC 4:4:4) | H.264: 118–120 fps (`decode_ms` 2.6); HDR: 118–121 fps (`decode_ms` 1.8–2.1, BT.2100 PQ layer, 0 loss); 4:4:4: 119–121 fps (`decode_ms` 2.4–2.7, 0 loss) |
| Windows host → Mac: loss & blackout | `HELIO_TEST_LOSS=5:3` for 18 s and `HELIO_TEST_BLACKOUT=8:3` on NVENC HEVC | Loss: 6 lost frames, 6 recoveries via NVENC reference invalidation (`idr=0` after first), adaptive FEC raised to 35–45% and stopped further frame loss. Blackout: recovered within 1 s |
| Windows host ↔ Mac: clipboard & control | All 7 clipboard copies (initial, text, file, 8x8 PNG both ways); `DELETE /api/session` (End session); temporary client with `see-only` permissions and mid-stream `view` revocation via `POST /api/clients/permissions` | 7 of 7 clipboard copies arrived; `DELETE /api/session` ended the client cleanly with "The host ended the session."; `see-only` held input back and revoking `view` ended the running stream immediately |
| Windows client → Mac host: HEVC, H.264 & sound | Real Windows 11 client (RTX 3070 Ti D3D11VA) streaming the real MacBook Pro host (`CGVirtualDisplay` + VideoToolbox) at 1920x1080@60 with stereo audio | D3D11VA decoded HEVC and H.264 at 0.16–0.21 ms (`end_to_end_ms` 11–14 ms, 0 loss); WASAPI played stereo audio |
| Windows client → Mac host: input | `HELIO_TEST_INPUT`: click in a TextEdit window on the Mac, type `"Hé from Windows!"`, Enter, keys `a` and `b` | TextEdit received `"Hé from Windows!"` and `"ab"` on the next line |
| Windows client → Mac host: loss & blackout | `HELIO_TEST_LOSS=5:3` for 16 s; `HELIO_TEST_BLACKOUT=5:3` and `8:3` with `HELIO_TEST_SNAPSHOT` | Loss: 4 lost frames, 4 recoveries, adaptive FEC 35–40%. Blackout: Mac host sent a keyframe (`idr=1 rfi=0`), D3D11VA recovered within 1 s, and the post-recovery 2560x1440 snapshot saved cleanly |
| Windows client ↔ Mac host: clipboard & permissions | All 7 clipboard copies (initial, text, file, 8x8 PNG both ways); `see-only` permissions on the Mac host | 7 of 7 clipboard copies arrived; `see-only` notified the client and blocked input |
| Benchmarks | Full 0.11.0 suite ([benchmarks.md](benchmarks.md)) | Click to frame, unrecorded and recorded frames shown, load, demanding game, starts, bad links, host at rest and Criterion micro-benchmarks updated to `ec1c8c7` |

**Real hardware: Ubuntu 24.04.5 LTS (GNOME 46 / mutter 46 Wayland, Ryzen 7
5700X, RTX 3070 Ti with open driver `620.73.04`) and macOS (M4 Pro, macOS
27.2.1).** Both machines ran release builds of `main` at `ec1c8c7` on
2026-12-08 over 1 Gbit/s Ethernet:

| Check | How | Result |
|---|---|---|
| Linux host → Mac: GNOME virtual display & NVENC | 2560x1440@60, 3024x1890@60 (200% HiDPI), H.264 and HEVC 4:4:4 over PipeWire stereo audio | mutter 46 created a 60 Hz virtual monitor (`Meta-0`) at 200% scale, disabled the real 144 Hz DisplayPort monitor during the stream and restored it at 100% scale afterward. 2560x1440: 57–58 fps, 4.1–5.0 ms capture to encoded (p50), 0 loss, 200 audio pkts/s; 3024x1890: 55–56 fps, 6.4–7.5 ms p50, 0 loss; H.264 and HEVC 4:4:4: 54–56 fps, 0 loss |
| Linux host → Mac: input, loss, blackout & clipboard | `HELIO_TEST_INPUT` (click, text, keys, `wheel -360`/`240`, `scroll -240 120`) into native GTK 3 Wayland windows; `HELIO_TEST_LOSS=5:3`; `HELIO_TEST_BLACKOUT=7:3`; all 7 clipboard copies with `wl-copy`/`wl-paste` | Click, US-layout text, keys, wheel notches and trackpad scroll arrived; loss (7 lost, 6 recoveries) and 3 s blackout recovered within 1 s; all 7 bidirectional clipboard copies (initial, text, file, 8x8 PNG) arrived |
| Linux host: `logind` lock, GUI window & tray | `loginctl lock-session` / `unlock-session`; Helio GUI app on Vulkan across a GNOME-hosted session | `helio-host` tracked `LockedHint` (`locked=true` / `locked=false`); Helio selected RTX 3070 Ti Vulkan, preserved `window.toml` at `1240x780`, and registered its `StatusNotifierItem` tray icon |
| Linux client → Mac host: decode, Vulkan & audio | Ubuntu Wayland client paired over LAN (`helio pair`), streaming the real Mac host at 1920x1080@60 (HEVC, H.264, HEVC 4:4:4) with `afplay` audio | Out of the box on CUDA/NVDEC (`backend="cuda" hardware=true`, `0b2deea`): HEVC (1.22–1.30 ms decode), H.264 (1.85–1.96 ms) and HEVC 4:4:4 (1.18–1.24 ms) rendered on RTX 3070 Ti Vulkan in 0.2–0.3 ms (9.1–10.3 ms end-to-end, 0 loss); PipeWire played stereo audio |
| Linux client → Mac host: input, clipboard, loss & blackout | `HELIO_TEST_INPUT` into macOS TextEdit; all 7 Wayland clipboard copies; `HELIO_TEST_LOSS=5:3`; `HELIO_TEST_BLACKOUT=6:3` with `HELIO_TEST_SNAPSHOT` | TextEdit received `"Hé from Linux!\nab"`; all 7 bidirectional clipboard copies arrived; 5% burst loss (3 lost, 3 recoveries) and 3 s blackout recovered within 1 s with post-recovery 1920x1045 snapshots |
| Linux host benchmarks | Helio-only real-hardware suite ([benchmarks.md](benchmarks.md#linux-host-real-hardware)) | 1080p60/1440p60/3024x1890@60 click-to-frame, game clicks, unrecorded frames shown, host/client load, starts (0.62 s median) and 5 min idle (0.29% CPU) measured on `ec1c8c7` |

Not run for this release: Intel and AMD VA-API on real hardware; KDE Plasma
and wlroots desktops on real hardware; controllers from Windows or Linux
clients; real touchpads against Mac or Linux hosts; Intel Macs; a 59.94 Hz
display; signed-to-signed Windows updates with UAC's prompt.

## Not audited

Helio has not been externally audited: not its code, not its pairing, not
its tunnel. [SECURITY.md](../SECURITY.md) sets out its security model, and
what is out of scope.

## Reporting

Report a security problem privately, as [SECURITY.md](../SECURITY.md) says.
Anything else goes in an
[issue](https://github.com/mihaicristianfarcas/helio/issues/new/choose).
