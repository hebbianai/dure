import type { DurationPart } from "@/lib/ui/compactDuration";

const MINUTE_MS = 60_000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;

/** How long an agent has rested (#3928), in its largest unit; undefined in its
 * first minute. The desktop and the phone word it, each in its own copy. */
export function restedFor(sinceMs: number, nowMs: number): readonly DurationPart[] | undefined {
	const ms = nowMs - sinceMs;
	if (ms < MINUTE_MS) return undefined;
	if (ms < HOUR_MS) return [[Math.floor(ms / MINUTE_MS), "minute"]];
	return ms < DAY_MS ? [[Math.floor(ms / HOUR_MS), "hour"]] : [[Math.floor(ms / DAY_MS), "day"]];
}
