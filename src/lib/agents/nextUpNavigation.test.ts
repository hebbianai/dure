import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	getDockview: vi.fn(),
	mountedDockviewEntries: vi.fn(),
	navigateToPanel: vi.fn(),
	openAgentPanelOnDesktop: vi.fn(),
	openAgentInWork: vi.fn(async () => {}),
	openWorkRow: vi.fn(async () => {}),
	hidden: {} as Record<string, { paneId: string; desktopId: string; at: number }>,
	storeState: {
		activeSpaceId: "space-a",
		agents: [] as { id: string; name: string }[],
		layouts: {} as Record<string, unknown>,
		sessionAgentRuntimeState: {} as Record<string, unknown>,
		uiPrefs: {} as { interfaceMode?: string },
		spaces: [{ id: "space-a" }, { id: "space-b" }],
	},
}));

vi.mock("@/lib/workspace/dock", () => ({
	openAgentPanelOnDesktop: mocks.openAgentPanelOnDesktop,
}));
vi.mock("@/lib/workspace/dock/panelFocusHandoff", () => ({
	navigateToPanel: mocks.navigateToPanel,
}));
vi.mock("@/lib/workspace/dock/dockRegistry", () => ({
	getDockview: mocks.getDockview,
	mountedDockviewEntries: mocks.mountedDockviewEntries,
}));
vi.mock("@/lib/workspace/pane/hiddenPanesStore", () => ({
	useHiddenPanes: { getState: () => ({ hidden: mocks.hidden }) },
}));
vi.mock("@/lib/work/openWorkConversation", () => ({
	openAgentInWork: mocks.openAgentInWork,
}));
vi.mock("@/lib/work/openWorkRow", () => ({ openWorkRow: mocks.openWorkRow }));
vi.mock("@/store", () => ({
	useStore: { getState: () => mocks.storeState },
}));

import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { goToNextUp, openWaitingAgent, revealAgent } from "@/lib/agents/nextUpNavigation";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import type { FailedStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { managedAgentFixture } from "@/test/agentFixtures";

function agentPanel(panelId: string, agentId: string) {
	const params = { agentRef: { agentId } };
	return {
		id: panelId,
		params,
		api: { component: "agent", getParameters: () => params },
	};
}

function dockview(...panels: ReturnType<typeof agentPanel>[]) {
	return { panels, activePanel: undefined as ReturnType<typeof agentPanel> | undefined };
}

beforeEach(() => {
	vi.clearAllMocks();
	mocks.hidden = {};
	mocks.storeState.activeSpaceId = "space-a";
	mocks.storeState.agents = ["a", "b", "c"].map((id) => ({ id, name: id }));
	mocks.storeState.layouts = {};
	mocks.storeState.sessionAgentRuntimeState = {};
	mocks.mountedDockviewEntries.mockReturnValue([]);
	mocks.getDockview.mockReturnValue(undefined);
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
});

describe("openWaitingAgent (#3113)", () => {
	const terminal = managedAgentFixture({ id: "a", name: "a" });
	const asking = (choices: string[]) => ({
		terminalEpoch: "epoch-1",
		revision: "1",
		observedThroughOutputSeq: "1",
		lifecycle: "running",
		activity: "waiting",
		attention: "approval_required",
		attentionId: "attention-1",
		source: "provider_event",
		approvalRequest: { toolName: "Bash", summary: "cargo test", choices },
	});

	it("opens the agent in Work when Work answers what it asks", () => {
		mocks.storeState.agents = [terminal as { id: string; name: string }];
		mocks.storeState.sessionAgentRuntimeState = { [terminal.sessionId]: asking(["approve", "deny"]) };
		expect(openWaitingAgent("a")).toBe(true);
		expect(mocks.openAgentInWork).toHaveBeenCalledWith(terminal, "conversation");
		expect(mocks.navigateToPanel).not.toHaveBeenCalled();
		expect(mocks.openAgentPanelOnDesktop).not.toHaveBeenCalled();
	});

	it("opens its own terminal in Work, and no Space, for what only that answers (#4173)", () => {
		mocks.storeState.agents = [terminal as { id: string; name: string }];
		mocks.storeState.sessionAgentRuntimeState = { [terminal.sessionId]: asking([]) };
		expect(openWaitingAgent("a")).toBe(true);
		expect(mocks.openAgentInWork).toHaveBeenCalledExactlyOnceWith(terminal, "terminal");
		expect(mocks.navigateToPanel).not.toHaveBeenCalled();
		expect(mocks.openAgentPanelOnDesktop).not.toHaveBeenCalled();
	});

	it("brings forward the pane of an agent that names no runtime of its own", () => {
		expect(openWaitingAgent("a")).toBe(true);
		expect(mocks.openAgentInWork).not.toHaveBeenCalled();
		expect(mocks.openAgentPanelOnDesktop).toHaveBeenCalledTimes(1);
	});

	it.each(["starts", "waits"])("opens the Work row of one that has not started, among the %s (#3532, #3460)", (among) => {
		expect(openWaitingAgent("lost")).toBe(false);
		useFailedStarts.setState({ [among]: new Map([["server\nlost", { agentId: "lost" } as FailedStart]]) });
		expect(openWaitingAgent("lost")).toBe(true);
		expect(mocks.openWorkRow).toHaveBeenCalledExactlyOnceWith({ key: "server\nlost" });
		useFailedStarts.setState(useFailedStarts.getInitialState(), true);
	});

	it.each([
		["pro", "automations"],
		["basic", "work"],
	])("goes to a schedule that waits, where %s has Automations (#3460)", (interfaceMode, tab) => {
		useWindowSidebarStore.setState({ tab: "work" });
		mocks.storeState.uiPrefs = { interfaceMode };
		useFailedStarts.getState().questionsChanged(
			new Map([["run", { scheduleId: "nightly", name: "Nightly", provider: "codex", sinceMs: 1 }]]),
		);
		expect(openWaitingAgent("run")).toBe(true);
		expect(useWindowSidebarStore.getState().tab).toBe(tab);
		useFailedStarts.setState(useFailedStarts.getInitialState(), true);
	});
});

describe("revealAgent", () => {
	it("prefers the agent's pane in the active Space", () => {
		mocks.mountedDockviewEntries.mockReturnValue([
			["space-b", dockview(agentPanel("pane-b", "a"))],
			["space-a", dockview(agentPanel("pane-a", "a"))],
		]);
		expect(revealAgent("a")).toBe(true);
		expect(mocks.navigateToPanel).toHaveBeenCalledWith("space-a", "pane-a");
	});

	it("switches to the Space that holds its only pane", () => {
		mocks.mountedDockviewEntries.mockReturnValue([
			["space-b", dockview(agentPanel("pane-b", "a"))],
		]);
		revealAgent("a");
		expect(mocks.navigateToPanel).toHaveBeenCalledWith("space-b", "pane-b");
	});

	it("restores a hidden pane through the agent opener, in its own Space", () => {
		mocks.hidden = { a: { paneId: "pane-b", desktopId: "space-b", at: 1 } };
		mocks.mountedDockviewEntries.mockReturnValue([
			["space-b", dockview(agentPanel("pane-b", "a"))],
		]);
		revealAgent("a");
		expect(mocks.navigateToPanel).not.toHaveBeenCalled();
		expect(mocks.openAgentPanelOnDesktop).toHaveBeenCalledWith(
			"space-b",
			mocks.storeState.agents[0],
		);
	});

	it("opens in the active Space when a hidden pane's Space is gone", () => {
		mocks.hidden = { a: { paneId: "pane-x", desktopId: "space-deleted", at: 1 } };
		revealAgent("a");
		expect(mocks.openAgentPanelOnDesktop).toHaveBeenCalledWith(
			"space-a",
			mocks.storeState.agents[0],
		);
	});

	it("opens an agent with no pane in the active Space", () => {
		revealAgent("b");
		expect(mocks.openAgentPanelOnDesktop).toHaveBeenCalledWith(
			"space-a",
			mocks.storeState.agents[1],
		);
	});

	it("does nothing for an agent that no longer exists", () => {
		expect(revealAgent("gone")).toBe(false);
		expect(mocks.navigateToPanel).not.toHaveBeenCalled();
		expect(mocks.openAgentPanelOnDesktop).not.toHaveBeenCalled();
	});
});

describe("goToNextUp", () => {
	beforeEach(() => {
		const space = dockview(
			agentPanel("pane-a", "a"),
			agentPanel("pane-b", "b"),
			agentPanel("pane-c", "c"),
		);
		mocks.mountedDockviewEntries.mockReturnValue([["space-a", space]]);
		mocks.getDockview.mockReturnValue(space);
	});

	it("leaves the key alone when nothing waits", () => {
		useAgentAttention.setState({
			displayStates: { a: "working", b: "waiting", c: "working" },
		});
		expect(goToNextUp()).toBe(false);
		expect(mocks.navigateToPanel).not.toHaveBeenCalled();
	});

	it("goes to the agent after the focused one", () => {
		useAgentAttention.setState({
			displayStates: { a: "blocked", b: "working", c: "input" },
		});
		const space = mocks.getDockview();
		space.activePanel = space.panels[0];
		expect(goToNextUp()).toBe(true);
		expect(mocks.navigateToPanel).toHaveBeenLastCalledWith("space-a", "pane-c");
		space.activePanel = space.panels[2];
		goToNextUp();
		expect(mocks.navigateToPanel).toHaveBeenLastCalledWith("space-a", "pane-a");
	});

	it("goes on past a schedule that waits, which takes no focus (#3460)", () => {
		mocks.storeState.uiPrefs = { interfaceMode: "pro" };
		useWindowSidebarStore.setState({ tab: "work" });
		useFailedStarts.getState().questionsChanged(
			new Map([["run", { scheduleId: "nightly", name: "Nightly", provider: "codex", sinceMs: 1 }]]),
		);
		useAgentAttention.setState({ displayStates: { b: "input" }, waitingSince: { b: 2 } });
		expect(goToNextUp()).toBe(true);
		expect(useWindowSidebarStore.getState().tab).toBe("automations");
		expect(mocks.navigateToPanel).not.toHaveBeenCalled();
		goToNextUp();
		expect(mocks.navigateToPanel).toHaveBeenLastCalledWith("space-a", "pane-b");
		useFailedStarts.setState(useFailedStarts.getInitialState(), true);
	});
});
