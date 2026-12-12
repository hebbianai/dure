import { describe, expect, it } from "vitest";
import { sessionHasAgent, runningProvider } from "./runningProvider";

const state = {
	sessionAgent: { shell: null, claude: "claude" as const },
	agents: [{ sessionId: "registered" }],
};

describe("the provider running in a session", () => {
	it("is the one the Host named", () => {
		expect(runningProvider("claude", state)).toBe("claude");
	});

	it("is none both where the Host found no agent and where it has not reported", () => {
		expect(runningProvider("shell", state)).toBeNull();
		expect(runningProvider("unreported", state)).toBeNull();
	});
});

describe("whether a session is an agent's", () => {
	it("is so for a provider the Host named and for a registered Agent", () => {
		expect(sessionHasAgent("claude", state)).toBe(true);
		expect(sessionHasAgent("registered", state)).toBe(true);
	});

	it("is not so for a shell the Host found no agent in", () => {
		expect(sessionHasAgent("shell", state)).toBe(false);
		expect(sessionHasAgent("unreported", state)).toBe(false);
	});
});
