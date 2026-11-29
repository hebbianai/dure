import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	installAgentRestWatch,
	useAgentRests,
} from "@/lib/agents/agentRestWatch";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { useStore } from "@/store";
import {
	agentFixture,
	hmuxSessionMetadataFixture,
} from "@/test/agentFixtures";
import type { Space } from "@/types";

const runtime = (activity: "working" | "waiting"): HmuxAgentRuntimeState => ({
	terminalEpoch: "terminal-1",
	revision: activity === "working" ? "1" : "2",
	observedThroughOutputSeq: "1",
	lifecycle: "running",
	activity,
	attention: "none",
	source: "provider_event",
});

/** A Space whose saved layout holds a plain shell pane per terminal
 * session, each on its own Hmux Session. */
const shellPanes = (...sessionIds: string[]) => ({
	"space-a": {
		grid: { width: 1200, height: 800 },
		panels: Object.fromEntries(
			sessionIds.map((id) => [
				`term:${id}`,
				{
					contentComponent: "terminal",
					params: {
						sessionId: id,
						cwd: "/app",
						binding: {
							runtime: "hmux_session_v1",
							sessionId: `hmux-${id}`,
							workspaceId: "workspace-1",
						},
					},
				},
			]),
		),
	},
});

let stop: () => void = () => {};

beforeEach(() => {
	vi.useFakeTimers();
	vi.setSystemTime(1_000_000);
	useStore.setState({
		agents: [],
		agentActivity: {},
		spaces: [{ id: "space-a", name: "Main" }] as Space[],
		layouts: {},
		hmuxSessionMetadata: {},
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
			layouts: shellPanes("long", "plain", "pinned"),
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

	it("reads a shell at rest once the Host lists its session ended, whatever its provider last reported", () => {
		useStore.setState({
			layouts: shellPanes("long"),
			sessionAgent: { long: "claude" },
			sessionAgentRuntimeState: { long: runtime("working") },
		});
		expect(useAgentRests.getState().sessions).toEqual({});
		vi.setSystemTime(2_000_000);
		useStore.setState({
			hmuxSessionMetadata: hmuxSessionMetadataFixture({
				sessionId: "hmux-long",
				workspaceId: "workspace-1",
				sessionClass: "standalone",
				lifecycle: "exited",
			}),
		});
		expect(useAgentRests.getState().sessions).toEqual({
			long: { kind: "settled", at: 2_000_000 },
		});
	});

	it("stops watching once stopped", () => {
		useStore.setState({
			layouts: shellPanes("s", "t"),
			sessionAgent: { s: "claude" },
		});
		stop();
		useStore.setState({ sessionAgent: { s: "claude", t: "codex" } });
		expect(Object.keys(useAgentRests.getState().sessions)).toEqual(["s"]);
	});
});

describe("the App", () => {
	// The window owns the watch for its whole life: a list that mounts later
	// only reads it. No view installs it, so this is its one install.
	it("installs the rest watch once for the window's whole life, in every window", () => {
		const app = readFileSync(
			fileURLToPath(new URL("../../App.tsx", import.meta.url)),
			"utf8",
		);
		expect(app).toContain(
			'import { installAgentRestWatch } from "@/lib/agents/agentRestWatch"',
		);
		expect(app).toMatch(
			/\n\s+useEffect\(\(\) => installAgentRestWatch\(\), \[\]\);\n/,
		);
		expect(app.match(/installAgentRestWatch\(/g)).toHaveLength(1);
	});
});
