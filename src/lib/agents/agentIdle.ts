// Whether an agent is idle — nothing has happened in it for a while, so a
// list can step it out of the way — and the most-recent-first order such
// lists read. One rule every surface uses; each decides what to do with an
// idle agent (the Work view folds it), and an idle agent is never hidden by
// this module or claimed to have ended. The module imports no store, i18n or
// React, so the phone's build can share it.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentActivity } from "@/types";

/** How long an agent stays in view after its last activity. */
export const IDLE_AFTER_MS = 60 * 60 * 1000;

/** How a state rests.
 * - `busy`: work in progress, a session on its way and anything that asks
 *   for a person never rest.
 * - `reports`: a finished turn rests but can still report activity, so a
 *   time nobody saw is not a long time ago.
 * - `silent`: an ended session and a state the mark can only report (Status
 *   unavailable) have nothing newer to say, so an unseen time is as quiet as
 *   any. */
type Rest = "busy" | "reports" | "silent";

const REST: Readonly<Record<AgentDisplayState, Rest>> = {
	waiting: "reports",
	unknown: "silent",
	exited: "silent",
	working: "busy",
	connecting: "busy",
	input: "busy",
	blocked: "busy",
	error: "busy",
};

/** Lifecycles in which this client runs the agent, so it can still report
 * even while its state can only be reported. */
const RUNS: ReadonlySet<AgentActivity | undefined> = new Set<AgentActivity>([
	"working",
	"waiting",
]);

export interface AgentIdleFacts {
	/** Its display state; absent before the state was ever projected, which
	 * is not a rest. */
	readonly state: AgentDisplayState | undefined;
	/** When it was last active; absent when no activity was ever seen. */
	readonly activityAt?: number;
	/** The lifecycle the client recorded for it. One it is starting is on its
	 * way, and one it runs can still report, even while its state can only be
	 * reported. */
	readonly lifecycle?: AgentActivity;
	/** When the caller first saw it rest with no activity time, as
	 * `nextRestingSince` keeps it. */
	readonly restingSince?: number;
}

function restOf(facts: AgentIdleFacts): Rest {
	if (facts.state === undefined || facts.lifecycle === "connecting") return "busy";
	const rest = REST[facts.state];
	return rest === "silent" && facts.state === "unknown" && RUNS.has(facts.lifecycle)
		? "reports"
		: rest;
}

/** A resting agent with no activity in the last `IDLE_AFTER_MS`. Without an
 * activity time, one that can still report is idle only once it has been
 * seen resting that long; one that can report nothing newer is idle at
 * once. */
export function isIdle(facts: AgentIdleFacts, nowMs: number): boolean {
	const rest = restOf(facts);
	if (rest === "busy") return false;
	if (facts.activityAt !== undefined) {
		return nowMs - facts.activityAt >= IDLE_AFTER_MS;
	}
	if (rest === "silent") return true;
	return (
		facts.restingSince !== undefined &&
		nowMs - facts.restingSince >= IDLE_AFTER_MS
	);
}

/** When each entry that rests and can still report, with no activity time,
 * was first seen so: the previous time for one already seen, `nowMs` for one
 * seen now. An entry that acts, gains an activity time or stops reporting
 * drops out, so its next rest is timed afresh. */
export function nextRestingSince(
	previous: ReadonlyMap<string, number>,
	entries: readonly (AgentIdleFacts & { readonly key: string })[],
	nowMs: number,
): ReadonlyMap<string, number> {
	const next = new Map<string, number>();
	for (const entry of entries) {
		if (entry.activityAt !== undefined || restOf(entry) !== "reports") continue;
		next.set(entry.key, previous.get(entry.key) ?? nowMs);
	}
	return next;
}

/** Most recently active first. Activity nobody saw comes after all that was
 * seen; equal times keep the caller's order. */
export function compareRecentActivity(
	left: { readonly activityAt?: number },
	right: { readonly activityAt?: number },
): number {
	if (left.activityAt === undefined) return right.activityAt === undefined ? 0 : 1;
	if (right.activityAt === undefined) return -1;
	return right.activityAt - left.activityAt;
}
