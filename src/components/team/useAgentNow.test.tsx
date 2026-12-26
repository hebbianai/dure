// @vitest-environment jsdom

import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useRestingText, useWorkedFor } from "@/components/team/useAgentNow";
import { restingText } from "@/lib/agents/restingWords";
import { compactDuration } from "@/lib/ui/moment";

const NOW = 1_800_000_000_000;
const appWindow = vi.hoisted(() => ({ inFront: true }));
/** The shared clock, as each reader asked for it. */
const clock = vi.hoisted(() => ({ follows: [] as boolean[] }));

vi.mock("@/components/workspace/useWorkspaceVisible", () => ({ useWorkspaceVisible: () => appWindow.inFront }));
vi.mock("@/components/spaces/useNowTick", () => ({
	useClockValue: (read: (nowMs: number) => string, enabled = true) => {
		clock.follows.push(enabled);
		return read(NOW);
	},
}));

afterEach(() => {
	cleanup();
	appWindow.inFront = true;
	clock.follows = [];
});

describe("useWorkedFor", () => {
	it("says whole minutes off the shared clock, and nothing in the first minute", () => {
		expect(renderHook(() => useWorkedFor(NOW - 10 * 60_000 - 59_000)).result.current).toBe(compactDuration([[10, "minute"]]));
		expect(renderHook(() => useWorkedFor(NOW - 59_000)).result.current).toBe("");
		expect(clock.follows).toEqual([true, true]);
	});

	it("follows no clock while the window isn't in front, or with no turn to date", () => {
		appWindow.inFront = false;
		expect(renderHook(() => useWorkedFor(NOW - 10 * 60_000)).result.current).toBe(compactDuration([[10, "minute"]]));
		appWindow.inFront = true;
		expect(renderHook(() => useWorkedFor(undefined)).result.current).toBe("");
		expect(clock.follows).toEqual([false, false]);
	});
});

describe("useRestingText", () => {
	it("says how long an agent has rested off the shared clock, and follows none for one that doesn't rest", () => {
		expect(renderHook(() => useRestingText(NOW - 2 * 60 * 60_000)).result.current).toBe(restingText(NOW - 2 * 60 * 60_000, NOW));
		expect(renderHook(() => useRestingText(undefined)).result.current).toBe("");
		expect(clock.follows).toEqual([true, false]);
	});
});
