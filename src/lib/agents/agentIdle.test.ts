import { describe, expect, it } from "vitest";
import {
	type AgentRestFacts,
	compareRecentActivity,
	IDLE_AFTER_MS,
	isIdle,
	nextRestSightings,
	type RestSighting,
	restingSince,
} from "@/lib/agents/agentIdle";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { NEEDS_PERSON_DISPLAY_STATES } from "@/lib/agents/needsPerson";

const NOW = 10 * IDLE_AFTER_MS;

/** The sightings after each round, starting from none. */
function watch(
	...rounds: [entries: AgentRestFacts[], nowMs: number][]
): ReadonlyMap<string, RestSighting> {
	let sightings: ReadonlyMap<string, RestSighting> = new Map();
	for (const [entries, nowMs] of rounds) {
		sightings = nextRestSightings(sightings, entries, nowMs);
	}
	return sightings;
}

describe("nextRestSightings", () => {
	it("times a rest from the moment it is seen to begin", () => {
		const busy = { key: "a", state: "working" } as const;
		const resting = { key: "a", state: "waiting", activityAt: 0 } as const;
		expect(watch([[busy], 100]).get("a")).toEqual({ kind: "busy" });
		expect(watch([[busy], 100], [[resting], 200]).get("a")).toEqual({
			kind: "settled",
			at: 200,
		});
		// It keeps that moment while the rest goes on, and drops it once busy.
		expect(
			watch([[busy], 100], [[resting], 200], [[resting], 300]).get("a"),
		).toEqual({ kind: "settled", at: 200 });
		expect(
			watch([[busy], 100], [[resting], 200], [[busy], 300]).get("a"),
		).toEqual({ kind: "busy" });
	});

	it("marks an entry first seen resting as found then", () => {
		expect(
			watch([[{ key: "a", state: "unknown" }], 100], [[{ key: "a", state: "waiting" }], 200]).get("a"),
		).toEqual({ kind: "found", at: 100 });
	});

	it("never rests work in progress, a session on its way or a wait for a person", () => {
		const busy: AgentDisplayState[] = ["working", "connecting", "input", "blocked", "error"];
		for (const state of busy) {
			expect(watch([[{ key: "a", state, activityAt: 0 }], 100]).get("a")).toEqual({
				kind: "busy",
			});
		}
	});

	it("never rests an agent that waits for a person, a signed-out one included", () => {
		expect(NEEDS_PERSON_DISPLAY_STATES.has("signedOut")).toBe(true);
		for (const state of NEEDS_PERSON_DISPLAY_STATES) {
			const facts = { key: "a", state: state as AgentDisplayState, activityAt: 0 };
			const sighting = watch([[facts], IDLE_AFTER_MS * 2]).get("a");
			expect(sighting, state).toEqual({ kind: "busy" });
			expect(restingSince(facts, sighting), state).toBeUndefined();
		}
	});

	it("reads the lifecycle only while the display state is unknown", () => {
		const sighting = (state: AgentDisplayState, lifecycle: AgentRestFacts["lifecycle"]) =>
			watch([[{ key: "a", state, lifecycle }], 100]).get("a")?.kind;
		expect(sighting("unknown", "connecting")).toBe("busy");
		expect(sighting("unknown", "working")).toBe("busy");
		expect(sighting("unknown", "waiting")).toBe("found");
		expect(sighting("unknown", undefined)).toBe("found");
		// A lifecycle left behind never outranks a state the mark reads.
		expect(sighting("waiting", "connecting")).toBe("found");
		expect(sighting("working", "waiting")).toBe("busy");
	});

	it("keeps what it saw of an entry whose state is not projected, and drops one no longer listed", () => {
		const sightings = watch(
			[[{ key: "a", state: "working" }, { key: "gone", state: "waiting" }], 100],
			[[{ key: "a", state: undefined }, { key: "new", state: undefined }], 200],
		);
		expect([...sightings]).toEqual([["a", { kind: "busy" }]]);
	});
});

describe("restingSince", () => {
	const settled: RestSighting = { kind: "settled", at: 1_000 };
	const found: RestSighting = { kind: "found", at: 1_000 };

	it("dates a rest seen to begin from that moment, whatever was asked before", () => {
		expect(restingSince({ key: "a", state: "waiting", activityAt: 0 }, settled)).toBe(1_000);
		expect(restingSince({ key: "a", state: "waiting" }, settled)).toBe(1_000);
	});

	it("dates a rest that began unseen by the last activity, else by when it was found", () => {
		expect(restingSince({ key: "a", state: "unknown", activityAt: 10 }, found)).toBe(10);
		expect(restingSince({ key: "a", state: "unknown" }, found)).toBe(1_000);
	});

	it("moves a rest later when the entry acts after it began", () => {
		expect(restingSince({ key: "a", state: "waiting", activityAt: 5_000 }, settled)).toBe(5_000);
		expect(restingSince({ key: "a", state: "waiting", activityAt: 5_000 }, found)).toBe(5_000);
	});

	it("has none while the entry does not rest or was never seen", () => {
		expect(restingSince({ key: "a", state: "working" }, settled)).toBeUndefined();
		expect(restingSince({ key: "a", state: undefined }, found)).toBeUndefined();
		expect(restingSince({ key: "a", state: "waiting" }, { kind: "busy" })).toBeUndefined();
		expect(restingSince({ key: "a", state: "waiting" }, undefined)).toBeUndefined();
	});
});

describe("isIdle", () => {
	it("is resting since over an hour ago", () => {
		expect(isIdle(NOW - IDLE_AFTER_MS, NOW)).toBe(true);
		expect(isIdle(NOW - IDLE_AFTER_MS + 1, NOW)).toBe(false);
		expect(isIdle(undefined, NOW)).toBe(false);
	});
});

describe("compareRecentActivity", () => {
	it("puts the most recently active first, unseen activity last, ties in the caller's order", () => {
		const entries = [
			{ key: "unseen-a" },
			{ key: "old", activityAt: 1 },
			{ key: "recent", activityAt: 3 },
			{ key: "unseen-b" },
			{ key: "middle", activityAt: 2 },
			{ key: "middle-later-start", activityAt: 2 },
		];
		expect(
			[...entries].sort(compareRecentActivity).map((entry) => entry.key),
		).toEqual([
			"recent",
			"middle",
			"middle-later-start",
			"old",
			"unseen-a",
			"unseen-b",
		]);
	});
});
