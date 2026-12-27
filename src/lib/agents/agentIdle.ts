// Whether an agent is idle — it has been resting since over an hour ago, so a
// list can step it out of the way — and the most-recently-active-first order
// lists read activity in (Spaces' "updated"). The time that counts is when it
// stopped working, not when it was last asked something: a long turn that
// just ended has fresh output. One rule every surface uses; each decides
// what to do with an idle agent (the Work view folds it), and an idle agent
// is never hidden by this module or claimed to have ended. The module
// imports no store, i18n or React, so the phone's build can share it; the
// desktop window's sightings live in agentRestWatch.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentActivity } from "@/types";

/** How long an agent stays in view after it came to rest. */
export const IDLE_AFTER_MS = 60 * 60 * 1000;

/** Work in progress, a session on its way and anything that asks for a
 * person never rest. A finished turn, an ended session and a state the mark
 * can only report (Status unavailable) do. */
const RESTS: Readonly<Record<AgentDisplayState, boolean>> = {
	waiting: true,
	unknown: true,
	exited: true,
	working: false,
	connecting: false,
	input: false,
	blocked: false,
	error: false,
	limit: false,
	signedOut: false,
};

/** Lifecycles in which the client is starting or running the agent's work.
 * They decide only while its display state is unknown: any state the mark
 * reads outranks them, since a lifecycle can be left behind (a Chat Run
 * presented in the background keeps "connecting"). */
const BUSY_LIFECYCLES: ReadonlySet<AgentActivity | undefined> =
	new Set<AgentActivity>(["connecting", "working"]);

/** What the idle rule reads of one entry. */
export interface AgentRestFacts {
	readonly key: string;
	/** Its display state; absent before the state was ever projected, which
	 * says nothing about whether it rests. */
	readonly state: AgentDisplayState | undefined;
	/** The lifecycle the client recorded for it. */
	readonly lifecycle?: AgentActivity;
	/** When it was last active; absent when no activity was ever seen. */
	readonly activityAt?: number;
}

/** What a window last saw of an entry. */
export type RestSighting =
	/** Seen busy: its next rest is timed from when it is seen resting. */
	| { readonly kind: "busy" }
	/** Seen going from busy to resting at `at`. */
	| { readonly kind: "settled"; readonly at: number }
	/** First seen already resting, at `at`, so its rest began unseen. */
	| { readonly kind: "found"; readonly at: number };

function restsNow(facts: AgentRestFacts): boolean | undefined {
	if (facts.state === undefined) return undefined;
	if (facts.state === "unknown" && BUSY_LIFECYCLES.has(facts.lifecycle)) {
		return false;
	}
	return RESTS[facts.state];
}

/** The window's sightings after it sees `entries` at `nowMs`: busy for one
 * seen busy, settled now for one seen going from busy to resting, found now
 * for one first seen resting, and the previous sighting for one that still
 * rests or whose state was never projected. An entry no longer listed drops
 * out. */
export function nextRestSightings(
	previous: ReadonlyMap<string, RestSighting>,
	entries: readonly AgentRestFacts[],
	nowMs: number,
): ReadonlyMap<string, RestSighting> {
	const next = new Map<string, RestSighting>();
	for (const entry of entries) {
		const before = previous.get(entry.key);
		const rests = restsNow(entry);
		let sighting: RestSighting | undefined;
		if (rests === undefined) sighting = before;
		else if (!rests) sighting = { kind: "busy" };
		else if (before === undefined) sighting = { kind: "found", at: nowMs };
		else if (before.kind === "busy") sighting = { kind: "settled", at: nowMs };
		else sighting = before;
		if (sighting) next.set(entry.key, sighting);
	}
	return next;
}

/** When a resting entry came to rest; absent while it does not rest. Activity
 * after that moment moves it later, since an entry that acted was not
 * resting before. A rest that began unseen is dated by the entry's last
 * activity when there is one: the best evidence of how long it has rested.
 * Otherwise it counts from when the window first saw it. */
export function restingSince(
	facts: AgentRestFacts,
	sighting: RestSighting | undefined,
): number | undefined {
	if (!restsNow(facts) || sighting === undefined || sighting.kind === "busy") {
		return undefined;
	}
	if (sighting.kind === "found") return facts.activityAt ?? sighting.at;
	return Math.max(sighting.at, facts.activityAt ?? sighting.at);
}

/** Resting since over `IDLE_AFTER_MS` ago. */
export function isIdle(since: number | undefined, nowMs: number): boolean {
	return since !== undefined && nowMs - since >= IDLE_AFTER_MS;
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
