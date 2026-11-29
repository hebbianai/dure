import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	installAgentRestWatch,
	useAgentRests,
} from "@/lib/agents/agentRestWatch";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const runtime = (activity: "working" | "waiting"): HmuxAgentRuntimeState => ({
	terminalEpoch: "terminal-1",
	revision: activity === "working" ? "1" : "2",
	observedThroughOutputSeq: "1",
	lifecycle: "running",
	activity,
	attention: "none",
	source: "provider_event",
});

let stop: () => void = () => {};

beforeEach(() => {
	vi.useFakeTimers();
	vi.setSystemTime(1_000_000);
	useStore.setState({
		agents: [],
		agentActivity: {},
		sessionAgent: {},
		sessionAgentPin: {},
		sessionAgentRuntimeState: {},
	});
	useAgentAttention.setState(useAgentAttention.getInitialState());
	useAgentRests.setState(useAgentRests.getInitialState());
	stop = installAgentRestWatch();
});

afterEach(() => {
	stop();
	vi.useRealTimers();
});

describe("installAgentRestWatch", () => {
	it("times an agent's rest from when it is seen to stop working, with no view open", () => {
		useStore.setState({ agents: [agentFixture({ id: "a" })] });
		useAgentAttention.setState({ displayStates: { a: "working" } });
		expect(useAgentRests.getState().agents).toEqual({});
		vi.setSystemTime(2_000_000);
		useAgentAttention.setState({ displayStates: { a: "waiting" } });
		expect(useAgentRests.getState().agents).toEqual({
			a: { kind: "settled", at: 2_000_000 },
		});
		// The rest goes on: nothing new is published.
		const published = useAgentRests.getState();
		vi.setSystemTime(3_000_000);
		useStore.setState({ agentActivity: { a: "waiting" } });
		expect(useAgentRests.getState()).toBe(published);
	});

	it("follows each provider in a plain shell pane by its session id", () => {
		useStore.setState({
			sessionAgent: { long: "claude", plain: null },
			sessionAgentPin: { pinned: "codex" },
			sessionAgentRuntimeState: { long: runtime("working") },
		});
		// One the Host reports nothing on rests from when it was found.
		expect(useAgentRests.getState().sessions).toEqual({
			pinned: { kind: "found", at: 1_000_000 },
		});
		vi.setSystemTime(2_000_000);
		useStore.setState({
			sessionAgentRuntimeState: { long: runtime("waiting") },
		});
		expect(useAgentRests.getState().sessions).toEqual({
			pinned: { kind: "found", at: 1_000_000 },
			long: { kind: "settled", at: 2_000_000 },
		});
	});

	it("stops watching once stopped", () => {
		useStore.setState({ sessionAgent: { s: "claude" } });
		stop();
		useStore.setState({ sessionAgent: { s: "claude", t: "codex" } });
		expect(Object.keys(useAgentRests.getState().sessions)).toEqual(["s"]);
	});
});
