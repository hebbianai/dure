import { describe, expect, it } from "vitest";
import { queuedUntilRunning } from "./queuedUntilRunning";

describe("what a queued message waits for", () => {
	const running = {
		runtimeRepair: false,
		providerExit: false,
		queuedWithoutTurn: false,
	};

	it("waits for the turn while it runs or the next one is starting", () => {
		expect(queuedUntilRunning(running)).toBe(false);
	});

	it("waits for the session immediately during runtime repair", () => {
		expect(queuedUntilRunning({ ...running, runtimeRepair: true })).toBe(true);
	});

	it("waits for the session immediately after a provider exit", () => {
		expect(queuedUntilRunning({ ...running, providerExit: true })).toBe(true);
	});

	it("waits for the session once the queue outlasts the turn gap", () => {
		expect(queuedUntilRunning({ ...running, queuedWithoutTurn: true })).toBe(true);
	});
});
