// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { installAgentAttentionWatch } from "@/lib/agents/agentAttentionWatch";
import type { DureAgentActivityV1 } from "@/lib/ipc/dureAgentActivity";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { installAgentWorkTimeStats } from "./agentWorkTimeStats";

const terminal = agentFixture({ id: "agent-terminal" });
/** A chat Agent whose pane is open in another window: only its backend's
 * tier tells this window what it does. */
const chat = agentFixture({
	id: "agent-chat",
	sessionId: "session-chat",
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "local",
		interactionSessionId: "interaction-chat",
	},
});

const reading = (
	activity: DureAgentActivityV1["activity"],
	turnCompletedSequence: string,
): DureAgentActivityV1 => ({
	agentId: chat.id,
	interactionSessionId: "interaction-chat",
	lifecycle: "running",
	activity,
	attention: "none",
	timelineEpoch: "timeline-1",
	turnCompletedSequence,
});

const stops: Array<() => void> = [];
const install = () => {
	stops.push(installAgentAttentionWatch());
	stops.push(installAgentWorkTimeStats());
};
const activeMs = () => useStore.getState().stats.activeMs;

describe("installAgentWorkTimeStats", () => {
	beforeEach(() => {
		vi.useFakeTimers();
		vi.setSystemTime(new Date("2026-08-29T00:00:10.000Z"));
		useStore.setState({
			agents: [terminal, chat],
			agentActivity: { [terminal.id]: "waiting" },
			structuredAgentRuntimeTiers: {},
			stats: { agentsStarted: 0, prsCreated: 0, activeMs: 0, since: 1 },
		});
		useAgentAttention.setState({ displayStates: {} });
	});

	afterEach(() => {
		for (const stop of stops.splice(0).reverse()) stop();
		vi.useRealTimers();
	});

	it("flushes a completed working stretch on pagehide", () => {
		install();

		useStore.getState().setAgentActivity(terminal.id, "working");
		vi.advanceTimersByTime(2_500);
		useStore.getState().setAgentActivity(terminal.id, "waiting");
		window.dispatchEvent(new Event("pagehide"));

		expect(activeMs()).toBe(2_500);
	});

	it("counts a chat Agent working with no pane in this window, once", () => {
		install();
		const apply = useStore.getState().applyStructuredAgentRuntime;

		apply("local", { kind: "snapshot", agents: [reading("working", "0")] });
		expect(useAgentAttention.getState().displayStates[chat.id]).toBe("working");
		vi.advanceTimersByTime(4_000);
		apply("local", {
			kind: "changes",
			changes: [reading("waiting", "1")],
			removed: [],
		});
		window.dispatchEvent(new Event("pagehide"));

		expect(activeMs()).toBe(4_000);
	});

	it("counts no stretch it did not see start", () => {
		useStore.setState({ agentActivity: { [terminal.id]: "working" } });
		install();

		vi.advanceTimersByTime(2_500);
		useStore.getState().setAgentActivity(terminal.id, "waiting");
		window.dispatchEvent(new Event("pagehide"));

		expect(activeMs()).toBe(0);
	});
});
