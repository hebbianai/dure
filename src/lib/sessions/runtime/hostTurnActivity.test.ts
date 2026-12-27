import { describe, expect, it } from "vitest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { hostTurnMoved } from "./hostTurnActivity";

const state = (
	activity: "working" | "waiting",
	turnCompletedCount: string,
	terminalEpoch = "e1",
): HmuxAgentRuntimeState =>
	({
		terminalEpoch,
		revision: "1",
		activity,
		turnCompletedCount,
	}) as HmuxAgentRuntimeState;

describe("hostTurnMoved", () => {
	it("dates a turn the Host shows starting or ending", () => {
		expect(hostTurnMoved(state("waiting", "1"), state("working", "1"))).toBe(
			true,
		);
		expect(hostTurnMoved(state("working", "1"), state("waiting", "2"))).toBe(
			true,
		);
		// A Host that completes a turn without reporting it working still ends one.
		expect(hostTurnMoved(state("waiting", "9"), state("waiting", "10"))).toBe(
			true,
		);
	});

	it("does not date a turn that is only still running or still idle", () => {
		expect(hostTurnMoved(state("working", "1"), state("working", "1"))).toBe(
			false,
		);
		expect(hostTurnMoved(state("waiting", "2"), state("waiting", "2"))).toBe(
			false,
		);
	});

	// The Host keeps a turn that ended with background work left working and
	// raises no count: its end is the background work being granted.
	it("dates a turn that ends with background work left, and one that starts from it", () => {
		const background = {
			...state("working", "1"),
			backgroundWork: true as const,
		};
		expect(hostTurnMoved(state("working", "1"), background)).toBe(true);
		// A reader that missed the turn running still sees it end.
		expect(hostTurnMoved(state("waiting", "1"), background)).toBe(true);
		expect(hostTurnMoved(background, { ...background, revision: "2" })).toBe(
			false,
		);
		expect(hostTurnMoved(background, state("working", "1"))).toBe(true);
	});

	it("does not date what the UI first sees, or a new Host generation's count", () => {
		expect(hostTurnMoved(undefined, state("working", "3"))).toBe(false);
		expect(
			hostTurnMoved(state("waiting", "5"), state("working", "1", "e2")),
		).toBe(false);
	});
});
