// @vitest-environment jsdom

import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { act, render, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ProviderConversationRecord } from "@/lib/agents/providerConversationDiscovery";
import { publishConversationTitle } from "@/lib/agents/chat/conversationPresentationState";
import * as layout from "@/lib/hub/sidebarLayout";
import { UNOPENED_DESKTOP, type LayoutSpace, type SidebarLayout } from "@/lib/hub/sidebarLayout";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { forgetToldAgents, noteUntold, offerModel } from "@/lib/hub/modelOffers";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";
import type { Agent, Project } from "@/types";
import { HubSessionBridge } from "@/components/hub/HubSessionBridge";
import * as git from "@/components/hub/useHubGitStatus";
import * as diff from "@/components/hub/useHubFileDiff";
import * as system from "@/lib/ipc/system";
import { useHubSidebarLayout } from "@/components/hub/useHubSidebarLayout";
import { setAgentNotificationsMuted } from "@/lib/agents/agentNotificationMute";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";

const mocks = vi.hoisted(() => ({
	history: { entries: [] as ProviderConversationRecord[], loadState: "ready" },
	spaces: [] as (LayoutSpace & { key: string; kind: "term" | "agent"; agentId?: string; notificationsMuted?: true; titleGiven?: true })[],
}));

// Most fixtures have no open panes, so agent rows use unopened presentation.
vi.mock("@/components/spaces/useSpaces", () => ({ useSpaces: () => mocks.spaces }));
vi.mock("@/components/sessions/useRecentSessionHistory", () => ({
	useRecentSessionHistory: () => mocks.history,
}));

const project: Project = {
	id: "project-1",
	name: "dure-internal",
	path: "/repo",
	kind: "local",
	isRepo: true,
};

/** An agent the way the app registers one: named after its worktree. */
const agent = managedAgentFixture({
	id: "agent-1",
	name: "codex-14",
	provider: "claude",
	projectId: project.id,
	worktreePath: "/repo/.worktrees/codex-14",
	branch: "agent/codex-14",
	conversationId: "conversation-1",
	runtimeBinding: managedBindingFixture({ sessionId: "hmux-1" }),
});

const history: ProviderConversationRecord = {
	provider: "claude",
	id: "conversation-1",
	cwd: "/repo/.worktrees/codex-14",
	title: "결제 API 리트라이 로직 수정",
	mtime: 100,
	resumeCapability: "exact",
	executionLocation: "local",
};

function lastSent(send: ReturnType<typeof vi.fn>): SidebarLayout {
	return send.mock.calls[send.mock.calls.length - 1]?.[0] as SidebarLayout;
}

const working = (message: string): HmuxAgentRuntimeState => ({
	terminalEpoch: "terminal-1", revision: "4", observedThroughOutputSeq: "9",
	lifecycle: "running", activity: "working", attention: "none", source: "provider_event",
	programStatus: { state: "working", message },
});

/** The Host's reading of a turn that failed as the episode `attentionId`. */
const failedAt = (attentionId: string): HmuxAgentRuntimeState => ({
	terminalEpoch: "terminal-1", revision: "4", observedThroughOutputSeq: "9",
	lifecycle: "running", activity: "waiting", attention: "error", attentionId, source: "provider_event",
});

describe("useHubSidebarLayout — mobile presentation", () => {
	beforeEach(() => {
		mocks.spaces = [];
		mocks.history = { entries: [history], loadState: "ready" };
		useStore.setState({
			agents: [agent],
			projects: [project],
			desktops: [],
			sshHosts: [],
			sessionTitle: {},
			pinnedPanes: {},
			sessionAgentRuntimeState: {},
			sessionAgentRuntimeObservers: {},
			sessionActivity: {},
			layouts: {},
		});
		useAgentAttention.setState({
			recoveryWaits: {},
			recoveryHeld: {},
			recoveryKept: {},
			displayStates: {},
			switchingAccount: {},
			turns: {},
			readMarks: {},
			readMarksKnown: {},
		});
	});

	it("sends the observed turn open and unopened, and clears it as soon as the stream goes", () => {
		const id = agent.sessionId;
		const progress = { progress_unconfirmed: true } as HmuxAgentRuntimeState["progress"];
		useAgentAttention.setState({ displayStates: { [agent.id]: "working" } });
		useStore.setState({
			sessionActivity: { [id]: { at: 42, text: "Start" } },
			sessionAgentRuntimeState: { [id]: { ...working("Tests"), progress } },
			sessionAgentRuntimeObservers: { [id]: { stream: "terminal-1" } },
		});
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const shown = () => lastSent(send).placements["hmux-1"].presentation;
		const turn = { workingSinceMs: 42, programReport: "Tests", progressUnconfirmed: true };
		expect(shown()).toMatchObject(turn);
		mocks.spaces = [{
			key: "agent:one", kind: "agent", desktopId: "work", projectName: "Dure",
			title: "Open", hmuxSessionId: "hmux-1", agentId: agent.id,
		}];
		act(() => useStore.setState({ desktops: [{ id: "work", name: "Work" }] }));
		expect(shown()).toMatchObject(turn);
		act(() => useStore.setState({ sessionAgentRuntimeObservers: { [id]: {} } }));
		for (const key of Object.keys(turn)) expect(shown()).not.toHaveProperty(key);
	});

	it("dates a server Chat only from the unanswered message on its own backend", () => {
		const chat = { ...agent, interactionProfile: { kind: "structured_protocol", backendProfileId: "server" } } as Agent;
		const list = directConversations();
		const direct = (profile: string, atMs: number) => ({
			key: profile, source: { profile }, conversation: "cnv", kind: "dm" as const, notSent: false,
			with: [{ kind: "agent" as const, principal: "agent", agentId: chat.id }],
			newest: { author: "me", text: "Go", atMs, seq: 1, files: 0 }, unread: 0, asking: 0, lastReadSeq: 1,
		});
		const state = list.getState();
		const snapshot = { ...state, rows: [direct("local", 99), direct("server", 12)] };
		const read = vi.spyOn(list, "getState").mockReturnValue(snapshot);
		try {
			useAgentAttention.setState({ displayStates: { [chat.id]: "working" } });
			useStore.setState({ agents: [chat], sessionActivity: { [chat.sessionId]: { at: 999, text: "Go" } } });
			const send = vi.fn();
			const { rerender } = renderHook(() => useHubSidebarLayout(send));
			const shown = () => lastSent(send).placements[chat.id].presentation;
			expect(shown()?.workingSinceMs).toBe(12);
			read.mockReturnValue(state);
			rerender();
			expect(shown()).not.toHaveProperty("workingSinceMs");
		} finally {
			read.mockRestore();
		}
	});

	it("sends one layout per five seconds of reports for 30 of 300 agents, and transitions immediately", () => {
		vi.useFakeTimers();
		try {
			const agents = Array.from({ length: 300 }, (_, n) => managedAgentFixture({
				id: `agent-${n}`, projectId: project.id, sessionId: `s${n}`,
				runtimeBinding: managedBindingFixture({ sessionId: `h${n}` }),
			}));
			const busy = agents.slice(0, 30);
			const report = (n: number) => Object.fromEntries(busy.map(({ sessionId }) => [sessionId, working(`Test ${n}`)]));
			useStore.setState({ agents, sessionAgentRuntimeState: report(0) });
			const send = vi.fn();
			const { unmount } = renderHook(() => useHubSidebarLayout(send));
			const displayStates = Object.fromEntries(busy.map(({ id }) => [id, "working" as const]));
			act(() => useAgentAttention.setState({ displayStates }));
			expect(send).toHaveBeenCalledTimes(2);
			for (let n = 1; n <= 60; n++) {
				act(() => vi.advanceTimersByTime(1000));
				act(() => useStore.setState({ sessionAgentRuntimeState: report(n) }));
			}
			expect(send).toHaveBeenCalledTimes(14);
			act(() => vi.advanceTimersByTime(5000));
			expect(lastSent(send).placements.h0.presentation?.programReport).toBe("Test 60");
			act(() => useStore.setState({ sessionAgentRuntimeState: report(60) }));
			act(() => vi.advanceTimersByTime(5000));
			expect(send).toHaveBeenCalledTimes(15);
			act(() => useStore.setState({ sessionAgentRuntimeState: report(61) }));
			act(() => useStore.setState({ sessionAgentRuntimeState: report(62) }));
			act(() => useAgentAttention.setState({ displayStates: {} }));
			expect(lastSent(send).placements.h0.presentation).not.toHaveProperty("programReport");
			act(() => vi.advanceTimersByTime(5000));
			expect(send).toHaveBeenCalledTimes(17);
			unmount();
		} finally {
			vi.useRealTimers();
		}
	});

	it("never holds a report over five seconds across a clock step and sends a question immediately", () => {
		vi.useFakeTimers({ now: 1_800_000 });
		try {
			const say = (runtime: HmuxAgentRuntimeState) =>
				act(() => useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: runtime } }));
			useAgentAttention.setState({ displayStates: { [agent.id]: "working" } });
			say(working("Build"));
			const send = vi.fn();
			const { unmount } = renderHook(() => useHubSidebarLayout(send));
			const shown = () => lastSent(send).placements["hmux-1"].presentation;
			say(working("Test"));
			expect(send).toHaveBeenCalledTimes(1);
			const questionRequest = { questions: [{ question: "Continue?", options: [{ label: "Yes" }, { label: "No" }] }] };
			say({ ...working("Test"), attention: "input_required", attentionId: "q", questionRequest });
			expect(shown()?.question).toEqual({ attentionId: "q", request: questionRequest });
			act(() => vi.advanceTimersByTime(5_000));
			expect(send).toHaveBeenCalledTimes(2);
			say(working("Retry"));
			vi.setSystemTime(600_000);
			say(working("Retried"));
			act(() => vi.advanceTimersByTime(5_000));
			expect(shown()?.programReport).toBe("Retried");
			unmount();
		} finally {
			vi.useRealTimers();
		}
	});

	it("updates the phone title when an unopened Run learns its schedule name", () => {
		mocks.history = { entries: [], loadState: "ready" };
		const run = {
			...agent, name: "scheduled-aaaaaaaaaaaa", nameSupplied: false,
			worktreePath: `/repo/.worktrees/automation-${"a".repeat(64)}`,
		};
		useStore.setState({ agents: [run] });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const title = () => lastSent(send).placements["hmux-1"].title;
		expect(title()).not.toContain("automation-");
		act(() => useStore.setState({ agents: [{ ...run, scheduleName: "Morning triage" }] }));
		expect(title()).toBe("Morning triage");
		act(() => useStore.setState({ agents: [{ ...run, scheduleName: "Morning triage", displayName: "Mine" }] }));
		expect(title()).toBe("Mine");
	});

	it("keeps both repository readers current without redrawing the window", () => {
		const status = vi.spyOn(git, "useHubGitStatus").mockImplementation(() => {});
		const patch = vi.spyOn(diff, "useHubFileDiff").mockImplementation(() => {});
		const send = vi.spyOn(system, "hubSetSidebarLayout").mockResolvedValue();
		try {
			const Shell = vi.fn(() => <HubSessionBridge />);
			const { unmount } = render(<Shell />);
			const [locations] = status.mock.calls[0];
			expect(patch.mock.calls[0][0]).toBe(locations);
			expect(locations.current.get("hmux-1")).toEqual({
				kind: "local", worktreePath: agent.worktreePath,
			});
			expect(send.mock.calls[0][0].placements).toHaveProperty("hmux-1");
			act(() => useStore.setState({ agents: [] }));
			expect(locations.current.has("hmux-1")).toBe(false);
			expect(send).toHaveBeenLastCalledWith(expect.objectContaining({ placements: {} }));
			expect(Shell).toHaveBeenCalledTimes(1);
			unmount();
		} finally {
			send.mockRestore();
			patch.mockRestore();
			status.mockRestore();
		}
	});

	/** #2823: the phone heads its groups by these two, so they are what this
	 * computer's own lists head the row with, for an open pane and an agent
	 * without one. */
	it("sends the repository a row is listed under, not its own copy", () => {
		const repositoryKey = "git.example/acme/atlas";
		const here: Project = { ...project, name: "atlas", repositoryKey };
		const there: Project = {
			...here, id: "project-2", name: "atlas-server", path: "/srv/atlas", kind: "ssh", sshHostId: "build",
		};
		const server = {
			id: "build", name: "build-server", host: "build.test", port: 22, user: "dev",
			auth: "key" as const,
		};
		mocks.spaces = [{
			key: "term:one", kind: "term", desktopId: "work", projectId: there.id, projectName: "atlas",
			title: "Shell", hmuxSessionId: "terminal-1", hostId: "build",
		}];
		useStore.setState({
			desktops: [{ id: "work", name: "Work" }], sshHosts: [server], projects: [here, there],
			agents: [{ ...agent, projectId: there.id }],
		});
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const sent = () => ["terminal-1", "hmux-1"].map((key) => {
			const { project: seat, presentation } = lastSent(send).placements[key];
			return [seat, presentation?.projectId, presentation?.projectName];
		});
		expect(sent()).toEqual([["atlas", here.id, "atlas"], ["atlas", here.id, "atlas"]]);
		expect(lastSent(send).placements["hmux-1"].presentation?.hostLabel).toBe("build-server");

		// Another repository of that name: each says whose it is.
		const other: Project = {
			...project, id: "project-3", name: "atlas", path: "/other", repositoryKey: "git.example/globex/atlas",
		};
		act(() => useStore.setState({
			projects: [here, there, other], agents: [{ ...agent, projectId: other.id }],
		}));
		expect(sent()).toEqual([
			["atlas · acme", here.id, "atlas · acme"],
			["atlas · globex", other.id, "atlas · globex"],
		]);
	});

	it("publishes pin and unpin changes for the exact Space and pane", () => {
		mocks.spaces = [{
			key: "term:one", kind: "term", desktopId: "work", projectName: "Dure",
			title: "Pinned terminal", hmuxSessionId: "terminal-1",
		}];
		useStore.setState({ desktops: [{ id: "work", name: "Work" }], agents: [] });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const presentation = () => lastSent(send).placements["terminal-1"].presentation;
		expect(presentation()).toMatchObject({ pinned: false });
		act(() => useStore.setState({ pinnedPanes: { "other:term:one": true } }));
		expect(presentation()).toMatchObject({ pinned: false });
		act(() => useStore.setState({ pinnedPanes: { "work:term:one": true } }));
		expect(presentation()).toMatchObject({ pinned: true });
		act(() => useStore.setState({ pinnedPanes: {} }));
		expect(presentation()).toMatchObject({ pinned: false });
	});

	it("sends the same pin order without a pane, including changes while unopened", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const presentation = () => lastSent(send).placements["hmux-1"].presentation;
		act(() => useStore.getState().setAgentPinned("other", agent.id, true));
		expect(presentation()?.pinned).not.toBe(true);
		act(() => useStore.getState().setAgentPinned("local", agent.id, true));
		expect(presentation()).toMatchObject({ pinned: true, pinOrder: 1 });
		act(() => useStore.getState().setAgentPinned("other", agent.id, false));
		expect(presentation()).toMatchObject({ pinned: true, pinOrder: 0 });
		act(() => useStore.getState().setAgentPinned("local", agent.id, false));
		expect(presentation()?.pinned).toBe(false);
		expect(presentation()?.pinOrder).toBeUndefined();
	});

	it("publishes updated pinOrder to the phone when pinned agents are reordered (#5685)", () => {
		const second = managedAgentFixture({
			id: "agent-2",
			name: "second",
			provider: "claude",
			projectId: project.id,
			worktreePath: "/repo/.worktrees/second",
			branch: "agent/second",
			runtimeBinding: managedBindingFixture({ sessionId: "hmux-2" }),
		});
		useStore.setState({ agents: [agent, second] });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const pinOrderOf = (sessionId: string) => lastSent(send).placements[sessionId]?.presentation?.pinOrder;

		act(() => {
			useStore.getState().setAgentPinned("local", agent.id, true);
			useStore.getState().setAgentPinned("local", second.id, true);
		});
		expect([pinOrderOf("hmux-1"), pinOrderOf("hmux-2")]).toEqual([0, 1]);

		act(() => {
			useStore.getState().placeAgentPin("local", second.id, {
				profile: "local",
				agentId: agent.id,
				position: "before",
			});
		});
		expect([pinOrderOf("hmux-1"), pinOrderOf("hmux-2")]).toEqual([1, 0]);
	});

	it("shows an agent's pane pinned by the agent's pin, not by a pin of the pane", () => {
		mocks.spaces = [{
			key: "agent:agent-1", kind: "agent", desktopId: "work", projectName: "Dure",
			title: "codex-14", agentId: agent.id, hmuxSessionId: "hmux-1",
		}];
		useStore.setState({ desktops: [{ id: "work", name: "Work" }] });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const presentation = () => lastSent(send).placements["hmux-1"].presentation;
		expect(presentation()).toMatchObject({ pinned: false });
		act(() => useStore.getState().setAgentPinned("local", agent.id, true));
		expect(presentation()).toMatchObject({ pinned: true, pinOrder: 0 });
		act(() => useStore.getState().setAgentPinned("local", agent.id, false));
		expect(presentation()).toMatchObject({ pinned: false });
	});

	it("names a server once its backend profile is found, without an agent there", () => {
		const server = {
			id: "build", name: "Build box", host: "build.test", port: 22, user: "dev",
			auth: "key" as const,
		};
		useStore.setState({ agents: [], sshHosts: [server] });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		expect(lastSent(send).servers).toEqual([]);
		const profiles = [testDureBackendProfile("build-backend", "ssh", {
			target: {
				source: "ssh", hostId: "build-backend", appHostId: "build",
				remote: { host: "build.test", port: 22, user: "dev" },
			},
		})];
		act(() => useBackendCompatibilityStore.setState({ profiles }));
		expect(lastSent(send).servers).toEqual([
			{ box_id: "build", backend_profile_id: "build-backend", name: "Build box" },
		]);
		// The next pass finds the same, so nothing is sent again.
		const sent = send.mock.calls.length;
		act(() => useBackendCompatibilityStore.setState({ profiles: [...profiles] }));
		expect(send).toHaveBeenCalledTimes(sent);
		useBackendCompatibilityStore.setState({ profiles: [] });
	});

	it("tells the phone an agent's last prompt is a message, not a path", () => {
		useStore.setState({ sessionActivity: { [agent.sessionId]: { text: "Fix the retry" } } });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		expect(lastSent(send).placements["hmux-1"].presentation).toMatchObject({
			detail: "Fix the retry",
			detailSource: "activity",
		});
		useStore.setState({ sessionActivity: {} });
	});

	/** #287: the account line is what lets a phone offer the switch, and it
	 * follows the selector's state — including a switch queued behind a turn. */
	it("publishes the session's account line and its queued switch", () => {
		useStore.setState({
			accounts: [
				{ id: "acct-work", provider: "claude", name: "Work", dir: "/profiles/work" },
				{ id: "acct-spare", provider: "claude", name: "Spare", dir: "/profiles/spare" },
			],
			agents: [{
				...agent,
				runtimeBinding: managedBindingFixture({ sessionId: "hmux-1", credentialId: "acct-work" }),
			}],
		});
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const account = () => lastSent(send).placements["hmux-1"].presentation?.account;
		expect(account()).toEqual({ label: "Work" });
		act(() => useStore.setState((state) => ({
			agents: state.agents.map((one) => ({
				...one,
				pendingCredentialSwitch: { targetCredentialId: "acct-spare", sourceCredentialId: "acct-work" },
			} as typeof one)),
		})));
		expect(account()).toEqual({ label: "Work", pending: { label: "Spare" } });
		expect(JSON.stringify(lastSent(send))).not.toContain("/profiles/");
	});

	/** #3902: the phone has no act for a change that ended without applying,
	 * so its waiting line goes the moment the change ends. */
	it("stops publishing a queued switch as soon as the agent's backend ends it", () => {
		const waiting = {
			changeId: "change-1",
			askedRevision: 7,
			choice: { account: { id: "acct-spare" } },
			askedAtMs: 1,
			deadlineMs: 2,
		};
		const keep = (atRest: object) =>
			act(() => useStore.setState((state) => ({
				agents: state.agents.map((one) => ({ ...one, atRest } as typeof one)),
			})));
		useStore.setState({
			accounts: [
				{ id: "acct-work", provider: "claude", name: "Work", dir: "/profiles/work" },
				{ id: "acct-spare", provider: "claude", name: "Spare", dir: "/profiles/spare" },
			],
			agents: [{
				...agent,
				runtimeBinding: managedBindingFixture({ sessionId: "hmux-1", credentialId: "acct-work" }),
			}],
		});
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const account = () => lastSent(send).placements["hmux-1"].presentation?.account;
		keep(waiting);
		expect(account()).toEqual({ label: "Work", pending: { label: "Spare" } });
		keep({ ...waiting, cause: "deadline_passed" });
		expect(account()).toEqual({ label: "Work" });
	});

	/** #3901: a remote backend's folders are its own. Its login is no account
	 * of this computer's for having its folder's name. */
	it("names a remote backend's login by its ID, not by this computer's account whose folder has that name", () => {
		const remote = {
			id: "project-remote", name: "srv", path: "/srv/app", kind: "ssh", sshHostId: "host-1", isRepo: true,
		} as Project;
		const onFolder = { ...agent, runtimeBinding: managedBindingFixture({ sessionId: "hmux-1", credentialId: "claude-work" }) };
		useStore.setState({
			projects: [project, remote],
			accounts: [
				{ id: "acct-personal", provider: "claude", name: "Personal", dir: "/profiles/claude-work" },
			],
			agents: [onFolder],
		});
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const presentation = () => lastSent(send).placements["hmux-1"].presentation;
		act(() =>
			useAgentAttention.getState().setRecoveryFacts({
				waits: {}, signedOutSwitches: {}, unknown: {},
				held: { [agent.id]: "pinned" }, kept: { [agent.id]: true },
			}),
		);
		// On this computer the folder's name is that account.
		expect(presentation()).toMatchObject({ account: { label: "Personal" }, heldAccount: "Personal" });
		act(() => useStore.setState({
			agents: [{
				...onFolder,
				projectId: remote.id,
				runtimeBinding: {
					...onFolder.runtimeBinding, source: "ssh", hostId: "host-1", backendProfileId: "remote-box",
				} as Agent["runtimeBinding"],
			}],
		}));
		expect(presentation()).toMatchObject({ account: { label: "claude-work" }, heldAccount: "claude-work" });
	});

	/** #626: the phone's home answers the approval the row waits on, so the
	 * row carries the Host's attention id and request while it is pending. */
	it("publishes the Host's pending approval and drops it once answered", () => {
		const waiting = {
			terminalEpoch: "terminal-1", revision: "4", observedThroughOutputSeq: "9",
			lifecycle: "running", activity: "waiting", attention: "approval_required",
			attentionId: "attention-7", source: "provider_event",
			approvalRequest: { toolName: "Bash", summary: "cargo test", choices: ["approve", "deny"], dialogName: "approve Bash: cargo test" },
		} as const;
		useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: waiting } });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const approval = () => lastSent(send).placements["hmux-1"].presentation?.approval;
		expect(approval()).toEqual({
			attentionId: "attention-7",
			request: { toolName: "Bash", summary: "cargo test", choices: ["approve", "deny"], dialogName: "approve Bash: cargo test" },
		});
		act(() => useStore.setState({
			sessionAgentRuntimeState: {
				[agent.sessionId]: { ...waiting, revision: "5", activity: "working", attention: "none", attentionId: undefined, approvalRequest: undefined },
			},
		}));
		expect(approval()).toBeUndefined();
	});

	/** #2011: the phone's alert says what the agent asks. */
	it("publishes the Host's pending question and drops it once answered", () => {
		const questionRequest = {
			questions: [{ question: "Which database?", options: [{ label: "PostgreSQL" }, { label: "SQLite" }] }],
		};
		const waiting = {
			terminalEpoch: "terminal-1", revision: "4", observedThroughOutputSeq: "9",
			lifecycle: "running", activity: "waiting", attention: "input_required",
			attentionId: "attention-8", source: "provider_event", questionRequest,
		} as const;
		useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: waiting } });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const question = () => lastSent(send).placements["hmux-1"].presentation?.question;
		expect(question()).toEqual({ attentionId: "attention-8", request: questionRequest });
		act(() => useStore.setState({
			sessionAgentRuntimeState: {
				[agent.sessionId]: { ...waiting, revision: "5", activity: "working", attention: "none", attentionId: undefined, questionRequest: undefined },
			},
		}));
		expect(question()).toBeUndefined();
	});

	/** #882: the phone says a dialog is open in the agent's terminal while
	 * the Host waits on one, and drops it once the dialog is answered. */
	it("publishes the Host's wait for a terminal dialog and drops it once answered", () => {
		const dialog = {
			terminalEpoch: "terminal-1", revision: "4", observedThroughOutputSeq: "9",
			lifecycle: "running", activity: "waiting", attention: "input_required",
			attentionId: "attention-4", source: "provider_event", inputReason: "terminal_dialog",
		} as const;
		useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: dialog } });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const terminalDialog = () => lastSent(send).placements["hmux-1"].presentation?.terminalDialog;
		expect(terminalDialog()).toBe(true);
		act(() => useStore.setState({
			sessionAgentRuntimeState: {
				[agent.sessionId]: { ...dialog, revision: "5", attention: "none", attentionId: undefined, inputReason: undefined },
			},
		}));
		expect(terminalDialog()).toBeUndefined();
	});

	/** #1036: the phone says how many messages unsent text holds while the
	 * Host waits on the person for them, and drops it once that text is
	 * sent or cleared. */
	it("publishes the Host's wait for held messages with their count and drops it once released", () => {
		const held = {
			terminalEpoch: "terminal-1", revision: "4", observedThroughOutputSeq: "9",
			lifecycle: "running", activity: "waiting", attention: "input_required",
			attentionId: "attention-4", source: "provider_event", inputReason: "held_prompts",
			heldPrompts: { count: 6, sinceUnixMs: 1_000 },
		} as const;
		useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: held } });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const presentation = () => lastSent(send).placements["hmux-1"].presentation;
		expect(presentation()?.heldPrompts).toBe(6);
		expect(presentation()?.terminalDialog).toBeUndefined();
		act(() => useStore.setState({
			sessionAgentRuntimeState: {
				[agent.sessionId]: { ...held, revision: "5", attention: "none", attentionId: undefined, inputReason: undefined, heldPrompts: undefined },
			},
		}));
		expect(presentation()?.heldPrompts).toBeUndefined();
	});

	/** #729: the phone honours the computer's mute for its own alerts, so the
	 * row carries it while muted and drops it once unmuted. */
	it("publishes the agent's notification mute for open and unopened rows", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const muted = (key: string) => lastSent(send).placements[key].presentation?.notificationsMuted;
		expect(muted("hmux-1")).toBeUndefined();
		act(() => setAgentNotificationsMuted(agent.id, true));
		expect(muted("hmux-1")).toBe(true);
		act(() => setAgentNotificationsMuted(agent.id, false));
		expect(muted("hmux-1")).toBeUndefined();

		// An open row carries the flag its sidebar row was given.
		mocks.spaces = [{
			key: "term:one", kind: "term", desktopId: "work", projectName: "Dure",
			title: "Open agent", hmuxSessionId: "terminal-1", notificationsMuted: true,
		}];
		act(() => useStore.setState({ desktops: [{ id: "work", name: "Work" }] }));
		expect(muted("terminal-1")).toBe(true);
	});

	/** #2247: a phone keeps a title a person gave over the name a full Host
	 * knows the agent by, so each row says whether its title is one, open or
	 * unopened. A title Dure made up says nothing. */
	it("publishes that a person gave a row's title, and takes it back with the name", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const published = () => {
			const { presentation } = lastSent(send).placements["hmux-1"];
			return presentation?.titleGiven;
		};
		const named = (patch: Partial<typeof agent>) =>
			act(() => useStore.setState({ agents: [{ ...agent, ...patch }] }));
		expect(published()).toBeUndefined();
		named({ displayName: "Release QA" });
		expect(published()).toBe(true);
		expect(lastSent(send).placements["hmux-1"].title).toBe("Release QA");
		named({ displayName: "Fix the login", suggestedName: "Fix the login" });
		expect(published()).toBeUndefined();

		mocks.spaces = [{
			key: "agent:one", kind: "term", desktopId: "work", projectName: "Dure",
			title: "Release QA", hmuxSessionId: "hmux-1", agentId: agent.id,
		} as (typeof mocks.spaces)[number]];
		act(() => useStore.setState({ desktops: [{ id: "work", name: "Work" }] }));
		named({ displayName: "Release QA" });
		expect(published()).toBe(true);
		named({});
		expect(published()).toBeUndefined();
		// A user-set pane title override marks titleGiven on open terminal panes too (#2690).
		mocks.spaces = [{
			key: "term:one", kind: "term", desktopId: "work", projectName: "Dure",
			title: "Deploy logs", hmuxSessionId: "hmux-1", titleGiven: true,
		}];
		act(() => useStore.setState({ desktops: [{ id: "work", name: "Work" }] }));
		expect(lastSent(send).placements["hmux-1"].title).toBe("Deploy logs");
		expect(published()).toBe(true);
	});

	/** #4149: the phone calls nobody while the agent's lead may answer. */
	it("publishes that an Agent waits for its lead for open and unopened rows", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const waits = () => lastSent(send).placements["hmux-1"].presentation?.waitsForLead;
		expect(waits()).toBeUndefined();
		act(() => useAgentAttention.setState({ waitsForLead: { [agent.id]: true } }));
		expect(waits()).toBe(true);
		mocks.spaces = [{
			key: "agent:one", kind: "term", desktopId: "work", projectName: "Dure",
			title: "Open agent", hmuxSessionId: "hmux-1", agentId: agent.id,
		} as (typeof mocks.spaces)[number]];
		act(() => useStore.setState({ desktops: [{ id: "work", name: "Work" }] }));
		expect(waits()).toBe(true);
		act(() => useAgentAttention.setState({ waitsForLead: {} }));
		expect(waits()).toBeUndefined();
	});

	/** #726: the phone's needs-person authority leaves out an error the
	 * computer's backend continues after the reset, so each Agent row carries
	 * that backend's wait, open or unopened, and drops it once it ends. */
	it("publishes each Agent's recovery wait for open and unopened rows", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const wait = (key: string) => lastSent(send).placements[key].presentation?.continuesAtMs;
		expect(wait("hmux-1")).toBeUndefined();
		act(() =>
			useAgentAttention.getState().setRecoveryFacts({
				waits: { [agent.id]: 1_700_000_600_000 },
				signedOutSwitches: {},
				unknown: {},
			}),
		);
		expect(wait("hmux-1")).toBe(1_700_000_600_000);

		// An open pane carries the backend's wait, not the row's words for it.
		mocks.spaces = [{
			key: "agent:one", kind: "term", desktopId: "work", projectName: "Dure",
			title: "Open agent", hmuxSessionId: "hmux-1", agentId: agent.id,
		} as (typeof mocks.spaces)[number]];
		act(() => useStore.setState({ desktops: [{ id: "work", name: "Work" }] }));
		expect(wait("hmux-1")).toBe(1_700_000_600_000);
		act(() =>
			useAgentAttention
				.getState()
				.setRecoveryFacts({ waits: {}, signedOutSwitches: {}, unknown: {} }),
		);
		expect(wait("hmux-1")).toBeUndefined();
	});

	/** #3928: this desktop marks a resting agent idle in its own lists; the
	 * phone is told what its session does. */
	it("tells the phone that a resting Agent's session ended and since when it rests, open or unopened", () => {
		useAgentAttention.setState({ displayStates: { [agent.id]: "exited" }, restingSince: { [agent.id]: 5 } });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const state = () => lastSent(send).placements["hmux-1"].presentation;
		expect(state()).toMatchObject({ displayState: "exited", restingSinceMs: 5 });
		mocks.spaces = [{
			key: "agent:one", kind: "term", desktopId: "work", projectName: "Dure", displayState: "waiting",
			title: "Open agent", hmuxSessionId: "hmux-1", agentId: agent.id,
		} as (typeof mocks.spaces)[number]];
		act(() => useStore.setState({ desktops: [{ id: "work", name: "Work" }] }));
		expect(state()).toMatchObject({ displayState: "exited", restingSinceMs: 5 });
		// After a failed turn the phone shows and counts it as before the rest.
		act(() => useAgentAttention.setState({ restingAfterFailure: { [agent.id]: true } }));
		expect(state()).toMatchObject({ displayState: "error", restingSinceMs: 5 });
		act(() => useAgentAttention.setState({ restingSince: {}, restingAfterFailure: {} }));
		expect(state()).toMatchObject({ displayState: "exited" });
		expect(state()).not.toHaveProperty("restingSinceMs");
	});

	/** #2056: a result read on the desktop leaves the phone's Has a result:
	 * each Agent row carries its backend's read mark in the turn count its
	 * runtime counts now, open or unopened, once that mark is known here. */
	it("publishes how far the person read each Agent's turns once its backend's marks are known", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const read = (key: string) => lastSent(send).placements[key].presentation?.read;
		act(() =>
			useAgentAttention.setState({
				turns: { [agent.id]: { terminalEpoch: "terminal-1", completed: 3 } },
			}),
		);
		// Until the backend's marks are read, the phone keeps its own record.
		expect(read("hmux-1")).toBeUndefined();
		act(() =>
			useAgentAttention
				.getState()
				.setReadMarks(new Map([[agent.id, { "terminal-1": 2 }]])),
		);
		expect(read("hmux-1")).toEqual({ terminalEpoch: "terminal-1", turns: 3, readThrough: 2 });
		act(() => useAgentAttention.getState().ack(agent.id));
		expect(read("hmux-1")).toEqual({ terminalEpoch: "terminal-1", turns: 3, readThrough: 3 });

		mocks.spaces = [{
			key: "agent:one", kind: "term", desktopId: "work", projectName: "Dure",
			title: "Open agent", hmuxSessionId: "hmux-1", agentId: agent.id,
		} as (typeof mocks.spaces)[number]];
		act(() => useStore.setState({ desktops: [{ id: "work", name: "Work" }] }));
		expect(read("hmux-1")).toEqual({ terminalEpoch: "terminal-1", turns: 3, readThrough: 3 });
	});

	/** #1329: a phone row names the account a held agent waits for and why,
	 * as the desktop's rows do, and its switch shows the agent's pin wherever
	 * the agent's backend listed it. */
	it("publishes why recovery holds an Agent, its account and its pin, open or unopened", () => {
		useStore.setState({
			accounts: [
				{ id: "acct-work", provider: "claude", name: "Work", dir: "/profiles/work" },
			],
			agents: [{
				...agent,
				runtimeBinding: managedBindingFixture({ sessionId: "hmux-1", credentialId: "acct-work" }),
			}],
		});
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const presentation = (key: string) => lastSent(send).placements[key].presentation;
		// Until its backend lists pins, the phone is not offered the switch.
		expect(presentation("hmux-1")?.agentSettings).toEqual(["notifications_muted"]);
		act(() =>
			useAgentAttention.getState().setRecoveryFacts({
				waits: { [agent.id]: 1_700_000_600_000 },
				signedOutSwitches: {},
				unknown: {},
				held: { [agent.id]: "pinned" },
				kept: { [agent.id]: true },
			}),
		);
		expect(presentation("hmux-1")).toMatchObject({
			continuesAtMs: 1_700_000_600_000,
			heldReason: "pinned",
			heldAccount: "Work",
			recoveryPinned: true,
			agentSettings: ["recovery_pinned", "notifications_muted"],
		});

		mocks.spaces = [{
			key: "agent:one", kind: "term", desktopId: "work", projectName: "Dure",
			title: "Open agent", hmuxSessionId: "hmux-1", agentId: agent.id,
		} as (typeof mocks.spaces)[number]];
		act(() => useStore.setState({ desktops: [{ id: "work", name: "Work" }] }));
		expect(presentation("hmux-1")).toMatchObject({
			heldReason: "pinned",
			heldAccount: "Work",
			recoveryPinned: true,
		});
		// Unpinned and moved on: the switch stays, off, and the hold goes.
		act(() =>
			useAgentAttention.getState().setRecoveryFacts({
				waits: {},
				signedOutSwitches: {},
				unknown: {},
				kept: { [agent.id]: false },
			}),
		);
		expect(presentation("hmux-1")?.agentSettings).toEqual([
			"recovery_pinned",
			"notifications_muted",
		]);
		const wire = JSON.stringify(presentation("hmux-1"));
		for (const gone of ["heldReason", "heldAccount", "recoveryPinned", "limitResetsAtMs"]) {
			expect(wire).not.toContain(gone);
		}
		// Recovery off, model-group limit reached: carried to the phone while
		// the Host's reading stands at that same failed turn (#4708).
		const resetsAtMs = Date.now() + 3_600_000;
		act(() => {
			useAgentAttention.setState({ displayStates: { [agent.id]: "error" } });
			useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: failedAt("attention-1") } });
			useAgentAttention.getState().setRecoveryFacts({
				waits: {},
				signedOutSwitches: {},
				unknown: {},
				limitsReached: {
					[agent.id]: {
						agentId: agent.id,
						terminalEpoch: "terminal-1",
						attentionId: "attention-1",
						resetsAtMs,
					},
				},
			});
		});
		expect(presentation("hmux-1")?.limitResetsAtMs).toBe(resetsAtMs);
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "limit" } }));
		expect(presentation("hmux-1")).toMatchObject({ displayState: "error", atLimit: true, limitResetsAtMs: resetsAtMs });
		act(() => useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: failedAt("attention-2") } }));
		expect(presentation("hmux-1")?.limitResetsAtMs).toBeUndefined();
	});

	it("publishes a changed Chat cause without rebuilding the layout on equivalent readings", () => {
		const chat = { ...agent, interactionProfile: {
			kind: "structured_protocol", backendProfileId: "server", interactionSessionId: "chat",
		} } as Agent;
		const tier = (status: number) => ({ server: { [chat.id]: {
			agentId: chat.id, interactionSessionId: "chat", timelineEpoch: "epoch", turnCompletedSequence: "1",
			lifecycle: "running", activity: "waiting", attention: "error",
			turnFailure: { reason: "provider_error", cause: { status, error: null, requiredRuntimeVersion: null, words: null } },
		} } } as const);
		useAgentAttention.setState({ displayStates: { [chat.id]: "error" } });
		useStore.setState({ agents: [chat], structuredAgentRuntimeTiers: tier(400) });
		const send = vi.fn();
		const build = vi.spyOn(layout, "buildSidebarLayout");
		try {
			renderHook(() => useHubSidebarLayout(send));
			const shown = () => lastSent(send).placements[chat.id].presentation?.turnFailure;
			expect(shown()).toEqual({ reason: "provider_error", status: 400 });
			build.mockClear();
			act(() => useStore.setState({ structuredAgentRuntimeTiers: tier(400) }));
			expect(build).not.toHaveBeenCalled();
			act(() => useStore.setState({ structuredAgentRuntimeTiers: tier(503) }));
			expect(shown()).toEqual({ reason: "provider_error", status: 503 });
		} finally {
			build.mockRestore();
		}
	});

	it("publishes the terminal turn reason only for a current failure", () => {
		const send = vi.fn();
		useStore.setState({ sessionAgentRuntimeState: {
			[agent.sessionId]: { ...failedAt("failed-1"), turnFailure: "rate_limit" },
		} });
		useAgentAttention.setState({ displayStates: { [agent.id]: "limit" } });
		renderHook(() => useHubSidebarLayout(send));
		const shown = () => lastSent(send).placements["hmux-1"].presentation;
		expect(shown()).toMatchObject({ displayState: "error", atLimit: true, turnFailure: { reason: "rate_limit" } });
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "working" } }));
		expect(shown()).not.toHaveProperty("turnFailure");
	});

	/** #4708: Claude's own limit dialog reaches the phone as a turn the limit
	 * stopped, open or unopened; any other dialog stays a dialog. */
	it("sends an agent at Claude's own limit dialog as stopped at its limit", () => {
		const dialog = (attentionId: string, terminalEpoch = "terminal-1"): HmuxAgentRuntimeState => ({
			...failedAt(attentionId), terminalEpoch, attention: "input_required", inputReason: "terminal_dialog",
		});
		const show = (runtime: HmuxAgentRuntimeState, displayState: "input" | "waiting" | "unknown" = "input") => act(() => {
			useAgentAttention.setState({ displayStates: { [agent.id]: displayState } });
			useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: runtime } });
		});
		const limit = (resetsAtMs: number) => act(() => useAgentAttention.getState().setRecoveryFacts({
			waits: {},
			signedOutSwitches: {},
			unknown: {},
			limitsReached: {
				[agent.id]: { agentId: agent.id, terminalEpoch: "terminal-1", attentionId: "dialog-1", resetsAtMs },
			},
		}));
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const says = () => {
			const { displayState, atLimit, limitResetsAtMs, terminalDialog } = lastSent(send).placements["hmux-1"].presentation ?? {};
			return { displayState, atLimit, limitResetsAtMs, terminalDialog };
		};
		const plain = { displayState: "input", atLimit: undefined, limitResetsAtMs: undefined, terminalDialog: true };
		show(dialog("dialog-1"));
		expect(says()).toEqual(plain);
		const resetsAtMs = Date.now() + 3_600_000;
		limit(resetsAtMs);
		const limited = { displayState: "error", atLimit: true, limitResetsAtMs: resetsAtMs, terminalDialog: undefined };
		expect(says()).toEqual(limited);
		show(dialog("dialog-2"));
		expect(says()).toEqual(plain);
		show(dialog("dialog-1", "terminal-2"));
		expect(says()).toEqual(plain);
		// It went on before its backend's lists were read again.
		show({ ...dialog("dialog-1"), attention: "none", attentionId: undefined, inputReason: undefined }, "waiting");
		expect(says()).toEqual({ ...plain, displayState: "waiting", terminalDialog: undefined });
		// The desktop lost sight of the session; the last reading is still kept.
		show(dialog("dialog-1"), "unknown");
		expect(says()).toMatchObject({ displayState: "unknown", limitResetsAtMs: undefined });
		show(dialog("dialog-1"));
		expect(says()).toEqual(limited);
		limit(Date.now() - 1);
		expect(says()).toEqual(plain);
	});

	/** #4588: the phone's card of a Chat agent says when the limit that
	 * stopped it resets, only while it stands on that failure. */
	it("sends a Chat agent's limit reset while it is in error", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const sent = () => lastSent(send).placements["hmux-1"].presentation?.limitResetsAtMs;
		const facts = { waits: {}, signedOutSwitches: {}, unknown: {} };
		const resetsAtMs = 1_700_000_900_000;
		const limit = { agentId: agent.id, terminalEpoch: "interaction-1:timeline-1", attentionId: "failed-1", resetsAtMs };
		act(() => {
			useAgentAttention.setState({ displayStates: { [agent.id]: "error" } });
			useAgentAttention.getState().setRecoveryFacts({ ...facts, chatLimits: { [agent.id]: limit } });
		});
		expect(sent()).toBe(resetsAtMs);
		expect(useAgentAttention.getState().recoveryLimits).toEqual({});
		// It went on before its backend's lists were read again.
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "working" } }));
		expect(sent()).toBeUndefined();
		// The desktop's own name for a failure at a limit, such as a resting agent's.
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "limit" } }));
		expect(sent()).toBe(resetsAtMs);
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "error" } }));
		expect(sent()).toBe(resetsAtMs);
		// Resting or active limit-reached states still carry the Chat reset time and atLimit (#4724).
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "limit" } }));
		expect(sent()).toBe(resetsAtMs);
		expect(lastSent(send).placements["hmux-1"].presentation?.atLimit).toBe(true);
		act(() => useAgentAttention.getState().setRecoveryFacts(facts));
		expect(sent()).toBeUndefined();
	});

	it("sends that an agent wasn't told to go on after its change of model, until it works (#4621)", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const sent = () => lastSent(send).placements["hmux-1"].presentation?.goOnUntold;
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "waiting" } }));
		expect(sent()).toBeUndefined();
		act(() => noteUntold(agent.id));
		expect(sent()).toBe(true);
		// One that ended is told nothing any more; one that rests wakes.
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "exited" } }));
		expect(sent()).toBeUndefined();
		act(() => useAgentAttention.setState({ restingSince: { [agent.id]: 5 } }));
		expect(sent()).toBe(true);
		act(() => useAgentAttention.setState({ restingSince: {} }));
		act(() => forgetToldAgents({ [agent.id]: "working" }));
		expect(sent()).toBeUndefined();
	});

	it("sends that the backend's word to go on was missed, until the agent has worked (#4621)", () => {
		const fenced = { ...agent, runtimeBinding: managedBindingFixture({ sessionId: "hmux-1", stopFence: stopFenceFixture() }) };
		const waiting = { ...working("x"), terminalEpoch: stopFenceFixture().terminalEpoch, activity: "waiting" as const };
		useStore.setState({
			agents: [fenced],
			sessionAgentRuntimeState: { [agent.sessionId]: waiting },
			sessionScheduleNotices: { [agent.sessionId]: { local: {
				ownerKey: agentRuntimePresentationOwnerKey(fenced), routeAuthority: testDureBackendRouteAuthority("backend", "generation"),
				selectionRevision: 4, state: "failed", revision: 2, turn: true,
			} } },
		});
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const sent = () => lastSent(send).placements["hmux-1"].presentation?.goOnUntold;
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "waiting" } }));
		expect(sent()).toBe(true);
		// One that may have arrived is not said to be missed.
		const notices = useStore.getState().sessionScheduleNotices;
		const uncertain = { ...notices[agent.sessionId].local, state: "uncertain" as const };
		act(() => useStore.setState({ sessionScheduleNotices: { [agent.sessionId]: { local: uncertain } } }));
		expect(sent()).toBeUndefined();
		act(() => useStore.setState({ sessionScheduleNotices: notices }));
		expect(sent()).toBe(true);
		act(() => useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: { ...waiting, turnCompletedCount: "1" } } }));
		expect(sent()).toBeUndefined();
		act(() => useStore.setState({ sessionScheduleNotices: {} }));
	});

	it("sends that a stopped agent's change of model waits, and no offer beside it (#4621)", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const sent = () => lastSent(send).placements["hmux-1"].presentation;
		const waits = { group: "Claude and GPT models", name: "Gemini 4 Neon", after: "work", told: true } as const;
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "limit" } }));
		let withdraw = () => {};
		act(() => { withdraw = offerModel(agent.id, { waits }); });
		expect(sent()?.modelChangeWaits).toEqual(waits);
		expect(sent()?.goOnWithModel).toBeUndefined();
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "working" } }));
		expect(sent()?.modelChangeWaits).toBeUndefined();
		act(() => withdraw());
	});

	it("sends the model to an agent that goes on by itself after its limit's reset, not after a passing fault (#4621)", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const sent = () => lastSent(send).placements["hmux-1"].presentation;
		const offer = { group: "Claude and GPT models", stop: "turn-4", model: "gemini-4-neon", name: "Gemini 4 Neon" };
		let withdraw = () => {};
		act(() => { withdraw = offerModel(agent.id, { offer, run: () => {} }); });
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "waiting" }, recoveryWaits: {}, recoveryFaults: {} }));
		expect(sent()?.goOnWithModel).toBeUndefined();
		act(() => useAgentAttention.setState({ recoveryWaits: { [agent.id]: 1_700_000_900_000 } }));
		expect(sent()).toMatchObject({ goOnWithModel: offer, continuesAtMs: 1_700_000_900_000 });
		expect(sent()?.limitResetsAtMs).toBeUndefined();
		act(() => useAgentAttention.setState({ recoveryFaults: { [agent.id]: { attemptId: "attempt-1", unreached: false } as never } }));
		expect(sent()?.goOnWithModel).toBeUndefined();
		act(() => useAgentAttention.setState({ recoveryWaits: {}, recoveryFaults: {} }));
		act(() => withdraw());
	});

	it.each(["error", "limit"] as const)("sends the model a stopped agent can go on with, only while its state says so: %s (#4621)", (stopped) => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const sent = () => lastSent(send).placements["hmux-1"].presentation?.goOnWithModel;
		const offer = { group: "Claude and GPT models", stop: "turn-4", model: "gemini-4-neon", name: "Gemini 4 Neon" };
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: stopped } }));
		expect(sent()).toBeUndefined();
		let withdraw = () => {};
		act(() => { withdraw = offerModel(agent.id, { offer, run: () => {} }); });
		expect(sent()).toEqual(offer);
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "working" } }));
		expect(sent()).toBeUndefined();
		act(() => useAgentAttention.setState({ displayStates: { [agent.id]: stopped } }));
		expect(sent()).toEqual(offer);
		// The card says when that limit resets, for a Chat agent too.
		act(() => useAgentAttention.setState({ chatLimits: { [agent.id]: { agentId: agent.id, terminalEpoch: "interaction-1:timeline-1", attentionId: "failed-1", resetsAtMs: 1_700_000_900_000 } } }));
		expect(lastSent(send).placements["hmux-1"].presentation?.limitResetsAtMs).toBe(1_700_000_900_000);
		act(() => withdraw());
		expect(sent()).toBeUndefined();
	});

	/** #879: a phone row says when recovery is switching the agent's account,
	 * open or unopened, as the desktop's attention watcher resolved it. */
	it("publishes each Agent recovery is switching account for open and unopened rows", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const switching = (key: string) =>
			lastSent(send).placements[key].presentation?.switchingAccount;
		const resolve = (switchingAccount: Record<string, true>) =>
			act(() =>
				useAgentAttention.getState().applyAttentionResolution({
					displayStates: { [agent.id]: "connecting" },
					bumps: [],
					consumedArms: [],
					switchingAccount,
				}),
			);
		expect(switching("hmux-1")).toBeUndefined();
		resolve({ [agent.id]: true });
		expect(switching("hmux-1")).toBe(true);

		mocks.spaces = [{
			key: "agent:one", kind: "term", desktopId: "work", projectName: "Dure",
			title: "Open agent", hmuxSessionId: "hmux-1", agentId: agent.id,
		} as (typeof mocks.spaces)[number]];
		act(() => useStore.setState({ desktops: [{ id: "work", name: "Work" }] }));
		expect(switching("hmux-1")).toBe(true);
		resolve({});
		expect(switching("hmux-1")).toBeUndefined();
	});

	/** #732 S8: the phone builds who manages whom from each row's Agent and
	 * the display manager the relation owner picked, open or unopened, and
	 * hears when a Run parent appears. */
	it("publishes each row's Agent and its display manager", () => {
		const worker = managedAgentFixture({
			id: "agent-2",
			name: "codex-15",
			provider: "claude",
			projectId: project.id,
			worktreePath: "/repo/.worktrees/codex-15",
			runtimeBinding: managedBindingFixture({ sessionId: "hmux-2" }),
		});
		useStore.setState({ agents: [agent, worker] });
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const presented = (key: string) => lastSent(send).placements[key].presentation;
		expect(presented("hmux-1")).toMatchObject({ agentId: "agent-1" });
		expect(presented("hmux-2")).toMatchObject({ agentId: "agent-2" });
		expect(presented("hmux-2")?.managerAgentId).toBeUndefined();

		// The worker turns out to be a Run started from the lead's Session.
		const parent = agent.runtimeBinding as { sessionId: string; workspaceId: string };
		act(() => useStore.setState({
			agents: [agent, { ...worker, runParent: { sessionId: parent.sessionId, workspaceId: parent.workspaceId } }],
		}));
		expect(presented("hmux-2")).toMatchObject({ agentId: "agent-2", managerAgentId: "agent-1" });
		expect(presented("hmux-1")?.managerAgentId).toBeUndefined();

		// An open pane names the same relation.
		mocks.spaces = [{
			key: "agent:two", kind: "term", desktopId: "work", projectName: "Dure",
			title: "Open worker", hmuxSessionId: "hmux-2", agentId: "agent-2",
		} as (typeof mocks.spaces)[number]];
		act(() => useStore.setState({ desktops: [{ id: "work", name: "Work" }] }));
		expect(presented("hmux-2")).toMatchObject({ agentId: "agent-2", managerAgentId: "agent-1" });
	});

	/** #821: a lead in a plain shell pane is the manager the phone nests the
	 * agents it started under, by the Hmux session the shell's seat is keyed
	 * by. */
	it("publishes a plain shell row that started an agent as its manager", () => {
		const worker = managedAgentFixture({
			id: "agent-2",
			name: "codex-15",
			provider: "claude",
			projectId: project.id,
			worktreePath: "/repo/.worktrees/codex-15",
			runtimeBinding: managedBindingFixture({ sessionId: "hmux-2" }),
			runParent: { sessionId: "hmux-shell", workspaceId: "workspace-1" },
		});
		mocks.spaces = [{
			key: "term:lead", kind: "term", desktopId: "work", projectName: "Dure",
			title: "Shell", hmuxSessionId: "hmux-shell", relationKey: "pane:work:term:lead",
		} as (typeof mocks.spaces)[number]];
		useStore.setState({
			agents: [agent, worker],
			desktops: [{ id: "work", name: "Work" }],
			spaces: [{ id: "work", name: "Work" }],
			layouts: {
				work: {
					panels: {
						"term:lead": {
							contentComponent: "terminal",
							params: {
								sessionId: "shell-lead",
								binding: {
									runtime: "hmux_session_v1",
									sessionId: "hmux-shell",
									workspaceId: "workspace-1",
								},
							},
						},
					},
				},
			},
		});
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const presented = (key: string) => lastSent(send).placements[key].presentation;
		expect(presented("hmux-2")).toMatchObject({
			agentId: "agent-2",
			managerSessionId: "hmux-shell",
		});
		expect(presented("hmux-2")?.managerAgentId).toBeUndefined();
		expect(presented("hmux-shell")?.managerSessionId).toBeUndefined();
	});

	/**
	 * The sidebar names this row by its conversation; the phone must get the
	 * same name, not the worktree slug the agent is registered under.
	 */
	it("sends the sidebar's title, not the agent's worktree name", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));

		const seat = lastSent(send).placements["hmux-1"];
		expect(seat.desktop).toBe(UNOPENED_DESKTOP);
		expect(seat.project).toBe("dure-internal");
		expect(seat.branch).toBe("agent/codex-14");
		expect(seat.title).toBe("결제 API 리트라이 로직 수정");
	});

	/** A title the conversation earns while the app runs reaches the phone. */
	it("re-sends when a live conversation title is published", () => {
		const send = vi.fn();
		renderHook(() => useHubSidebarLayout(send));
		const before = send.mock.calls.length;

		act(() => publishConversationTitle("agent-1", "Retry the payment API"));

		expect(send.mock.calls.length).toBeGreaterThan(before);
		expect(lastSent(send).placements["hmux-1"].title).toBe("Retry the payment API");
	});
});
