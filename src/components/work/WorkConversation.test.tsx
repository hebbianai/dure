// @vitest-environment jsdom

import { launchPill, openLaunchRow } from "@/test/launchMenu";
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import * as ended from "@/components/work/useWorkEndedRecovery";
import { WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { OpenWorkAccount } from "@/components/work/useWorkTurnRecovery";
import { withAgentPinned } from "@/lib/agents/agentPin";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentChatDraftKey } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { nativeAgentChatDraftIdentity } from "@/lib/agents/chat/nativeAgentChat";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { currentLang, setLang, t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { writeFirstPlace } from "@/lib/work/sendWriteFirst";
import { useStore } from "@/store";
import { applyingRestartFixture } from "@/test/managedRehostFixtures";
import {
	agentFixture,
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { claudeModelCatalog } from "@/test/providerModelCatalogFixtures";

const mocks = vi.hoisted(() => ({
	chatSession: vi.fn<() => AgentChatSessionView>(),
	sendNativePrompt: vi.fn(),
	readTranscript: vi.fn(),
	followTranscript: vi.fn(),
	terminalProps: vi.fn(),
	inspectRuntime: vi.fn(),
	changeSettings: vi.fn(),
	catalog: vi.fn(),
}));

vi.mock("@/components/agents/chat/useAgentChatSession", () => ({
	useAgentChatSession: () => mocks.chatSession(),
}));

vi.mock("@/lib/ipc/geminiExtension", () => ({
	geminiExtensions: async () => ({
		authority: testDureBackendRouteAuthority("local", "one"),
		source: "/dure/gemini-extensions/dure-lifecycle-v2",
		homes: [{ key: "a".repeat(64), directory: null, home: "/home/me", dismissed: false }],
	}),
}));

vi.mock("@/lib/ipc/dureAgentNativeInput", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureAgentNativeInput")>()),
	sendNativeAgentPrompt: (...args: unknown[]) =>
		mocks.sendNativePrompt(...args),
}));

vi.mock("@/lib/ipc/conversations", () => ({
	readProviderConversationTranscript: (...args: unknown[]) =>
		mocks.readTranscript(...args),
	followProviderConversationTranscript: (...args: unknown[]) =>
		mocks.followTranscript(...args),
	readAgentBackgroundWork: async () => ({
		items: [],
		counts: { subagents: 0, workflows: 0, shells: 0, monitors: 0 },
		truncated: false,
	}),
}));

vi.mock("@/lib/agents/agentRuntimeProjectionInspection", () => ({
	inspectAgentRuntimeProjection: (...args: unknown[]) =>
		mocks.inspectRuntime(...args),
}));

vi.mock(
	"@/lib/agents/agentRuntimeLaunchSelectionChange",
	async (importOriginal) => ({
		...(await importOriginal<
			typeof import("@/lib/agents/agentRuntimeLaunchSelectionChange")
		>()),
		requestAgentLaunchSelectionChange: (...args: unknown[]) =>
			mocks.changeSettings(...args),
	}),
);

vi.mock("@/lib/agents/providerModelCatalogSource", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/agents/providerModelCatalogSource")
	>()),
	agentProviderCatalogSource: () => ({ key: "catalog", load: mocks.catalog }),
}));

vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: (props: {
		sessionId: string;
		inputDisabled?: boolean;
		onFirstPaint?: () => void;
	}) => {
		mocks.terminalProps(props);
		return (
			<div
				data-testid="work-terminal-view"
				data-input-disabled={String(!!props.inputDisabled)}
			>
				{props.sessionId}
				<textarea
					data-terminal-input=""
					aria-label={t("terminal.input.ariaLabel")}
				/>
			</div>
		);
	},
}));

import { WorkConversation } from "@/components/work/WorkConversation";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";

const chatty = agentFixture({
	id: "chatty",
	name: "chatty",
	displayName: "Agent chatty",
	projectId: "p-api",
	sessionId: "s-chatty",
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "local",
		interactionSessionId: "interaction-chatty",
	},
});

const nativeClaude = managedAgentFixture({
	id: "native-claude",
	name: "native-claude",
	displayName: "Native Claude",
	provider: "claude",
	projectId: "p-api",
	sessionId: "s-native",
	conversationId: "conv-native",
	runtimeBinding: managedBindingFixture({
		sessionId: "s-native",
		workspaceId: "ws-native",
		conversationIdentity: {
			...stopFenceFixture({ terminalEpoch: "epoch-native" }),
			schemaVersion: 1,
			sessionId: "s-native",
			workspaceId: "ws-native",
			revision: "2",
			observedThroughOutputSeq: "4",
			source: "provider_event",
			providerId: "claude",
			conversationId: "conv-native",
		},
	}),
});

const workingNativeRuntime: HmuxAgentRuntimeState = {
	terminalEpoch: "epoch-native",
	revision: "2",
	observedThroughOutputSeq: "4",
	source: "provider_event",
	lifecycle: "running",
	activity: "working",
	attention: "none",
	turnCompletedCount: "1",
	programStatus: { state: "working" },
};

function chattySession(): AgentChatSessionView {
	const fixture = chatComposerSessionFixture("claude");
	const page = fixture.page!;
	return {
		...fixture,
		draftIdentity: {
			agentId: "chatty",
			backendProfileId: "local",
			interactionSessionId: "interaction-chatty",
		},
		page: {
			...page,
			binding: {
				...page.binding,
				agentId: "chatty",
				interactionSessionId: "interaction-chatty",
			},
			pendingRequests: [],
		},
	};
}

describe("WorkConversation", () => {
	beforeEach(() => {
		vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
			function (this: HTMLElement) {
				return this.hasAttribute("data-index") ? 32 : 600;
			},
		);
		mocks.chatSession.mockReset();
		mocks.sendNativePrompt.mockReset();
		mocks.sendNativePrompt.mockResolvedValue({
			terminalEpoch: "epoch-native",
			admittedRevision: "2",
		});
		mocks.readTranscript.mockReset();
		mocks.readTranscript.mockResolvedValue({
			schemaVersion: 1,
			provider: "claude",
			conversationId: "conv-native",
			historyComplete: true,
			entries: [
				{ role: "user", text: "Check auth tests" },
				{ role: "agent", text: "Running auth tests now." },
			],
		});
		mocks.followTranscript.mockReset().mockResolvedValue(() => {});
		mocks.terminalProps.mockReset();
		mocks.inspectRuntime.mockReset().mockResolvedValue({
			state: "stable",
			interactionProfile: "native_cli",
			routeAuthority: testDureBackendRouteAuthority("dure-local", "one", "local"),
			sessionId: "s-native",
			workspaceId: "ws-native",
			selectionRevision: 4,
			launchSelection: {
				model: "fable",
				effort: "high",
				permissionMode: "auto_edit",
			},
		});
		mocks.changeSettings.mockReset().mockResolvedValue({ outcome: "applied" });
		mocks.catalog
			.mockReset()
			.mockResolvedValue({ models: claudeModelCatalog });
		useStore.setState({
			agents: [chatty, nativeClaude],
			agentRuntimeLaunchPresentation: {},
			chatDrafts: {},
			hmuxSessionMetadata: {
				[hmuxSessionMetadataKey("ws-native", "s-native")]: {
					sessionId: "s-native",
					workspaceId: "ws-native",
					lifecycle: "ready",
					terminalEpoch: "epoch-native",
					outputSeq: "4",
					capabilities: ["agent_prompt_while_working_v1"],
				},
			},
			sessionAgentRuntimeState: { "s-native": workingNativeRuntime },
		});
		useAgentAttention.setState({
			...useAgentAttention.getInitialState(),
			displayStates: { "native-claude": "working" },
		});
	});

	afterEach(() => {
		cleanup();
		useComposerDrafts.setState(useComposerDrafts.getInitialState());
		vi.restoreAllMocks();
	});

	it("shows one inline Gemini offer in Work and opens the column's setup terminal on request", async () => {
		const open = vi.fn(async () => true);
		const agent = { ...nativeClaude, provider: "gemini" as const };
		render(
			<TooltipProvider>
				<WorkSignInPlace.Provider value={open}>
					<WorkConversation agent={agent} forceTerminal />
				</WorkSignInPlace.Provider>
			</TooltipProvider>,
		);
		const button = await screen.findByText(t("agents.geminiExtension.install"));
		expect(open).not.toHaveBeenCalled();
		fireEvent.click(button);
		expect(open).toHaveBeenCalledOnce();
	});

	describe("a resting terminal's first message", () => {
		const firstMessage = { profile: "local", name: "Native Claude" };
		const place = writeFirstPlace(firstMessage.profile, nativeClaude.id);
		const identity = nativeAgentChatDraftIdentity(nativeClaude);
		const placeholder = t("team.composer.placeholder", { name: firstMessage.name });
		const show = () => {
			useStore.setState({ sessionAgentRuntimeState: {} });
			useAgentAttention.setState({ displayStates: { "native-claude": "exited" }, restingSince: { "native-claude": 5 } });
			render(<TooltipProvider><WorkConversation agent={nativeClaude} firstMessage={firstMessage} /></TooltipProvider>);
		};
		it("shows the shutdown message instead of waking a resting Codebuff terminal and keeps live input", async ({ onTestFinished }) => {
			const lang = currentLang();
			onTestFinished(() => setLang(lang));
			setLang("en");
			const agent = { ...nativeClaude, provider: "codebuff" as const };
			useStore.setState({ agents: [agent], sessionAgentRuntimeState: {} });
			useAgentAttention.setState({ displayStates: { [agent.id]: "exited" }, restingSince: { [agent.id]: 5 } });
			render(<TooltipProvider><WorkConversation agent={agent} firstMessage={firstMessage} /></TooltipProvider>);
			expect(screen.queryByPlaceholderText(t("team.composer.placeholder", { name: firstMessage.name }))).toBeNull();
			expect(screen.getByText("Codebuff shut down on December 1, 2026. Choose another agent.")).toBeTruthy();
			act(() => {
				useStore.setState({ sessionAgentRuntimeState: { "s-native": workingNativeRuntime } });
				useAgentAttention.setState({ displayStates: { [agent.id]: "working" }, restingSince: {} });
			});
			expect((await screen.findByTestId("work-terminal-view")).dataset.inputDisabled).toBe("false");
			expect(screen.queryByText(/Codebuff shut down/)).toBeNull();
		});

		it("shows a held restart in Work in place of Resume and the composer", async () => {
			vi.useFakeTimers();
			try {
				useStore.setState({ agentRuntimeLaunchPresentation: applyingRestartFixture(nativeClaude) });
				await act(async () => show());
				const button = { name: t("agents.restart.finish") };
				expect(screen.getByText(t("agents.restart.restarting"))).toBeTruthy();
				expect(screen.queryByPlaceholderText(placeholder)).toBeNull();
				expect(screen.queryByRole("button", { name: t("terminal.recovery.resume") })).toBeNull();
				act(() => { vi.advanceTimersByTime(29_999); });
				expect(screen.getByText(t("agents.restart.restarting"))).toBeTruthy();
				expect(screen.queryByRole("button", button)).toBeNull();
				act(() => { vi.advanceTimersByTime(1); });
				expect(screen.getByText(t("agents.restart.unfinished"))).toBeTruthy();
				expect(screen.queryByText(t("agents.restart.restarting"))).toBeNull();
				expect(screen.getByRole("button", button)).toBeTruthy();
			} finally {
				vi.useRealTimers();
			}
		});

		const wake = async () => {
			act(() => {
				useStore.setState({ sessionAgentRuntimeState: { "s-native": workingNativeRuntime } });
				useAgentAttention.setState({ displayStates: { "native-claude": "working" }, restingSince: {} });
			});
			return screen.findByPlaceholderText(t("agents.chat.composerPlaceholder"));
		};

		it.each([
			["missing worktree", "terminal.recovery.recreateWorktree"],
			["held conversation", "terminal.recovery.openInSessions"],
			["signed out", "agents.chat.recovery.signIn"],
		] as const)("offers recovery instead of a first message when blocked (%s)", async (reason, label) => {
			const recover = vi.fn();
			vi.spyOn(ended, "useWorkEndedRecovery").mockReturnValue({
				signInRequired: reason === "signed out",
				recovery: {
					ownerKey: "agent", context: "session", intent: "resume", resume: vi.fn(), restingSinceMs: 5,
					heldElsewhere: reason === "held conversation", openHeldSession: recover,
					signIn: { signIn: recover },
					worktree: reason === "missing worktree" ? {
						path: "/repo/work", branch: "work", inspect: async () => "missing", recreate: recover,
					} : undefined,
				},
			});
			show();
			expect(await screen.findByText("Running auth tests now.")).toBeTruthy();
			const button = await screen.findByRole("button", { name: t(label) });
			expect(screen.queryByPlaceholderText(placeholder)).toBeNull();
			await act(async () => fireEvent.click(button));
			expect(recover).toHaveBeenCalledOnce();
		});

		const withWorktree = (inspect: () => Promise<"missing">, resume = vi.fn()) =>
			vi.spyOn(ended, "useWorkEndedRecovery").mockReturnValue({
				signInRequired: false,
				recovery: {
					ownerKey: "agent", context: "session", intent: "resume", resume, restingSinceMs: 5,
					worktree: { path: "/repo/work", branch: "work", inspect, recreate: async () => {} },
				},
			});

		it("shows the box at once, not Resume while the worktree is looked up", async () => {
			withWorktree(() => new Promise(() => {}));
			show();
			expect(await screen.findByPlaceholderText(placeholder)).toBeTruthy();
			expect(screen.queryByRole("button", { name: t("terminal.recovery.resume") })).toBeNull();
		});

		it("says so when the agent doesn't start after its worktree was made again", async () => {
			withWorktree(async () => "missing", vi.fn().mockRejectedValue(new Error("no start")));
			show();
			const again = await screen.findByRole("button", { name: t("terminal.recovery.recreateWorktree") });
			await act(async () => fireEvent.click(again));
			expect(screen.queryByPlaceholderText(placeholder)).toBeNull();
			expect(screen.getByRole("button", { name: t("terminal.recovery.resume") })).toBeTruthy();
		});

		it("keeps a resting terminal's transcript and draft on row reentry until wake", async () => {
			useStore.setState({ sessionAgentRuntimeState: {} });
			useAgentAttention.setState({ displayStates: { "native-claude": "exited" }, restingSince: { "native-claude": 5 } });
			const column = <TooltipProvider><WorkDirectConversation row={{
				key: "local\nnative-claude", waits: false,
				agent: { id: nativeClaude.id, app: nativeClaude, profile: "local", managed: false, leads: false, needsPerson: false, session: "live" },
			}} /></TooltipProvider>;
			const view = render(column);
			fireEvent.change(await screen.findByPlaceholderText(placeholder), { target: { value: "Continue later" } });
			view.unmount();
			render(column);
			expect(await screen.findByText("Running auth tests now.")).toBeTruthy();
			expect(await wake()).toHaveProperty("value", "Continue later");
		});

		it("moves unfinished words and files once into the live composer on wake", async () => {
			show();
			const first = await screen.findByPlaceholderText(placeholder);
			fireEvent.change(first, { target: { value: "Half a thought" } });
			const file = new File(["png"], "picture.png", { type: "image/png" });
			fireEvent.paste(first, { clipboardData: { files: [file], items: [], types: ["Files"], getData: () => "" } });
			expect(await screen.findByText("picture.png")).toBeTruthy();
			expect(await wake()).toHaveProperty("value", "Half a thought");
			expect(screen.getAllByText("picture.png")).toHaveLength(1);
			expect(useStore.getState().chatDrafts[identity.agentId][agentChatDraftKey(identity)].attachments)
				.toEqual([{ fileName: "picture.png", dataB64: "cG5n" }]);
			expect(useComposerDrafts.getState().drafts.has(place)).toBe(false);
		});

		it("keeps both drafts visible when the live composer already had words", async () => {
			useStore.getState().updateChatDraft(identity, () => ({ text: "Live draft", attachments: [] }));
			show();
			fireEvent.change(await screen.findByPlaceholderText(placeholder), { target: { value: "First draft" } });
			expect(await wake()).toHaveProperty("value", "Live draft");
			expect(screen.getByDisplayValue("First draft")).toBeTruthy();
		});

		it("shows a first send refused after wake without also putting it in the live draft", async () => {
			let refuse!: () => void;
			vi.spyOn(directConversations(), "openWith").mockImplementation(() =>
				new Promise((resolve) => { refuse = () => resolve({ refused: { reason: "frozen" } }); }),
			);
			show();
			const first = await screen.findByPlaceholderText(placeholder);
			fireEvent.change(first, { target: { value: "Please continue" } });
			fireEvent.submit(first.closest("form")!);
			const live = await wake();
			await act(async () => refuse());
			expect(screen.getByText(t("team.notice.frozen"))).toBeTruthy();
			expect(screen.getByDisplayValue("Please continue")).toBeTruthy();
			expect(live).toHaveProperty("value", "");
		});

		it("centers the first box below the transcript in the same column as the live composer", async () => {
			show();
			const column = (box: HTMLElement) => box.closest("form")!.parentElement!.className;
			const first = column(await screen.findByPlaceholderText(placeholder));
			const live = column(await wake());
			expect(live).toContain("max-w-3xl");
			expect(first).toBe(live);
		});

		it("keeps the full-width first box when there are no transcript rows", async () => {
			mocks.readTranscript.mockResolvedValue({
				schemaVersion: 1, provider: "claude", conversationId: "conv-native", historyComplete: true, entries: [],
			});
			show();
			const first = await screen.findByPlaceholderText(placeholder);
			expect(screen.queryByRole("log")).toBeNull();
			expect(first.closest("form")!.parentElement!.className).not.toContain("max-w-3xl");
		});
	});

	it.each(["waiting_owner", "stop_requested", "unconfirmed"] as const)(
		"renders remote %s evidence without inferring a result",
		(delivery) => {
			const running = chattySession();
			const page = running.page!;
			page.place = { kind: "cloud" };
			page.binding.providerId = "antigravity";
			page.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
			running.activeTurn = page.activeTurn;
			page.rows = [
				{
					cursor: page.rows[0].cursor,
					item: {
						...page.rows[0].item,
						...page.activeTurn,
						body: {
							type: "provider_evidence",
							namespace: "antigravity",
							kind: "cloud_delivery",
							value: { delivery },
						},
					},
				},
			];
			mocks.chatSession.mockReturnValue(running);
			render(
				<TooltipProvider>
					<WorkConversation agent={chatty} />
				</TooltipProvider>,
			);
			expect(
				screen.getByText(t(`work.cloud.remote.${delivery}`)),
			).toBeTruthy();
			expect(screen.queryByText(t("work.cloud.remote.result"))).toBeNull();
			expect(screen.queryByText(t("work.cloud.remote.canceled"))).toBeNull();
		},
	);

	it("keeps a resting Codebuff chat readable and restores its composer while running", () => {
		const agent = { ...chatty, provider: "codebuff" as const };
		useStore.setState({ agents: [agent] });
		useAgentAttention.setState({ displayStates: { chatty: "exited" }, restingSince: { chatty: 5 } });
		mocks.chatSession.mockReturnValue(chattySession());
		render(<TooltipProvider><WorkConversation agent={agent} /></TooltipProvider>);
		const input = () => screen.queryByRole("textbox", { name: t("agents.chat.composerLabel") });
		expect(input()).toBeNull();
		expect(screen.getByText(/Codebuff/)).toBeTruthy();
		act(() => useAgentAttention.setState({ displayStates: { chatty: "working" }, restingSince: {} }));
		expect(input()).toBeTruthy();
		expect(screen.queryByText(/Codebuff/)).toBeNull();
	});

	it("starts a direct message with a running Chat without sending its provider draft", async ({ onTestFinished }) => {
		const pins = useStore.getState().pinnedPanes;
		const columns = useWorkConversationStore.getState();
		const side = useWorkSideStore.getState();
		onTestFinished(() => {
			useStore.setState({ pinnedPanes: pins });
			useWorkConversationStore.setState(columns);
			useWorkSideStore.setState(side);
		});
		const running = chattySession();
		running.send = vi.fn();
		mocks.chatSession.mockReturnValue(running);
		const list = directConversations();
		const open = vi.spyOn(list, "openWith").mockResolvedValue({ conversation: "dm", principal: "prn-chatty" });
		const command = vi.fn().mockResolvedValue({ answer: "posted", with: { seq: 1 } });
		vi.spyOn(list, "workspaceOf").mockReturnValue({
			organization: "org-test", client: { command },
		} as unknown as ReturnType<typeof list.workspaceOf>);
		const pinnedPanes = withAgentPinned({}, "local", chatty.id, true);
		useStore.setState({ pinnedPanes });
		useAgentAttention.setState({ displayStates: { chatty: "working" } });
		const column = (profile: string, app: typeof chatty = {
			...chatty, interactionProfile: { ...chatty.interactionProfile!, backendProfileId: profile },
		}) => {
			return <TooltipProvider><WorkDirectConversation row={{
				key: `${profile}\n${app.id}`, waits: false,
				agent: { id: app.id, app, profile, managed: false, leads: false, needsPerson: false, session: "live" },
			}} /></TooltipProvider>;
		};
		const view = render(column("local"));
		const prompt = screen.getByRole("textbox", { name: t("agents.chat.composerLabel") });
		fireEvent.change(prompt, { target: { value: "Provider draft" } });
		fireEvent.click(screen.getByRole("button", { name: t("team.sidebar.startDirectMessage") }));
		const message = () => screen.getByPlaceholderText(t("team.composer.placeholder", { name: "Agent chatty" }));
		expect(message()).toHaveProperty("value", "");
		expect(document.activeElement).toBe(message());
		fireEvent.change(message(), { target: { value: "Check the examples" } });
		view.rerender(column("server-1"));
		fireEvent.click(screen.getByRole("button", { name: t("team.sidebar.startDirectMessage") }));
		expect(message()).toHaveProperty("value", "");
		view.rerender(column("local"));
		expect(message()).toHaveProperty("value", "Check the examples");
		// A session change must not hand this draft to the native prompt on wake.
		view.rerender(column("local", { ...nativeClaude, id: chatty.id, displayName: chatty.displayName }));
		expect(message()).toHaveProperty("value", "Check the examples");
		view.rerender(column("local"));
		fireEvent.click(screen.getByRole("button", { name: t("work.conversation.showWork") }));
		expect(screen.getByRole("textbox", { name: t("work.side.work.composerLabel") })).toHaveProperty("value", "Provider draft");
		expect(open).not.toHaveBeenCalled();
		expect(command).not.toHaveBeenCalled();
		await act(async () => { fireEvent.submit(message().closest("form")!); });
		expect(open).toHaveBeenCalledExactlyOnceWith("local", chatty.id);
		expect(command).toHaveBeenCalledExactlyOnceWith("org-test", expect.objectContaining({
			do: "post", conversation: "dm", body: "Check the examples",
		}));
		expect(running.send).not.toHaveBeenCalled();
		expect(useStore.getState().pinnedPanes).toEqual(pinnedPanes);
		expect(useStore.getState().agents[0].interactionProfile).toEqual(chatty.interactionProfile);
	});

	it("keeps a resting Chat child's own timeline and composer in the main column", () => {
		const app = { ...chatty, runParent: { agentId: "lead" } };
		useAgentAttention.setState({ displayStates: { chatty: "exited" }, restingSince: { chatty: 5 } });
		mocks.chatSession.mockReturnValue(chattySession());
		render(<TooltipProvider><WorkDirectConversation row={{
			key: "local\nchatty", waits: false,
			agent: { id: app.id, app, profile: "local", managed: true, leads: false, needsPerson: false, session: "live" },
		}} /></TooltipProvider>);
		expect(screen.getByRole("region", { name: t("work.conversation.label") })).toBeTruthy();
		expect(screen.getByRole("textbox", { name: t("agents.chat.composerLabel") })).toBeTruthy();
		expect(screen.queryByText(t("work.conversation.nothingYet"))).toBeNull();
	});

	it("renders the structured Chat composer with the Work side placeholder and accessible name, shares its per-agent draft, and sends while responding", async () => {
		const running = chattySession();
		const send = vi.fn(async () => {});
		running.send = send;
		running.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
		running.page = { ...running.page!, activeTurn: running.activeTurn };
		mocks.chatSession.mockReturnValue(running);

		const draftKey = agentChatDraftKey(running.draftIdentity);
		useStore
			.getState()
			.updateChatDraft(running.draftIdentity, () => ({
				text: "Also check refresh",
				attachments: [],
			}));

		render(
			<TooltipProvider>
				<WorkConversation
					agent={chatty}
					composerPlaceholder={t("work.side.work.composerPlaceholder")}
					composerLabel={t("work.side.work.composerLabel")}
				/>
			</TooltipProvider>,
		);

		const input = screen.getByRole("textbox", {
			name: t("work.side.work.composerLabel"),
		}) as HTMLTextAreaElement;
		expect(input.placeholder).toBe(t("work.side.work.composerPlaceholder"));
		expect(input.value).toBe("Also check refresh");

		// Enter queues/sends while a turn is active, through the same session send path.
		fireEvent.keyDown(input, { key: "Enter" });
		await waitFor(() => {
			expect(send).toHaveBeenCalledWith(
				"Also check refresh",
				expect.any(Function),
			);
		});
		expect(
			useStore.getState().chatDrafts[running.draftIdentity.agentId]?.[draftKey]
				?.text ?? "",
		).toBe("");
	});

	it("sends to a working native session through its shared draft and switches to an interactive terminal in place when forceTerminal is true", async () => {
		const nativeIdentity = nativeAgentChatDraftIdentity(nativeClaude);
		const draftKey = agentChatDraftKey(nativeIdentity);
		useStore
			.getState()
			.updateChatDraft(nativeIdentity, () => ({
				text: "Run lint too",
				attachments: [],
			}));
		const onShowTerminal = vi.fn();

		const { rerender } = render(
			<TooltipProvider>
				<WorkConversation
					agent={nativeClaude}
					composerPlaceholder={t("work.side.work.composerPlaceholder")}
					composerLabel={t("work.side.work.composerLabel")}
					onShowTerminal={onShowTerminal}
				/>
			</TooltipProvider>,
		);

		expect(await screen.findByText("Running auth tests now.")).toBeTruthy();
		const input = screen.getByRole("textbox", {
			name: t("work.side.work.composerLabel"),
		}) as HTMLTextAreaElement;
		expect(input.placeholder).toBe(t("work.side.work.composerPlaceholder"));
		expect(input.value).toBe("Run lint too");

		// Send while working goes through the native prompt path and clears the shared draft.
		fireEvent.keyDown(input, { key: "Enter" });
		await waitFor(() => {
			expect(mocks.sendNativePrompt).toHaveBeenCalledWith(
				{
					agentId: nativeClaude.id,
					backendProfileId: "local",
					expectedTerminalEpoch: "epoch-native",
				},
				"Run lint too",
			);
		});
		expect(
			useStore.getState().chatDrafts[nativeIdentity.agentId]?.[draftKey]
				?.text ?? "",
		).toBe("");

		// Clicking "Continue in terminal" switches in place via onShowTerminal.
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.finalResponse.continueInTerminal"),
			}),
		);
		expect(onShowTerminal).toHaveBeenCalledTimes(1);

		// When forceTerminal is true with a focus token, mounts the interactive
		// terminal in place and focuses its terminal input for the dialog.
		rerender(
			<TooltipProvider>
				<WorkConversation
					agent={nativeClaude}
					composerPlaceholder={t("work.side.work.composerPlaceholder")}
					forceTerminal
					focusTerminalToken={1}
					onShowTerminal={onShowTerminal}
				/>
			</TooltipProvider>,
		);
		const terminal = screen.getByTestId("work-terminal-view");
		expect(terminal.textContent).toContain("s-native");
		expect(terminal.getAttribute("data-input-disabled")).toBe("false");
		expect(document.activeElement).toBe(
			screen.getByLabelText(t("terminal.input.ariaLabel")),
		);
	});

	it("offers an agent without a pane its own model, effort and permissions, and says a pick restarts it before one is made (#4171)", async () => {
		render(
			<TooltipProvider>
				<WorkConversation agent={nativeClaude} />
			</TooltipProvider>,
		);
		expect(await screen.findByText("Running auth tests now.")).toBeTruthy();
		await waitFor(() => {
			const pill = launchPill();
			expect(pill.textContent).toMatch(/high/i);
			return pill;
		});
		expect(mocks.inspectRuntime).toHaveBeenCalledWith({
			agentId: nativeClaude.id,
			backendProfileId: "local",
		});

		openLaunchRow(t("work.launch.effortLabel"));
		expect(await screen.findByText(t("agents.runtime.pickRestarts"))).toBeTruthy();
		expect(mocks.changeSettings).not.toHaveBeenCalled();
		await waitFor(() =>
			expect(
				screen
					.getAllByRole("menuitemradio")
					.some((option) => option.dataset.value === "max"),
			).toBe(true),
		);
		fireEvent.click(screen.getAllByRole("menuitemradio").find((item) => item.dataset.value === "max")!);
		await waitFor(() => expect(mocks.changeSettings).toHaveBeenCalledOnce());
		const [request] = mocks.changeSettings.mock.calls[0];
		expect(request).toMatchObject({
			agentId: nativeClaude.id,
			backendProfileId: "local",
		});
		expect(
			request.update({
				model: "fable",
				effort: "high",
				permissionMode: "auto_edit",
			}),
		).toMatchObject({ model: "fable", effort: "max" });
	});

	it("renders inline Sign in again and Switch account buttons when a native terminal agent is signed out", async () => {
		const openSignIn = vi.fn(async () => true);
		const openAccount = vi.fn();
		useAgentAttention.setState({
			...useAgentAttention.getInitialState(),
			displayStates: { "native-claude": "signedOut" },
		});
		render(
			<TooltipProvider>
				<OpenWorkAccount.Provider value={openAccount}>
					<WorkSignInPlace.Provider value={openSignIn}>
						<WorkConversation agent={nativeClaude} />
					</WorkSignInPlace.Provider>
				</OpenWorkAccount.Provider>
			</TooltipProvider>,
		);

		const bar = await waitFor(() => {
			const el = document.querySelector('[data-slot="work-signed-out"]');
			expect(el).not.toBeNull();
			return el as HTMLElement;
		});
		expect(bar.textContent).toContain(t("agents.status.signedOut"));

		const signInButton = screen.getByRole("button", {
			name: t("agents.row.signInExit"),
		});
		fireEvent.click(signInButton);
		expect(openSignIn).toHaveBeenCalledOnce();

		const switchAccountButton = screen.getByRole("button", {
			name: t("agents.chat.recovery.chooseAccount"),
		});
		fireEvent.click(switchAccountButton);
		expect(openAccount).toHaveBeenCalledOnce();
	});

	it("falls back to onShowTerminal for Sign in again when WorkSignInPlace is unavailable", async () => {
		const onShowTerminal = vi.fn();
		useAgentAttention.setState({
			...useAgentAttention.getInitialState(),
			displayStates: { "native-claude": "signedOut" },
		});
		render(
			<TooltipProvider>
				<WorkConversation
					agent={nativeClaude}
					onShowTerminal={onShowTerminal}
				/>
			</TooltipProvider>,
		);

		expect(await screen.findByText("Running auth tests now.")).toBeTruthy();
		const signInButton = screen.getByRole("button", {
			name: t("agents.row.signInExit"),
		});
		fireEvent.click(signInButton);
		expect(onShowTerminal).toHaveBeenCalledOnce();
		expect(
			screen.queryByRole("button", {
				name: t("agents.chat.recovery.chooseAccount"),
			}),
		).toBeNull();
	});

	it("shows a quiet helper line linked via aria-describedby when composerHint is provided", async () => {
		const hint = t("work.side.work.composerHint");
		render(
			<TooltipProvider>
				<WorkConversation
					agent={nativeClaude}
					composerLabel={t("work.side.work.composerLabel")}
					composerHint={hint}
				/>
			</TooltipProvider>,
		);

		const hintEl = await screen.findByText(hint);
		expect(hintEl.getAttribute("data-slot")).toBe("composer-hint");
		const textbox = screen.getByRole("textbox", {
			name: t("work.side.work.composerLabel"),
		});
		expect(textbox.getAttribute("aria-describedby")).toContain(hintEl.id);
	});
});
