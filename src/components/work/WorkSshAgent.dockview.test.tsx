// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	renderHook,
	screen,
	waitFor,
} from "@testing-library/react";
import { createDockview } from "dockview-react";
import { expect, it, vi } from "vitest";
import { SpacesPane } from "@/components/spaces/SpacesPane";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { WorkSideAbout } from "@/components/work/WorkSideAbout";
import { resumeFromWork } from "@/components/work/useWorkResume";
import { useWorkEndedRecovery } from "@/components/work/useWorkEndedRecovery";
import { useWorkConversations } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { installAgentAttentionWatch } from "@/lib/agents/agentAttentionWatch";
import * as input from "@/lib/sessions/managed/managedAgentInput";
import { draftAt, useComposerDrafts, writeFirstPlace } from "@/lib/team/composerDrafts";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { sendWriteFirstDraft } from "@/lib/work/sendWriteFirst";
import { HmuxStructuredTerminalAttachError } from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import { t } from "@/lib/i18n";
import { closeSpacePanes } from "@/lib/spaces/closeSpacePanes";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { installPaneRemovalCleanup } from "@/lib/workspace/pane/paneRemovalCleanup";
import { durableAppStorage, useStore } from "@/store";
import { managedAgentFixture, stopFenceFixture } from "@/test/agentFixtures";

const host = {
	id: "studio",
	name: "Studio",
	host: "studio.test",
	user: "user",
	auth: "auto",
	port: 22,
} as const;
const project = {
	id: "repo",
	name: "Repo",
	path: "/repo",
	isRepo: true,
	kind: "ssh",
	sshHostId: host.id,
} as const;
const space = { id: "there", name: "There" };
const trust = {
	schemaVersion: 1,
	hostId: host.id,
	hostKeyFingerprints: ["SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"],
};
const create = vi.fn(
	async ({ sessionId, workspaceId, idempotencyKey, bridgeNonce }) => ({
		state: "current",
		receipt: {
			idempotencyKey,
			bridgeNonce,
			outcome: "created",
			session: {
				sessionId,
				workspaceId,
				sessionClass: "managed",
				lifecycle: "ready",
				...stopFenceFixture(),
			},
		},
	}),
);
const stop = vi.fn(async (_request: unknown) => ({ outcome: "stopped" }));

vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({ label: "main" }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
	...(await original<object>()),
	invoke: vi.fn(async (command) => {
		if (command === "dure_backend_profiles")
			return { schemaVersion: 1, profiles: [] };
		throw new Error(command);
	}),
}));
vi.mock("@/lib/settings/providerLaunchDefaults", async (original) => ({
	...(await original<object>()),
	ensureProviderLaunchDefaultsProjection: async () => {},
}));
vi.mock("@/lib/agents/remoteAccountOverlay", () => ({
	preflightRemoteAccountLaunch: async () => {},
}));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: ({ sessionId }: { sessionId: string }) => <div data-testid="terminal">{sessionId}</div>,
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<object>()),
	remoteHmuxKnownHostTrust: async () => trust,
	remoteHmuxManagedCreateAdvance: (request: Parameters<typeof create>[0]) =>
		create(request),
	remoteHmuxCatalog: async () => {
		throw new HmuxStructuredTerminalAttachError({
			code: "hmux_session_exited",
			message: "remote_hmux_session_exited",
			retryDirective: "never",
		});
	},
	prepareTrustedSshTarget: async () => ({ ...host, ...trust }),
	reconcileManagedCreateChainStop: async () => null,
	remoteHmuxManagedCreateChainStop: (request: unknown) => stop(request),
}));

function AboutSelection() {
	const agent = useWorkConversations().selected?.agent?.app;
	return agent && <WorkSideAbout agent={agent} />;
}

it.each([
	["fresh", undefined],
	["in its conversation", "thread-1"],
] as const)(
	"keeps a backendless SSH agent after pane close, resumes it %s and stops it in Work",
	async (_, conversationId) => {
		vi.clearAllMocks();
		const api = createDockview(document.createElement("div"), {
			createComponent: () => ({
				element: document.createElement("div"),
				init() {},
			}),
		});
		registerDockview(space.id, api);
		try {
			api.layout(800, 500);
			installPaneRemovalCleanup(api, {
				desktopId: space.id,
				replacingPanes: () => false,
			});
			useStore.setState({
				projects: [project],
				sshHosts: [host],
				spaces: [space],
				desktops: [space],
				activeSpaceId: space.id,
				activeDesktopId: space.id,
				agents: [],
				layouts: {},
			});
			await durableAppStorage.flush();
			api.addPanel({
				id: "shell",
				component: "ssh",
				params: { hostId: host.id, cwd: project.path, sessionId: "shell" },
			});
			const sidebar = render(<SpacesPane />);
			const buttons = screen.getAllByRole("button", {
				name: t("spaces.desktop.addTo", { name: space.name }),
			});
			expect(buttons).toHaveLength(2);
			fireEvent.keyDown(buttons[conversationId ? 0 : 1], { key: "Enter" });
			const start = await screen.findByRole("menuitem", {
				name: t("common.startNewAgent"),
			});
			fireEvent.keyDown(start, { key: "ArrowRight" });
			const provider = await screen.findByRole("menuitem", { name: "Codex" });
			const widths = provider
				.closest('[role="menu"]')
				?.className.split(/\s+/)
				.filter((name) => /^(min-|max-)?w-/.test(name));
			expect(widths).toEqual(["w-max", "min-w-56", "max-w-[calc(100vw-1rem)]"]);
			fireEvent.click(provider);
			await waitFor(() => expect(api.activePanel?.api.component).toBe("agent"));
			sidebar.unmount();
			expect(create).toHaveBeenCalledOnce();
			const [agent] = useStore.getState().agents;
			expect(agent.runtimeBinding).toMatchObject({
				source: "ssh",
				hostId: host.id,
				stopFence: stopFenceFixture(),
			});
			expect(agent.runtimeBinding).not.toHaveProperty("backendProfileId");
			const panelId = api.activePanel!.id;
			expect(api.activePanel!.params?.agentRef.agentId).toBe(agent.id);
			const closed = await closeSpacePanes([
				{ desktopId: space.id, panelId, kind: "agent", agentId: agent.id },
			]);
			expect(closed.failed).toEqual([]);
			expect(api.getPanel(panelId)).toBeUndefined();
			expect(useStore.getState().agents).toEqual([agent]);
			expect(stop).not.toHaveBeenCalled();

			const display = (state: "waiting" | "exited") =>
				act(() =>
					useAgentAttention.setState({ displayStates: { [agent.id]: state } }),
				);
			display("waiting");
			render(<WorkConversationList />);
			expect(await screen.findByText("repo")).toBeTruthy();
			if (conversationId) {
				act(() =>
					useStore.setState({ agents: [{ ...agent, conversationId }] }),
				);
			}
			display("exited");
			expect(screen.queryByText("repo")).toBeNull();
			fireEvent.click(
				screen.getByRole("button", { name: t("work.conversations.search") }),
			);
			fireEvent.change(
				screen.getByLabelText(t("work.conversations.search"), {
					selector: "input",
				}),
				{ target: { value: "repo" } },
			);
			fireEvent.click((await screen.findByText("repo")).closest("button")!);
			fireEvent.click(
				await screen.findByRole("button", {
					name: t(conversationId ? "common.resumeContinue" : "agents.conversation.startFresh"),
				}),
			);
			await waitFor(() => expect(create).toHaveBeenCalledTimes(2));
			const [resumed] = useStore.getState().agents;
			await waitFor(() => expect(useWorkSideStore.getState().byRow.get(`local\n${agent.id}`))
				.toMatchObject({ open: true, tab: "work" }));
			expect(resumed.id).toBe(agent.id);
			expect(resumed.sessionId).not.toBe(agent.sessionId);
			expect(create).toHaveBeenLastCalledWith(
				expect.objectContaining({
					target: expect.objectContaining({ hostId: host.id }),
					cwd: project.path,
					sessionId: resumed.sessionId,
					...(conversationId ? { conversationId } : {}),
				}),
			);
			display("waiting");
			render(<AboutSelection />);
			fireEvent.click(
				await screen.findByRole("button", { name: t("work.side.about.stop") }),
			);
			await waitFor(() =>
				expect(stop).toHaveBeenCalledExactlyOnceWith(
					expect.objectContaining({
						target: expect.objectContaining({ hostId: host.id }),
						sessionId: resumed.sessionId,
						idempotencyKey: create.mock.calls[1][0].idempotencyKey,
					}),
				),
			);
			expect(
				await screen.findByRole("button", {
					name: t(conversationId ? "common.resumeContinue" : "agents.conversation.startFresh"),
				}),
			).toBeTruthy();
			expect(useStore.getState().agents).toEqual([resumed]);
		} finally {
			cleanup();
			useWorkConversationStore.getState().search(null);
			unregisterDockview(space.id, api);
			api.dispose();
		}
	},
);

function Selection() {
	const { selected } = useWorkConversations();
	return <WorkDirectConversation row={selected} />;
}

const prompted = managedAgentFixture({
	projectId: project.id, sessionKind: "ssh", displayName: "Ender", conversationId: "thread-7",
	runtimeBinding: {
		runtime: "hmux_managed_v1", schemaVersion: 1, source: "ssh", hostId: host.id,
		sessionId: "session-1", workspaceId: project.id, commandBridgeNonce: "nonce",
		createIdempotencyKey: "create", stopFence: stopFenceFixture(),
		initialPromptDigest: `sha256:${"1".repeat(64)}`,
	},
});

it("never starts fresh for a first prompt whose provider ID was not observed", async () => {
	const unknown = { ...prompted, conversationId: undefined };
	useStore.setState({ agents: [unknown], projects: [project], sshHosts: [host] });
	useAgentAttention.setState({ displayStates: { [unknown.id]: "exited" } });
	create.mockClear();
	try {
		render(<WorkSideAbout agent={unknown} />);
		fireEvent.click(screen.getByRole("button", { name: t("common.resumeContinue") }));
		expect(await screen.findByText(t("agents.update.state.conversationUnknown"))).toBeTruthy();
		expect(create).not.toHaveBeenCalled();
	} finally {
		cleanup();
	}
});

it("can resume for inspection without resending a draft whose delivery was uncertain", async () => {
	const place = writeFirstPlace("local", prompted.id);
	const notice = { reason: "terminal.unconfirmed" };
	useComposerDrafts.getState().change(place, () => ({ body: "Did this arrive?", notice }));
	useStore.setState({ agents: [prompted], projects: [project], sshHosts: [host] });
	create.mockClear();
	const send = vi.spyOn(input, "sendHmuxAgentCommandInput");
	const first = vi.spyOn(input, "sendHmuxInitialAgentPrompt");
	try {
		await resumeFromWork(prompted);
		expect(create).toHaveBeenCalledOnce();
		expect(send).not.toHaveBeenCalled();
		expect(first).not.toHaveBeenCalled();
		expect(draftAt(useComposerDrafts.getState(), place)).toMatchObject({ body: "Did this arrive?", notice });
	} finally {
		send.mockRestore();
		first.mockRestore();
		useComposerDrafts.setState(useComposerDrafts.getInitialState());
	}
});

it.each(["Send", "Resume", "About", "retry", "change rows"])(
	"continues the same SSH agent with the waiting draft from Work (%s)",
	async (action) => {
		vi.clearAllMocks();
		const agent = prompted;
		const key = `local\n${agent.id}`;
		const place = writeFirstPlace("local", agent.id);
		const draft = () => draftAt(useComposerDrafts.getState(), place);
		const other = managedAgentFixture({ id: "other", sessionId: "elsewhere", name: "Another" });
		useStore.setState({
			projects: [project], sshHosts: [host], agents: [agent, other],
			agentActivity: { [agent.id]: "exited", other: "waiting" },
		});
		useWorkConversationStore.getState().select(key);
		useWorkSideStore.setState({ byRow: new Map() });
		const unwatch = installAgentAttentionWatch();
		let written!: () => void;
		const command = vi.spyOn(input, "sendHmuxAgentCommandInput");
		const send = vi.spyOn(input, "sendHmuxInitialAgentPrompt").mockImplementation(
			() => new Promise((resolve) => { written = () => resolve({
				terminalEpoch: stopFenceFixture().terminalEpoch, recordId: "1", inputBaselineOutputSequence: "0",
			}); }),
		);
		try {
			const view = render(<Selection />);
			const box = await screen.findByPlaceholderText(t("team.composer.placeholder", { name: "Ender" }));
			fireEvent.change(box, { target: { value: "Continue here" } });
			if (action === "retry") {
				act(() => useComposerDrafts.getState().change(place, () => ({ notice: { reason: "terminal.unreachable" } })));
				await act(async () => { void resumeFromWork(agent); });
			} else if (action === "Resume" || action === "About") {
				if (action === "Resume") useWorkConversationStore.getState().search("Ender");
				render(action === "Resume" ? <WorkConversationList /> : <AboutSelection />);
				fireEvent.click(await screen.findByRole("button", { name: t("common.resumeContinue") }));
			} else {
				fireEvent.click(screen.getByRole("button", { name: t("agents.chat.send") }));
			}
			await waitFor(() => expect(send).toHaveBeenCalledOnce());
			const [next] = useStore.getState().agents;
			expect(next.id).toBe(agent.id);
			expect(next.sessionId).not.toBe(agent.sessionId);
			expect(create).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
				conversationId: agent.conversationId, cwd: agent.worktreePath,
				target: expect.objectContaining({ hostId: host.id }), sessionId: next.sessionId,
			}));
			expect(send).toHaveBeenCalledExactlyOnceWith(next, "Continue here", {
				providerId: agent.provider, conversationId: agent.conversationId,
			});
			expect(command).not.toHaveBeenCalled();
			expect(draft()).toMatchObject({ body: "Continue here", sending: true });
			if (action === "change rows") {
				act(() => useWorkConversationStore.getState().select("local\nother"));
				view.unmount();
			}
			await act(async () => written());
			expect(draft()).toMatchObject({ body: "", sending: false });
			expect(useAgentAttention.getState().armedCompletions).toEqual({ [next.sessionId]: true });
			if (action === "change rows") {
				expect(useWorkSideStore.getState().byRow.size).toBe(0);
			} else {
				expect((await screen.findByTestId("terminal")).textContent).toBe(next.sessionId);
				expect(useWorkConversationStore.getState().selected).toBe(key);
			}
		} finally {
			unwatch();
			cleanup();
			useWorkConversationStore.getState().search(null);
			vi.restoreAllMocks();
			useComposerDrafts.setState(useComposerDrafts.getInitialState());
			useAgentAttention.setState(useAgentAttention.getInitialState());
		}
	},
);

it("reconnects a failed exact create and sends the pending draft once", async () => {
	const place = writeFirstPlace("local", prompted.id);
	useStore.setState({
		projects: [project], sshHosts: [host], agents: [prompted], agentActivity: { [prompted.id]: "exited" },
	});
	useComposerDrafts.getState().change(place, () => ({ body: "Continue" }));
	const unwatch = installAgentAttentionWatch();
	const first = vi.spyOn(input, "sendHmuxInitialAgentPrompt").mockResolvedValue({
		terminalEpoch: stopFenceFixture().terminalEpoch, recordId: "1", inputBaselineOutputSequence: "0",
	});
	create.mockClear().mockRejectedValueOnce(new Error("lost reply"));
	try {
		const sent = await sendWriteFirstDraft(place, { profile: "local", agentId: prompted.id });
		expect(sent).toEqual({ taken: false, kept: false });
		const pending = useStore.getState().agents[0];
		const view = renderHook(() => useWorkEndedRecovery(pending, "work-pane"));
		await act(async () => { expect(await view.result.current.recovery.startSession?.()).toBe(true); });
		expect(create).toHaveBeenCalledTimes(2);
		expect(create.mock.calls[1][0]).toEqual(create.mock.calls[0][0]);
		expect(first).toHaveBeenCalledExactlyOnceWith(useStore.getState().agents[0], "Continue", {
			providerId: prompted.provider, conversationId: prompted.conversationId,
		});
		expect(draftAt(useComposerDrafts.getState(), place)).toMatchObject({ body: "", files: [], sending: false });
	} finally {
		unwatch();
		cleanup();
		first.mockRestore();
		useComposerDrafts.setState(useComposerDrafts.getInitialState());
		useAgentAttention.setState(useAgentAttention.getInitialState());
	}
});

it.each(["Send", "Resume", "About"])(
	"opens the live terminal and leaves an uncertain message in the box after %s",
	async (action) => {
		const key = `local\n${prompted.id}`;
		const place = writeFirstPlace("local", prompted.id);
		useStore.setState({
			projects: [project], sshHosts: [host], agents: [prompted], agentActivity: { [prompted.id]: "exited" },
		});
		useWorkConversationStore.getState().select(key);
		useWorkSideStore.setState({ byRow: new Map() });
		const unwatch = installAgentAttentionWatch();
		const send = vi.spyOn(input, "sendHmuxInitialAgentPrompt").mockRejectedValue(new Error("lost reply"));
		try {
			render(<Selection />);
			const box = await screen.findByPlaceholderText(t("team.composer.placeholder", { name: "Ender" }));
			fireEvent.change(box, { target: { value: "Check once" } });
			if (action === "Send") fireEvent.click(screen.getByRole("button", { name: t("agents.chat.send") }));
			else if (action === "About") {
				render(<AboutSelection />);
				fireEvent.click(await screen.findByRole("button", { name: t("common.resumeContinue") }));
			} else await act(async () => { await resumeFromWork(prompted); });
			expect((await screen.findByTestId("terminal")).textContent).toBe(useStore.getState().agents[0].sessionId);
			expect(send).toHaveBeenCalledOnce();
			expect(draftAt(useComposerDrafts.getState(), place)).toMatchObject({
				body: "Check once", sending: false, notice: { reason: "terminal.unconfirmed" },
			});
			expect(screen.getAllByText(t("work.conversation.terminalUnconfirmed"))).toHaveLength(1);
			expect(useAgentAttention.getState().armedCompletions).toEqual({});
		} finally {
			unwatch();
			cleanup();
			send.mockRestore();
			useComposerDrafts.setState(useComposerDrafts.getInitialState());
			useAgentAttention.setState(useAgentAttention.getInitialState());
		}
	},
);
