import { describe, expect, it } from "vitest";
import { sessionRuntimeDisplayState } from "./sessionRuntimeDisplayState";

const running = {
	lifecycle: "running" as const,
	activity: "waiting" as const,
	attention: "none" as const,
};

describe("sessionRuntimeDisplayState", () => {
	it("is undefined until the Host has observed the session", () => {
		expect(sessionRuntimeDisplayState(undefined)).toBeUndefined();
	});

	it("shows the Host activity while nothing asks for a person", () => {
		expect(sessionRuntimeDisplayState(running)).toBe("waiting");
		expect(
			sessionRuntimeDisplayState({ ...running, activity: "working" }),
		).toBe("working");
	});

	it("reads each wait for a person as the agent state model does, over activity", () => {
		for (const [attention, startupGate, state] of [
			["input_required", undefined, "input"],
			["input_required", "login", "signedOut"],
			["approval_required", undefined, "blocked"],
			["error", undefined, "error"],
		] as const) {
			expect(
				sessionRuntimeDisplayState({
					...running,
					activity: "working",
					attention,
					...(startupGate ? { startupGate } : {}),
				}),
			).toBe(state);
		}
	});

	it("shows exited once the process is gone, even with stale attention", () => {
		expect(
			sessionRuntimeDisplayState({
				lifecycle: "exited",
				activity: "working",
				attention: "approval_required",
			}),
		).toBe("exited");
	});

	it("keeps a starting session on its activity", () => {
		expect(
			sessionRuntimeDisplayState({ ...running, lifecycle: "starting" }),
		).toBe("waiting");
	});
});
