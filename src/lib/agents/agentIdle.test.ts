import { describe, expect, it } from "vitest";
import {
	compareRecentActivity,
	IDLE_AFTER_MS,
	isIdle,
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

	it("counts an agent whose activity was never seen as quiet while it rests", () => {
		expect(isIdle({ state: "unknown" }, NOW)).toBe(true);
		expect(isIdle({ state: "waiting" }, NOW)).toBe(true);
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
		expect(isIdle({ state: "unknown", lifecycle: "waiting" }, NOW)).toBe(true);
	});

	it("is not idle before its state was projected", () => {
		expect(isIdle({ state: undefined, activityAt: 0 }, NOW)).toBe(false);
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
