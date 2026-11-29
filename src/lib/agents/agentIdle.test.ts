import { describe, expect, it } from "vitest";
import {
	compareRecentActivity,
	IDLE_AFTER_MS,
	isIdle,
	nextRestingSince,
} from "@/lib/agents/agentIdle";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";

const NOW = 10 * IDLE_AFTER_MS;

describe("isIdle", () => {
	it("is a resting agent with no activity in the last hour", () => {
		for (const state of ["waiting", "unknown", "exited"] as const) {
			expect(isIdle({ state, activityAt: NOW - IDLE_AFTER_MS }, NOW)).toBe(true);
			expect(isIdle({ state, activityAt: NOW - IDLE_AFTER_MS + 1 }, NOW)).toBe(
				false,
			);
		}
	});

	it("counts activity nobody saw as quiet only where nothing newer can be reported", () => {
		// Status unavailable with nothing running it, or ended.
		expect(isIdle({ state: "unknown" }, NOW)).toBe(true);
		expect(isIdle({ state: "unknown", lifecycle: "exited" }, NOW)).toBe(true);
		expect(isIdle({ state: "exited" }, NOW)).toBe(true);
		// A finished turn, or one this client runs, can still report: an
		// unseen time is not a long time ago.
		expect(isIdle({ state: "waiting" }, NOW)).toBe(false);
		expect(isIdle({ state: "unknown", lifecycle: "waiting" }, NOW)).toBe(false);
		expect(isIdle({ state: "unknown", lifecycle: "working" }, NOW)).toBe(false);
	});

	it("idles one that can still report, with no activity time, once it was seen resting for an hour", () => {
		const resting = (restingSince: number) =>
			isIdle({ state: "waiting", restingSince }, NOW);
		expect(resting(NOW - IDLE_AFTER_MS)).toBe(true);
		expect(resting(NOW - IDLE_AFTER_MS + 1)).toBe(false);
		// An activity time, when there is one, is what counts.
		expect(
			isIdle({ state: "waiting", activityAt: NOW, restingSince: 0 }, NOW),
		).toBe(false);
	});

	it("never idles work in progress, a session on its way or a wait for a person", () => {
		const busy: AgentDisplayState[] = [
			"working",
			"connecting",
			"input",
			"blocked",
			"error",
		];
		for (const state of busy) {
			expect(isIdle({ state }, NOW)).toBe(false);
			expect(isIdle({ state, activityAt: 0 }, NOW)).toBe(false);
		}
	});

	it("is not idle while the client is starting it, though its state can only be reported", () => {
		expect(isIdle({ state: "unknown", lifecycle: "connecting" }, NOW)).toBe(false);
		expect(
			isIdle({ state: "waiting", lifecycle: "connecting", restingSince: 0 }, NOW),
		).toBe(false);
	});

	it("is not idle before its state was projected", () => {
		expect(isIdle({ state: undefined, activityAt: 0 }, NOW)).toBe(false);
	});
});

describe("nextRestingSince", () => {
	it("keeps when each entry that can still report, with no activity time, was first seen resting", () => {
		const first = nextRestingSince(
			new Map(),
			[
				{ key: "fresh", state: "waiting" },
				{ key: "run-unknown", state: "unknown", lifecycle: "working" },
				{ key: "dated", state: "waiting", activityAt: 5 },
				{ key: "unavailable", state: "unknown" },
				{ key: "gone", state: "exited" },
				{ key: "busy", state: "working" },
				{ key: "starting", state: "waiting", lifecycle: "connecting" },
				{ key: "unprojected", state: undefined },
			],
			100,
		);
		expect([...first]).toEqual([
			["fresh", 100],
			["run-unknown", 100],
		]);
		// A later round keeps the first sighting, times a new one from now,
		// and drops one that acted or gained a time, so its next rest starts
		// afresh.
		const next = nextRestingSince(
			first,
			[
				{ key: "fresh", state: "waiting" },
				{ key: "run-unknown", state: "working", lifecycle: "working" },
				{ key: "late", state: "waiting" },
			],
			200,
		);
		expect([...next]).toEqual([
			["fresh", 100],
			["late", 200],
		]);
		expect([
			...nextRestingSince(next, [{ key: "run-unknown", state: "waiting" }], 300),
		]).toEqual([["run-unknown", 300]]);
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
