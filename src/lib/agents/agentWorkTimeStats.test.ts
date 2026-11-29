// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { installAgentWorkTimeStats } from "./agentWorkTimeStats";

describe("installAgentWorkTimeStats", () => {
	let stop: (() => void) | undefined;

	beforeEach(() => {
		vi.useFakeTimers();
		vi.setSystemTime(new Date("2026-08-29T00:00:10.000Z"));
		useStore.setState({
			agents: [agentFixture({ id: "agent-timed" })],
			agentActivity: { "agent-timed": "waiting" },
			stats: { agentsStarted: 0, prsCreated: 0, activeMs: 0, since: 1 },
		});
	});

	afterEach(() => {
		stop?.();
		stop = undefined;
		vi.useRealTimers();
	});

	it("flushes completed working time on pagehide", () => {
		stop = installAgentWorkTimeStats();

		useStore.getState().setAgentActivity("agent-timed", "working");
		vi.advanceTimersByTime(2_500);
		useStore.getState().setAgentActivity("agent-timed", "waiting");
		window.dispatchEvent(new Event("pagehide"));

		expect(useStore.getState().stats.activeMs).toBe(2_500);
	});

	it("counts no stretch it did not see start", () => {
		useStore.setState({ agentActivity: { "agent-timed": "working" } });
		stop = installAgentWorkTimeStats();

		vi.advanceTimersByTime(2_500);
		useStore.getState().setAgentActivity("agent-timed", "waiting");
		stop();
		stop = undefined;

		expect(useStore.getState().stats.activeMs).toBe(0);
	});
});
