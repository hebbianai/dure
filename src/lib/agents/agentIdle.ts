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

/** Which states can rest: a finished turn, an ended session and a state the
 * mark can only report. Work in progress, a session on its way and anything
 * that asks for a person never do. */
const RESTS: Readonly<Record<AgentDisplayState, boolean>> = {
	waiting: true,
	unknown: true,
	exited: true,
	working: false,
	connecting: false,
	input: false,
	blocked: false,
	error: false,
};

export interface AgentIdleFacts {
	/** Its display state; absent before the state was ever projected, which
	 * is not a rest. */
	readonly state: AgentDisplayState | undefined;
	/** When it was last active; absent when no activity was ever seen. */
	readonly activityAt?: number;
	/** The lifecycle the client recorded for it. One it is starting is on its
	 * way even while its state can only be reported, before it ever acts. */
	readonly lifecycle?: AgentActivity;
}

/** A resting agent with no activity seen in the last `IDLE_AFTER_MS`. An
 * agent whose activity was never seen counts as quiet for as long as it
 * rests. */
export function isIdle(facts: AgentIdleFacts, nowMs: number): boolean {
	if (facts.state === undefined || !RESTS[facts.state]) return false;
	if (facts.lifecycle === "connecting") return false;
	return (
		facts.activityAt === undefined || nowMs - facts.activityAt >= IDLE_AFTER_MS
	);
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
