// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useSpaces } from "@/components/spaces/useSpaces";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { spaceRowDetail } from "@/lib/spaces/spaceRowDetail";
import {
	hmuxStandaloneBinding,
	remoteHmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { useStore } from "@/store";

vi.mock("@/lib/spaces/spaceRowDetail", async (importOriginal) => {
	const original =
		await importOriginal<typeof import("@/lib/spaces/spaceRowDetail")>();
	return { spaceRowDetail: vi.fn(original.spaceRowDetail) };
});

const initial = useStore.getState();
const initialAttention = useAgentAttention.getState();
const initialHidden = useHiddenPanes.getState();
const calls = () => vi.mocked(spaceRowDetail).mock.calls.length;
const runtime = (
	attention: HmuxAgentRuntimeState["attention"],
	revision = "1",
): HmuxAgentRuntimeState => ({
	terminalEpoch: "epoch-1",
	revision,
	observedThroughOutputSeq: "1",
	lifecycle: "running",
	activity: "waiting",
	attention,
	source: "provider_event",
});

function seed() {
	useStore.setState({
		spaces: [{ id: "desk-1", name: "One" }],
		activeSpaceId: "desk-1",
		projects: [
			{
				id: "project-1",
				name: "Repo",
				path: "/repo",
				kind: "local",
				isRepo: true,
			},
		],
		agents: [
			{
				id: "agent-1",
				name: "Agent",
				provider: "codex",
				projectId: "project-1",
				worktreePath: "/repo/agent",
				branch: "main",
				sessionId: "agent-session",
				sessionKind: "pty",
			},
		],
		layouts: {
			"desk-1": {
				panels: {
					"term:one": {
						contentComponent: "terminal",
						params: { sessionId: "terminal-session", cwd: "/repo/terminal" },
					},
					"agent:agent-1": { contentComponent: "agent", params: {} },
				},
			},
		},
	});
}

afterEach(() => {
	cleanup();
	useStore.setState(initial, true);
	useAgentAttention.setState(initialAttention, true);
	useHiddenPanes.setState(initialHidden, true);
	vi.clearAllMocks();
});

const unrelatedPublications = {
	"agent activity": () =>
		useStore.getState().setAgentActivity("unrelated", "working"),
	"semantic runtime": () =>
		useStore
			.getState()
			.setSessionAgentRuntimeState("unrelated", runtime("approval_required")),
	title: () =>
		useStore.getState().setSessionTitle("unrelated", "Unrelated title"),
	"detected provider": () =>
		useStore.getState().setSessionAgent("unrelated", "claude"),
	"display state": () =>
		useAgentAttention.getState().applyAttentionResolution({
			displayStates: { unrelated: "working" },
			bumps: [],
			consumedArms: [],
		}),
	"unread episode": () =>
		useAgentAttention.getState().applyAttentionResolution({
			displayStates: {},
			bumps: [{ agentId: "unrelated", kind: "done" }],
			consumedArms: [],
		}),
	acknowledgement: () => useAgentAttention.getState().ack("unrelated"),
};

describe("Spaces row runtime subscriptions", () => {
	it.each(Object.entries(unrelatedPublications))(
		"ignores unrelated %s publications",
		(_name, publish) => {
			seed();
			useAgentAttention.setState({ episodes: { unrelated: 1 } });
			const hook = renderHook(() => useSpaces());
			const rows = hook.result.current;
			const before = calls();
			act(publish);
			expect(hook.result.current).toBe(rows);
			expect(calls() - before).toBe(0);
		},
	);

	it("follows the named provider, semantic attention and runtime removal", () => {
		seed();
		const hook = renderHook(() => useSpaces());
		const terminal = () =>
			hook.result.current.find((row) => row.key === "term:one");
		act(() => {
			useStore.getState().setSessionAgent("terminal-session", "claude");
			useStore.getState().setSessionAgentRuntimeState("terminal-session", {
				...runtime("none"),
				activity: "working",
			});
		});
		expect(terminal()).toMatchObject({
			provider: "claude",
			displayState: "working",
		});
		act(() =>
			useStore.getState().setSessionAgent("terminal-session", "codex"),
		);
		expect(terminal()?.provider).toBe("codex");
		act(() =>
			useStore
				.getState()
				.setSessionAgentRuntimeState(
					"terminal-session",
					runtime("approval_required", "2"),
				),
		);
		expect(terminal()?.displayState).toBe("blocked");
		act(() =>
			useStore
				.getState()
				.setSessionAgentRuntimeState("terminal-session", runtime("none", "3")),
		);
		expect(terminal()?.displayState).toBe("waiting");
		act(() =>
			useStore
				.getState()
				.setSessionAgentRuntimeState("terminal-session", runtime("error", "1")),
		);
		expect(terminal()?.displayState).toBe("waiting");
		act(() => useStore.getState().setSessionAgent("terminal-session", null));
		expect(terminal()?.provider).toBeNull();
		act(() => useStore.getState().forgetSessionRuntime(["terminal-session"]));
		expect(terminal()).toMatchObject({
			provider: null,
			displayState: undefined,
		});
		act(() => {
			useStore.getState().setSessionAgent("terminal-session", "codex");
			useStore
				.getState()
				.setSessionAgentRuntimeState("terminal-session", runtime("none"));
		});
		expect(terminal()).toMatchObject({
			provider: "codex",
			displayState: "waiting",
		});
	});

	const blockedReport = (revision = "1"): HmuxAgentRuntimeState => ({
		...runtime("none", revision),
		programStatus: {
			state: "blocked",
			blocked_kind: "permission",
			app: "codex",
			message: "Run cargo test?",
		},
	});

	it("repeats a program's report on a terminal that is not a registered Agent until it clears", () => {
		seed();
		const hook = renderHook(() => useSpaces());
		const terminal = () =>
			hook.result.current.find((row) => row.key === "term:one");
		act(() => {
			useStore.getState().setSessionAgent("terminal-session", "codex");
			useStore
				.getState()
				.setSessionAgentRuntimeState("terminal-session", blockedReport());
		});
		expect(terminal()).toMatchObject({
			agentId: undefined,
			programStatusKind: "permission",
			programStatusApp: "codex",
			programStatusMessage: "Run cargo test?",
			// The program's words never become Host attention on the row.
			displayState: "waiting",
		});
		act(() =>
			useStore
				.getState()
				.setSessionAgentRuntimeState("terminal-session", runtime("none", "2")),
		);
		expect(terminal()).toMatchObject({
			programStatusKind: undefined,
			programStatusApp: undefined,
			programStatusMessage: undefined,
			displayState: "waiting",
		});
	});

	it("drops a report as soon as no live stream supports it", () => {
		seed();
		const hook = renderHook(() => useSpaces());
		const terminal = () =>
			hook.result.current.find((row) => row.key === "term:one");
		const observation = useStore
			.getState()
			.beginSessionAgentRuntimeObservation("terminal-session");
		act(() => observation.publish(blockedReport()));
		expect(terminal()?.programStatusKind).toBe("permission");
		act(() => observation.dispose());
		expect(terminal()?.programStatusKind).toBeUndefined();
	});

	it("repeats a registered Agent's report on its row without moving its display state", () => {
		seed();
		useAgentAttention.setState({ displayStates: { "agent-1": "working" } });
		const hook = renderHook(() => useSpaces());
		const agent = () =>
			hook.result.current.find((row) => row.key === "agent:agent-1");
		act(() =>
			useStore
				.getState()
				.setSessionAgentRuntimeState("agent-session", blockedReport()),
		);
		expect(agent()).toMatchObject({
			programStatusKind: "permission",
			displayState: "working",
		});
	});

	it("keeps hidden agent activity and unread facts fresh without reclassifying them", () => {
		seed();
		useStore.setState({ layouts: {} });
		useHiddenPanes.getState().markHidden("agent-1", "desk-1", "agent:agent-1");
		const hook = renderHook(() => useSpaces());
		act(() => useStore.getState().setAgentActivity("agent-1", "working"));
		expect(hook.result.current[0]).toMatchObject({
			hidden: true,
			displayState: "working",
			unread: false,
		});
		// A wait is open until it is answered, never unread.
		act(() =>
			useAgentAttention.getState().applyAttentionResolution({
				displayStates: { "agent-1": "blocked" },
				bumps: [{ agentId: "agent-1", kind: "approval" }],
				consumedArms: [],
			}),
		);
		expect(hook.result.current[0]).toMatchObject({
			displayState: "blocked",
			unread: false,
		});
		// While its lead may still answer, the row waits quietly.
		act(() => useAgentAttention.setState({ waitsForLead: { "agent-1": true } }));
		expect(hook.result.current[0]).toMatchObject({ displayState: "waiting" });
		expect(hook.result.current[0].needsPerson).toBeUndefined();
		act(() => useAgentAttention.setState({ waitsForLead: {} }));
		act(() =>
			useAgentAttention.getState().applyAttentionResolution({
				displayStates: { "agent-1": "waiting" },
				bumps: [{ agentId: "agent-1", kind: "done" }],
				consumedArms: [],
				turns: { "agent-1": { terminalEpoch: "terminal-1", completed: 1 } },
			}),
		);
		expect(hook.result.current[0]).toMatchObject({
			displayState: "waiting",
			unread: true,
		});
		act(() => useAgentAttention.getState().ack("agent-1"));
		expect(hook.result.current[0]).toMatchObject({
			displayState: "waiting",
			unread: false,
		});
		act(() =>
			useAgentAttention.getState().applyAttentionResolution({
				displayStates: {},
				bumps: [],
				consumedArms: [],
			}),
		);
		expect(hook.result.current[0]?.displayState).toBe("working");
		act(() =>
			useStore.getState().setSessionTitle("agent-session", "Current task"),
		);
		expect(hook.result.current[0]?.title).toBe("Current task");
	});

	it("offers conversion for an idle standalone agent in one project only in Pro mode", () => {
		seed();
		const binding = hmuxStandaloneBinding("terminal-session", "workspace-1");
		useStore.setState({
			layouts: {
				"desk-1": {
					panels: {
						"term:one": {
							contentComponent: "terminal",
							params: { sessionId: "terminal-session", cwd: "/repo/terminal", binding },
						},
						"term:remote": {
							contentComponent: "terminal",
							params: {
								sessionId: "remote-session",
								cwd: "/repo/terminal",
								binding: remoteHmuxStandaloneBinding(
									"remote-session",
									"workspace-2",
									"host-1",
									"nonce-1",
								),
							},
						},
					},
				},
			},
		});
		for (const sessionId of ["terminal-session", "remote-session"]) {
			useStore.getState().setSessionAgent(sessionId, "codex");
			useStore.getState().setSessionCwd(sessionId, "/repo/terminal");
			useStore.getState().setSessionAgentRuntimeState(sessionId, runtime("none"));
		}
		useStore.getState().setUiPrefs({ interfaceMode: "pro" });
		const hook = renderHook(() => useSpaces());
		const promotion = (key: string) =>
			hook.result.current.find((row) => row.key === key)?.managedPromotion;
		expect(promotion("term:one")).toBe("eligible");
		// A remote standalone shell is never promoted to a local managed session.
		expect(promotion("term:remote")).toBe("hidden");

		act(() => useStore.getState().setUiPrefs({ interfaceMode: "basic" }));
		expect(promotion("term:one")).toBe("hidden");
	});
});
