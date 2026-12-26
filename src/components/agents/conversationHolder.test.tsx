// @vitest-environment jsdom
// Choosing a conversation that an agent holds, from a pane's history and from a
// Work title's (#4193). Only the app's edges are stood in for: the backend, the
// Hosts, and what would start or open something.

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	invoke: vi.fn(),
	start: vi.fn(),
	resumeHere: vi.fn(),
	resumeThere: vi.fn(),
	startThere: vi.fn(),
	session: vi.fn(),
	remoteSession: vi.fn(),
	projection: vi.fn(),
	conversations: vi.fn(),
	reveal: vi.fn(),
	listUnlisted: vi.fn(),
	openRow: vi.fn(),
	toast: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({ ...(await original<object>()), invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => ({ label: "main" }) }));
vi.mock("@/lib/agents/addAgentCanonicalRun", () => ({ runCanonicalAddAgentPresenting: mocks.start }));
vi.mock("@/lib/agents/agentRuntimeProjectionRecovery", async (original) => ({
	...(await original<object>()),
	inspectSelectedAgentRuntimeProjection: mocks.projection,
}));
vi.mock("@/lib/agents/agentConversationList", () => ({ listAgentConversations: mocks.conversations }));
vi.mock("@/lib/agents/unlistedAgentListing", () => ({ listUnlistedAgent: mocks.listUnlisted }));
vi.mock("@/lib/work/openWorkRow", () => ({ openWorkRow: mocks.openRow }));
vi.mock("@/lib/agents/nextUpNavigation", async (original) => ({
	...(await original<object>()),
	revealAgent: mocks.reveal,
}));
vi.mock("@/lib/hmux/identity/exactHmuxSessionInspection", async (original) => ({
	...(await original<object>()),
	inspectHmuxSessionExact: mocks.session,
}));
vi.mock("@/lib/hmux/remote/remoteHmuxControllerResolution", () => ({
	resolveRemoteHmuxStandaloneController: mocks.remoteSession,
}));
vi.mock("@/lib/sessions/managed/managedExactConversationResume", () => ({
	resumeExactManagedAgentPane: mocks.resumeHere,
}));
vi.mock("@/lib/agents/agentRuntimeStart", async (original) => ({
	...(await original<object>()),
	startStoppedAgentRuntime: mocks.resumeThere,
}));
vi.mock("@/lib/sessions/launch/managedAgentFirstStart", async (original) => ({
	...(await original<object>()),
	requireRemoteSessionEnded: async () => {},
	startEndedRemoteAgent: mocks.startThere,
}));
vi.mock("@/lib/toast", async (original) => ({ ...(await original<object>()), showErrorToast: mocks.toast }));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({ getState: () => ({ rows: [] }) }),
}));
vi.mock("@/lib/agents/agentInstalls", () => ({ useAvailableProviders: () => [], useVisibleProviders: () => [] }));

import {
	AgentConversationHistoryControl,
	useAgentConversationHistoryActionLease,
} from "@/components/agents/AgentConversationHistoryControl";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { WorkConversationTitle } from "@/components/work/WorkRowMenu";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { recoverExitedManagedConversationPane } from "@/lib/sessions/managed/managedConversationLaunch";
import { NONE_OPEN } from "@/lib/work/openConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { requestConversationHistoryMenu } from "@/lib/workspace/pane/paneMenuSignals";
import { useStore } from "@/store";
import { agentFixture, managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Agent, Project, SshHostConfig } from "@/types";

const LOOKUP = "agent_runtime.conversation.resolve.v1";
const SERVER = "server-1";
const projects: Project[] = [
	{ id: "project-1", name: "dure", kind: "local", path: "/repo", isRepo: true },
	{ id: "project-ssh", name: "dure", kind: "ssh", sshHostId: "host-1", path: "/srv/repo", isRepo: true },
];
const sshHosts: SshHostConfig[] = [
	{ id: "host-1", name: "Build box", host: "build.example", port: 22, user: "dure", auth: "auto" },
];
const source = managedAgentFixture({ id: "mine", provider: "claude", conversationId: "now" });
const chat = (id: string, backendProfileId = "local", patch: Partial<Agent> = {}): Agent =>
	agentFixture({
		id,
		provider: "claude",
		started: true,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId,
			interactionSessionId: `interaction-${id}`,
		},
		...patch,
	});
const terminal = (patch: Partial<Agent> = {}) =>
	managedAgentFixture({
		id: "terminal",
		provider: "claude",
		sessionId: "session-t",
		runtimeBinding: managedBindingFixture({ sessionId: "session-t", workspaceId: "workspace-t" }),
		...patch,
	});
const onServer = (id: string, backendProfileId?: string, patch: Partial<Agent> = {}): Agent =>
	agentFixture({
		id,
		provider: "claude",
		projectId: "project-ssh",
		sessionId: `session-${id}`,
		sessionKind: "ssh",
		conversationId: "now",
		started: true,
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: "host-1",
			sessionId: `session-${id}`,
			workspaceId: "workspace-ssh",
			createIdempotencyKey: `create-${id}`,
			commandBridgeNonce: `bridge-${id}`,
			stopFence: stopFenceFixture(),
			...(backendProfileId ? { backendProfileId } : {}),
		},
		...patch,
	});

type Holder = { agentId: string; session: { sessionId: string; workspaceId: string } | null; ended: boolean };
const held = (agentId: string, session: Holder["session"] = null, ended = false): Holder => ({
	agentId,
	session,
	ended,
});
/** What each backend answers to the lookup; the others have no such operation. */
let answers: Record<string, readonly Holder[] | (() => Promise<unknown>)>;
const lookups = () =>
	mocks.invoke.mock.calls
		.filter(([command, args]) => command === "dure_backend_request" && args.operation === LOOKUP)
		.map(([, args]) => args);

const startedNothing = () => {
	for (const start of [mocks.start, mocks.resumeHere, mocks.resumeThere, mocks.startThere])
		expect(start).not.toHaveBeenCalled();
};

function Pane({ agent, ended }: { agent: Agent; ended: boolean }) {
	const actionLease = useAgentConversationHistoryActionLease();
	const project = projects.find(({ id }) => id === agent.projectId);
	return (
		<AgentConversationHistoryControl
			actionLease={actionLease}
			activeConversationId={agent.conversationId ?? null}
			activity={ended ? "exited" : "waiting"}
			agent={agent}
			binding={agent.runtimeBinding}
			conversations={[
				{ id: "now", title: "Current", mtime: 2 },
				{ id: "before", title: "Earlier", mtime: 1 },
			]}
			mutationAllowed
			mutationDisabledTitle="disabled"
			onError={mocks.toast}
			onLoad={() => {}}
			// As the pane's own does (NativeAgentPanel).
			onSwitchExisting={async (target) => {
				if (target.kind !== "id") throw new Error("not chosen here");
				await recoverExitedManagedConversationPane({ agentId: agent.id, panelId: "agent:mine", target });
			}}
			paneDesktopId="desktop-1"
			panelId="agent:mine"
			projectKind={project?.kind}
			resuming={false}
		/>
	);
}

const surfaces = {
	pane: {
		async open(agent: Agent, others: readonly Agent[], ended = false, until = /Earlier/) {
			useStore.setState({ agents: [agent, ...others], projects, sshHosts });
			render(<Pane agent={agent} ended={ended} />);
			act(() => requestConversationHistoryMenu("agent:mine"));
			await screen.findByRole("menuitem", { name: until });
		},
		shown: () => mocks.reveal.mock.lastCall?.[0],
	},
	Work: {
		async open(agent: Agent, others: readonly Agent[], ended = false, until = /Earlier/) {
			useStore.setState({ agents: [agent, ...others], projects, sshHosts });
			if (ended) useAgentAttention.setState({ displayStates: { [agent.id]: "exited" } });
			const key = `local\n${agent.id}`;
			useWorkConversationStore.setState({ columns: [key], selected: key });
			const row = {
				key,
				waits: false,
				atMs: 1,
				agent: { id: agent.id, profile: "local", managed: false, leads: false, needsPerson: false, session: "live", app: agent },
			} as WorkRow;
			render(<WorkConversationTitle row={row} name="Docs" />);
			fireEvent.keyDown(screen.getByRole("button", { name: "Docs" }), { key: "Enter" });
			fireEvent.click(
				screen.getByRole("menuitem", { name: t("panels.agent.toolbar.control.conversationHistory") }),
			);
			await screen.findByRole("menuitem", { name: until });
		},
		shown: () => {
			const [column] = useWorkConversationStore.getState().columns;
			return column === "local\nmine" ? undefined : column?.split("\n")[1];
		},
	},
};
const choose = (name = /Earlier/) => fireEvent.click(screen.getByRole("menuitem", { name }));

beforeEach(() => {
	for (const mock of Object.values(mocks)) mock.mockReset();
	answers = {};
	mocks.conversations.mockResolvedValue([
		{ id: "now", title: "Current", mtime: 2 },
		{ id: "before", title: "Earlier", mtime: 1 },
	]);
	// Where a choice that no agent holds gets to: the start of another agent.
	mocks.projection.mockRejectedValue(new Error("goes on to start"));
	mocks.session.mockResolvedValue({ lifecycle: "ready", health: "current_healthy" });
	mocks.resumeHere.mockResolvedValue({ payload: { conversationId: "before" } });
	mocks.resumeThere.mockResolvedValue(true);
	mocks.invoke.mockImplementation(async (command: string, args: Record<string, unknown>) => {
		if (command !== "dure_backend_request") return undefined;
		const route = args.route as { profileId?: string };
		const profile = route.profileId ?? "local";
		const answer = args.operation === LOOKUP ? answers[profile] : undefined;
		if (typeof answer === "function") return answer();
		if (!answer) {
			throw {
				code: "backend_transport_capability_missing",
				message: "missing",
				details: { capability: args.operation },
			};
		}
		const routeAuthority = testDureBackendRouteAuthority("backend", "generation-1", profile);
		return {
			schemaVersion: 1,
			backendId: "backend",
			backendGeneration: "generation-1",
			routeAuthority,
			result: { schemaVersion: 1, agents: answer, complete: true },
		};
	});
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	useWorkConversationStore.setState(NONE_OPEN);
	useAgentAttention.setState({ displayStates: {} });
	useStore.setState({ agents: [], projects: [], sshHosts: [] });
});

describe.each(["pane", "Work"] as const)("a held conversation chosen in the %s's history (#4193)", (name) => {
	const surface = surfaces[name];

	it("shows the Chat that was started fresh on it, asks once and starts nothing", async () => {
		answers.local = [held("chat")];
		await surface.open(source, [chat("chat")]);
		expect(lookups()).toEqual([]);
		choose();
		await waitFor(() => expect(surface.shown()).toBe("chat"));
		startedNothing();
		expect(mocks.toast).not.toHaveBeenCalled();
		expect(lookups()).toEqual([
			expect.objectContaining({
				route: expect.objectContaining({ profileId: "local" }),
				body: { schemaVersion: 1, providerId: "claude", providerConversationRef: "before" },
			}),
		]);
	});

	it("marks the chosen one until the answer comes, and a second press asks and starts nothing more", async () => {
		let answer!: (value: unknown) => void;
		const waiting = new Promise((resolve) => { answer = resolve; });
		const usual = mocks.invoke.getMockImplementation();
		mocks.invoke.mockImplementation(async (command: string, args: Record<string, unknown>) => {
			if (args?.operation === LOOKUP) await waiting;
			return usual?.(command, args);
		});
		answers.local = [held("chat")];
		await surface.open(source, [chat("chat")]);
		const entry = () => screen.getByRole("menuitem", { name: /Earlier/ });
		expect(entry().getAttribute("aria-busy")).toBeNull();
		choose();
		await waitFor(() => expect(entry().getAttribute("aria-busy")).toBe("true"));
		expect(entry().querySelector(".dure-loader")).not.toBeNull();
		choose();
		choose(new RegExp(`${t("common.newConversation")}|${t("agents.conversation.newInNewPane")}`));
		await act(async () => {});
		expect(lookups()).toHaveLength(1);
		expect(surface.shown()).toBeUndefined();
		await act(async () => answer(undefined));
		await waitFor(() => expect(surface.shown()).toBe("chat"));
		await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
		expect(lookups()).toHaveLength(1);
		startedNothing();
	});

	it("shows the terminal that runs it and starts nothing", async () => {
		answers.local = [held("terminal", { sessionId: "session-t", workspaceId: "workspace-t" })];
		await surface.open(source, [terminal()]);
		choose();
		await waitFor(() => expect(surface.shown()).toBe("terminal"));
		startedNothing();
	});

	it("shows its holder from an ended agent's history too, and resumes nothing", async () => {
		answers.local = [held("chat")];
		await surface.open(source, [chat("chat")], true);
		choose();
		await waitFor(() => expect(surface.shown()).toBe("chat"));
		startedNothing();
		expect(lookups()).toHaveLength(1);
	});

	it("takes an ended agent itself to one that nobody holds", async () => {
		answers.local = [held("mine")];
		await surface.open(source, [chat("chat")], true);
		choose();
		await waitFor(() => expect(mocks.resumeHere).toHaveBeenCalledExactlyOnceWith("mine", "agent:mine", "before"));
		expect(surface.shown()).toBeUndefined();
	});

	it("goes on as before with a backend that doesn't have the operation", async () => {
		await surface.open(source, [chat("chat")]);
		choose();
		await waitFor(() => expect(mocks.toast).toHaveBeenCalledExactlyOnceWith("Error: goes on to start"));
		expect(mocks.projection).toHaveBeenCalledOnce();
		expect(surface.shown()).toBeUndefined();
		expect(lookups()).toHaveLength(1);
	});

	it("goes on as before when the backend doesn't answer", async () => {
		answers.local = () => new Promise(() => {});
		await surface.open(source, [chat("chat")]);
		vi.useFakeTimers();
		choose();
		await vi.advanceTimersByTimeAsync(4_900);
		expect(lookups()).toHaveLength(1);
		expect(mocks.projection).not.toHaveBeenCalled();
		await vi.advanceTimersByTimeAsync(200);
		vi.useRealTimers();
		await waitFor(() => expect(mocks.toast).toHaveBeenCalledExactlyOnceWith("Error: goes on to start"));
		expect(surface.shown()).toBeUndefined();
	});

	it("neither asks nor shows another backend's holder", async () => {
		answers.local = [];
		answers[SERVER] = [held("there")];
		// One Work listed without a project of its own.
		await surface.open(source, [chat("there", SERVER, { conversationId: "before", projectId: "there" })]);
		choose();
		await waitFor(() => expect(mocks.projection).toHaveBeenCalledOnce());
		expect(surface.shown()).toBeUndefined();
		expect(lookups().map(({ route }) => route.profileId)).toEqual(["local"]);
	});

	it("says which agent holds it when this window doesn't list it, and opens it on request", async () => {
		answers.local = [held("elsewhere")];
		await surface.open(source, []);
		choose();
		await waitFor(() =>
			expect(mocks.toast).toHaveBeenCalledExactlyOnceWith(
				t("terminal.recovery.continuesBody", { name: "elsewhere" }),
				{ action: { label: t("terminal.recovery.showAgent", { name: "elsewhere" }), run: expect.any(Function) } },
			),
		);
		startedNothing();
		expect(mocks.listUnlisted).not.toHaveBeenCalled();
		const { run } = mocks.toast.mock.calls[0][1].action;
		mocks.listUnlisted.mockResolvedValueOnce(false);
		run();
		await waitFor(() => expect(mocks.openRow).toHaveBeenCalledExactlyOnceWith({ key: "local\nelsewhere" }));
		mocks.listUnlisted.mockImplementationOnce(async () => {
			useStore.setState({ agents: [source, chat("elsewhere")] });
			return true;
		});
		act(() => run());
		await waitFor(() => expect(surface.shown()).toBe("elsewhere"));
		startedNothing();
	});
});

describe.each(["pane", "Work"] as const)("an ended server agent's history in the %s (#4193)", (name) => {
	const surface = surfaces[name];
	const item = (label: RegExp) => screen.getByRole("menuitem", { name: label });
	const off = (label: RegExp) => item(label).hasAttribute("data-disabled");
	const fresh = new RegExp(t("common.newConversation"));

	it("offers one its backend placed only its own conversation, and says why", async () => {
		answers[SERVER] = [held("mine")];
		await surface.open(onServer("mine", SERVER), [], true);
		expect([off(/Current/), off(/Earlier/), off(fresh)]).toEqual([false, true, true]);
		const why = document.getElementById(item(/Earlier/).getAttribute("aria-describedby") ?? "");
		expect(why?.textContent).toBe(t("agents.conversation.serverEnded", { server: "Build box" }));
		expect(item(fresh).getAttribute("aria-describedby")).toBe(why?.id);
		expect(screen.getAllByText(/Build box/)).toHaveLength(1);
		choose(/Current/);
		await waitFor(() => expect(mocks.resumeThere).toHaveBeenCalledExactlyOnceWith("mine", SERVER));
		expect(lookups().map(({ route }) => route.profileId)).toEqual([SERVER]);
	});

	it("shows the agent on its server that goes on with its conversation", async () => {
		answers.local = [held("chat")];
		answers[SERVER] = [
			held("mine", null, true),
			held("next", { sessionId: "session-next", workspaceId: "workspace-ssh" }),
		];
		mocks.remoteSession.mockResolvedValue({ session: { hostLiveness: "live" } });
		await surface.open(onServer("mine", SERVER), [chat("chat"), onServer("next", SERVER)], true);
		choose(/Current/);
		await waitFor(() => expect(surface.shown()).toBe("next"));
		startedNothing();
	});

	it("offers a fresh start to one without a conversation", async () => {
		await surface.open(onServer("mine", SERVER, { conversationId: undefined }), [], true, fresh);
		expect(off(fresh)).toBe(false);
		expect(screen.queryByRole("menuitem", { name: /Current|Earlier/ })).toBeNull();
	});

	it("offers one only this app keeps any conversation, and asks no backend", async () => {
		await surface.open(onServer("mine"), [chat("chat")], true);
		expect(off(/Earlier/)).toBe(false);
		expect(screen.queryByRole("menuitem", { name: fresh })).toBeNull();
		choose();
		await waitFor(() => expect(mocks.startThere).toHaveBeenCalledExactlyOnceWith("mine", "agent:mine", "before"));
		expect(lookups()).toEqual([]);
	});

	it("offers an ended agent of this computer what it did", async () => {
		await surface.open(source, [], true);
		expect([off(/Current/), off(/Earlier/), off(fresh)]).toEqual([true, false, false]);
	});
});
