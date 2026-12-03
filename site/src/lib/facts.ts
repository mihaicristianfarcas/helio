// Every figure the page quotes, with where it comes from: docs/benchmarks.md,
// the 0.10.0 series (2026-12-02 interleaved runs + earlier bad-link/start/soak
// series). Change them here when that page changes.

/** The conditions under every figure below, as the page states them. */
export const SETUP =
  'A 14″ MacBook Pro (M4 Pro) as the client, a Windows 11 PC with an RTX 3070 Ti as the host, on 1 Gbit/s Ethernet at the same bitrate on the wire; all three stacks interleaved in one session. Clicks are timed while the client’s screen is recorded (the local probe adds ~13 ms); CPU, memory and unrecorded frame delivery are verified without recording too.';

export interface Versus {
  helio: number;
  apollo: number;
  sunshine: number;
}

/**
 * "Click to frame, recorded", series F (2026-12-02): a click in a game (the
 * scene drawn every refresh) to the frame that shows it, pooled median over
 * three interleaved runs of 38 clicks (114 clicks, 0 skipped), in ms.
 */
export const CLICK: (Versus & { mode: string })[] = [
  { mode: '1080p at 60 fps', helio: 55.2, apollo: 56.4, sunshine: 60.8 },
  { mode: '1440p at 120 fps', helio: 52.7, apollo: 53.9, sunshine: 56.7 },
];

/**
 * "Starting a stream", in s: Helio's median of its three starts with no
 * virtual display kept from an earlier session (1.02–1.23 s; a client back
 * within a minute takes 0.42 s), Moonlight's medians with the host's monitor
 * awake, whose starts are no faster after an earlier one. 2560x1440 at 120
 * fps, on the release candidate before the two 60 fps fixes, which do not
 * change the host at that rate.
 */
export const START: Versus = { helio: 1.1, apollo: 2.8, sunshine: 4.3 };

/**
 * "Frames shown", unrecorded (2026-12-02): 2560x1440 at 120 fps, counter
 * scene, client-reported rendered / decoded share with nothing recording.
 * Helio and Moonlight + Sunshine both deliver ~100%; Apollo's default layout
 * (144 Hz monitor beside 120 Hz virtual display) drops to 88.0–91.5%.
 */
export const UNRECORDED_FRAMES: Versus = { helio: 100.0, apollo: 89.7, sunshine: 99.98 };

/** "Bad links", L1, 5% of packets lost both ways, 2560x1440 at 120 fps (recorded): % of the host's frames. */
export const LOSS: Versus = { helio: 96.1, apollo: 84.3, sunshine: 85.2 };

/**
 * "Bad links", L4n: 60 Mbit/s, then 20 for 20 s, then 60, at 2560x1440 at
 * 60 fps on noise; % of the host's frames shown while it narrows. Helio's
 * is a floor: at 60 fps the recording misses frames it shows.
 */
export const NARROWING: Versus = { helio: 84.8, apollo: 40.5, sunshine: 20.7 };

/** "Bad links", L4n: average Mbit/s arriving at the Mac over the 40 s narrowing read. */
export const NARROWING_MBPS: Versus = { helio: 24.2, apollo: 42.0, sunshine: 44.1 };

/** "Bad links", L4n: freezes per minute over the 40 s narrowing read (2560x1440 at 60 fps). */
export const NARROWING_FREEZES: Versus = { helio: 17, apollo: 55, sunshine: 33 };

/** "Long sessions": the client's memory in the hour's last minute, MB (Helio's was 103 in the first too). */
export const MEMORY: Versus = { helio: 103, apollo: 225, sunshine: 224 };

/**
 * "Load", 2560x1440 at 120 fps on noise (2026-12-02): the client's CPU, % of
 * a core, median of three interleaved runs (exact `ps -o time=` delta).
 */
export const CLIENT_CPU: Versus = { helio: 24.1, apollo: 38.5, sunshine: 39.3 };

/**
 * "Starting a stream", in s: the medians of the later starts with the
 * monitor awake, 10 s after the last session. Helio Host on Windows keeps
 * the virtual display for a minute after a session (LINGER,
 * helio-host/src/platform.rs; the macOS and Linux hosts make a new one each
 * time), so a client back in that minute skips making it; Moonlight's
 * starts take as long as its first.
 */
export const RETURN: Versus = { helio: 0.42, apollo: 2.82, sunshine: 4.26 };

/** docs/benchmarks.md, pq-boringtun on an Apple M4 Pro (Criterion). */
export const TUNNEL = {
  encrypt1200: '0.63 µs',
};
