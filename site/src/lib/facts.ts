// Every figure the page quotes, with where it comes from: docs/benchmarks.md,
// the 0.11.0 series (2026-12-08 interleaved, unrecorded, start and bad-link
// runs, plus the 2026-11-20–22 Moonlight L1/L3/soak baselines). Change them
// here when that page changes.

/** The conditions under every figure below, as the page states them. */
export const SETUP =
  'A 14″ MacBook Pro (M4 Pro) as the client, a Windows 11 PC with an RTX 3070 Ti as the host, on 1 Gbit/s Ethernet at the same bitrate on the wire; all three stacks interleaved in one session. Clicks are timed while the client’s screen is recorded (the local probe adds ~13 ms); CPU, memory and unrecorded frame delivery are verified without recording too.';

export interface Versus {
  helio: number;
  apollo: number;
  sunshine: number;
}

/**
 * "Click to frame, recorded", series F (2026-12-08): a click in a game (the
 * scene drawn every refresh) to the frame that shows it, pooled median over
 * three interleaved runs of 38 clicks (114 clicks, 0 skipped), in ms.
 */
export const CLICK: (Versus & { mode: string })[] = [
  { mode: '1080p at 60 fps', helio: 53.9, apollo: 56.8, sunshine: 62.4 },
  { mode: '1440p at 120 fps', helio: 52.5, apollo: 55.4, sunshine: 54.9 },
];

/**
 * "Starting a stream" (2026-12-08), in s: Helio's first start with no virtual
 * display kept (0.94–1.21 s across conditions, 1.0 s median; a client back
 * within a minute takes 0.34 s), and Moonlight's medians with the host's
 * monitor awake, whose starts are no faster after an earlier one. 2560x1440
 * at 120 fps.
 */
export const START: Versus = { helio: 1.0, apollo: 2.8, sunshine: 4.3 };

/**
 * "Frames shown", unrecorded (2026-12-08): 2560x1440 at 120 fps, counter
 * scene with the host monitor awake, client-reported rendered / decoded share
 * with nothing recording. All three stacks deliver ~100%.
 */
export const UNRECORDED_FRAMES: Versus = { helio: 99.93, apollo: 99.95, sunshine: 99.95 };

/**
 * "Load", unrecorded (2026-12-08): 2560x1440 at 120 fps, counter scene,
 * client CPU (% of a core, exact `ps -o time=` delta): Helio 14.4–14.8%,
 * Moonlight 34.8–36.1%.
 */
export const UNRECORDED_CPU: Versus = { helio: 14.6, apollo: 35.5, sunshine: 35.5 };

/** "Bad links", L1, 5% of packets lost both ways, 2560x1440 at 120 fps (recorded): % of the host's frames. */
export const LOSS: Versus = { helio: 97.9, apollo: 84.3, sunshine: 85.2 };

/**
 * "Bad links", L4n (2026-12-08): 60 Mbit/s, then 20 for 20 s, then 60, at
 * 2560x1440 at 60 fps on noise; % of the host's frames shown while it narrows.
 * Helio's is a floor: at 60 fps the recording misses frames it shows.
 */
export const NARROWING: Versus = { helio: 82.3, apollo: 82.4, sunshine: 82.3 };

/** "Bad links", L4n (2026-12-08): average Mbit/s arriving at the Mac over the 40 s narrowing read. */
export const NARROWING_MBPS: Versus = { helio: 25.6, apollo: 47.0, sunshine: 47.5 };

/** "Bad links", L4n (2026-12-08): freezes per minute over the 40 s narrowing read (2560x1440 at 60 fps). */
export const NARROWING_FREEZES: Versus = { helio: 22, apollo: 40, sunshine: 57 };

/** "Long sessions": the client's memory in the hour's last minute, MB (Helio's was 103 in the first too). */
export const MEMORY: Versus = { helio: 103, apollo: 225, sunshine: 224 };

/**
 * "Load", 2560x1440 at 120 fps on noise (2026-12-08): the client's CPU, % of
 * a core, median of three interleaved runs (exact `ps -o time=` delta).
 */
export const CLIENT_CPU: Versus = { helio: 24.7, apollo: 38.0, sunshine: 38.7 };

/**
 * "Starting a stream" (2026-12-08), in s: the medians of the later starts with
 * the monitor awake, 10 s after the last session. Helio Host on Windows keeps
 * the virtual display for a minute after a session (LINGER,
 * helio-host/src/platform.rs; the macOS and Linux hosts make a new one each
 * time), so a client back in that minute skips making it; Moonlight's
 * starts take as long as its first.
 */
export const RETURN: Versus = { helio: 0.34, apollo: 2.81, sunshine: 4.27 };

/** docs/benchmarks.md, pq-boringtun on an Apple M4 Pro (Criterion, 2026-12-08). */
export const TUNNEL = {
  encrypt1200: '0.62 µs',
};
