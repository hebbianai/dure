// How a list shows an agent's own background work, its provider's
// subagents, workflows, shells and monitors: the ONE rule the desktop's Work
// detail and the phone's chat share. The computer decides which items there
// are: what runs, then what ended since the earliest of it started
// (`BackgroundWorkList::beside_running`). This module decides the order they
// show in, where each stands, which instant its time counts from and what the
// folded line counts, as semantic values; each client turns them into its own
// copy. It imports no store, i18n or React, so the phone's build can share it.
import type { ProviderTaskStatus } from "@/lib/agents/providerTaskStatus";
import { compactDurationIn } from "@/lib/ui/compactDuration";

/** Where one piece of the work stands. */
export type BackgroundWorkStatus = Exclude<ProviderTaskStatus, "unknown">;

/** What a row reads of one item, in the shape each client brings its own
 * to. */
export interface BackgroundWorkTimes {
	readonly startedUnixMs: number;
	/** When a running item last wrote to its own records. */
	readonly lastActivityUnixMs?: number;
	/** How and when it ended; absent while it runs. */
	readonly end?: {
		readonly outcome: Exclude<BackgroundWorkStatus, "running">;
		readonly endedUnixMs: number;
	};
}

/** Every running item, by kind, including those a list did not carry. */
export interface BackgroundWorkCounts {
	readonly subagents: number;
	readonly workflows: number;
	readonly shells: number;
	readonly monitors: number;
}

/** The items a list shows, in order: what runs, then what ended beside it.
 * None while nothing runs, whatever ended: the work shows only beside work
 * still in flight. */
export function backgroundWorkShown<T>(list: {
	readonly items: readonly T[];
	readonly ended?: readonly T[];
}): T[] {
	return list.items.length === 0 ? [] : [...list.items, ...(list.ended ?? [])];
}

/** Where an item stands, and the instant its time counts from: when it
 * ended or last wrote to its own records ("failed 3m ago", "active just
 * now"). Undefined when its records say nothing more (a running shell): its
 * time is then how long it has run. */
export function backgroundWorkStanding(item: BackgroundWorkTimes): {
	readonly status: BackgroundWorkStatus;
	readonly atUnixMs: number | undefined;
} {
	return {
		status: item.end?.outcome ?? "running",
		atUnixMs: item.end?.endedUnixMs ?? item.lastActivityUnixMs,
	};
}

/** The order the folded line counts ended rows in, the most telling first. */
const ENDED_ORDER = ["failed", "stopped", "completed"] as const;

/** What the folded line counts, in states only, since the rows name the
 * kinds: everything running, of every kind, then how many of the shown rows
 * ended each way, leaving out a way none did. */
export function backgroundWorkTally(
	counts: BackgroundWorkCounts,
	shown: readonly BackgroundWorkStatus[],
): { readonly status: BackgroundWorkStatus; readonly n: number }[] {
	const ended = ENDED_ORDER.map((status) => ({
		status,
		n: shown.filter((each) => each === status).length,
	})).filter(({ n }) => n > 0);
	return [{ status: "running", n: backgroundWorkRunning(counts) }, ...ended];
}

/** Running items a truncated list counted but did not carry. */
export function backgroundWorkHiddenCount(
	counts: BackgroundWorkCounts,
	carried: number,
): number {
	return Math.max(0, backgroundWorkRunning(counts) - carried);
}

function backgroundWorkRunning(counts: BackgroundWorkCounts): number {
	return counts.subagents + counts.workflows + counts.shells + counts.monitors;
}

/** How long something has run, compactly, in `language`: "45 sec", "9 min",
 * "1 hr 5 min" in English. */
export function formatBackgroundWorkElapsed(ms: number, language: string): string {
	const seconds = Math.max(0, Math.floor(ms / 1000));
	if (seconds < 60) return compactDurationIn(language, [[seconds, "second"]]);
	const minutes = Math.floor(seconds / 60);
	if (minutes < 60) return compactDurationIn(language, [[minutes, "minute"]]);
	return compactDurationIn(language, [[Math.floor(minutes / 60), "hour"], [minutes % 60, "minute"]]);
}
