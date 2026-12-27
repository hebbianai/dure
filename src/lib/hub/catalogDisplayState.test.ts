import { describe, expect, it } from "vitest";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
	catalogDisplayState,
	presentedDisplayState,
} from "@/lib/hub/catalogDisplayState";

describe("catalog display state", () => {
	it("sends a sign-out as the input wait older phones show, and reads it back", () => {
		const wire = catalogDisplayState("signedOut");
		expect(wire).toEqual({ displayState: "input", signedOut: true });
		expect(presentedDisplayState(wire)).toBe("signedOut");
		// An older phone reads only the input wait.
		expect(wire.displayState).toBe("input");
	});

	it("sends a usage-limit stop as error with atLimit for older phones, and reads it back", () => {
		const wire = catalogDisplayState("limit");
		expect(wire).toEqual({ displayState: "error", atLimit: true });
		expect(presentedDisplayState(wire)).toBe("limit");
		expect(wire.displayState).toBe("error");
	});

	it("passes every other state through unchanged", () => {
		const states: (AgentDisplayState | undefined)[] = [
			undefined,
			"unknown",
			"connecting",
			"working",
			"error",
			"input",
			"blocked",
			"waiting",
			"exited",
		];
		for (const state of states) {
			const wire = catalogDisplayState(state);
			expect(wire).toEqual({ displayState: state });
			expect(presentedDisplayState(wire)).toBe(state);
		}
	});

	it("ignores a stray or odd flag beside any state", () => {
		expect(presentedDisplayState({ displayState: "working", signedOut: true })).toBe(
			"working",
		);
		expect(presentedDisplayState({ displayState: "working", atLimit: true })).toBe(
			"working",
		);
		expect(
			presentedDisplayState({
				displayState: "error",
				atLimit: "yes" as unknown as true,
			}),
		).toBe("error");
	});
});
