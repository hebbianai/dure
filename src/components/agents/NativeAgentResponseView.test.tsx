// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { type ComponentProps, useEffect } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TerminalPage } from "@/components/settings/TerminalPage";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
	getAgentUpdateRun,
	resetAgentUpdateRunForTest,
} from "@/lib/agents/agentUpdateRun";
import { NATIVE_AGENT_PENDING_IDLE_GRACE_MS } from "@/lib/agents/chat/nativeAgentChat";
import { setNativeAgentView } from "@/lib/agents/chatHandoverRuntime";
import type { AgentInputWhileWorking } from "@/lib/agents/providerInputWhileWorking";
import { t } from "@/lib/i18n";
import { dureBackendAnswers } from "@/lib/ipc/dureBackendAnswers";
import {
	normalizePersistedState,
	persistedSlice,
} from "@/lib/persistence/persistedAppState";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	NO_PREVIOUS_BACKEND,
	usePreviousBackendStore,
} from "@/lib/platform/previousBackend";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import { previousBackendFixture } from "@/test/previousBackendFixture";
import { openSelect } from "@/test/select";
import { useAgentHostBuildStore } from "@/lib/agents/agentHostBuildRead";
import { useStore } from "@/store";
import {
	hmuxSessionMetadataFixture,
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { seedAgentHostBuild } from "@/test/agentHostBuildFixtures";
import { beginPaneActionProgress } from "@/lib/workspace/pane/paneActionRegistry";
import { executeAgentSessionWindowCommand } from "@/lib/workspace/window/agentSessionWindowCommandRuntime";
import type { Agent } from "@/types";
import { buttonDisabled } from "@/qa/buttonDisabled";
import type { ProviderConversationTranscriptV1 } from "../../../cli/lib/agent-transcript.mjs";
import { NativeAgentResponseView } from "./NativeAgentResponseView";
import { AgentUpdateAutomatic } from "./AgentUpdateNotice";
import { usePaneRehost } from "@/components/workspace/useAgentSessionWindowRehost";

const mocks = vi.hoisted(() => ({
	read: vi.fn(),
	send: vi.fn(),
	answer: vi.fn(),
	answerQuestion: vi.fn(),
	mounted: vi.fn(),
	unmounted: vi.fn(),
	rehost: vi.fn(),
	update: vi.fn(),
	startCurrent: vi.fn(),
	// What the provider adapter and the agent's Host say about typed input
	// during a turn.
	inputWhileWorking: "idle_only" as AgentInputWhileWorking,
}));
vi.mock("@/lib/ipc/conversations", () => ({
	readProviderConversationTranscript: (...args: unknown[]) =>
		mocks.read(...args),
	// As an older desktop answers: the view reads when its cursor moves.
	followProviderConversationTranscript: async () => {
		throw new Error("unknown command");
	},
	readAgentBackgroundWork: async () => ({
		items: [],
		counts: { subagents: 0, workflows: 0, shells: 0, monitors: 0 },
		truncated: false,
	}),
}));
vi.mock("@/components/agents/useNativeAgentInputWhileWorking", () => ({
	useNativeAgentInputWhileWorking: () => mocks.inputWhileWorking,
}));
vi.mock("@/lib/sessions/managed/managedBuildRehostWorkflow", () => ({
	rehostManagedBuild: (...args: unknown[]) => mocks.rehost(...args),
}));
vi.mock("@/lib/agents/agentUpdateBackend", () => ({
	agentUpdateBackend: {
		update: (...args: unknown[]) => mocks.update(...args),
		check: vi.fn(),
		startAgain: vi.fn(),
		host: () => ({
			revision: "1",
			resting: { kind: "waiting", reason: "agent_working", message: "" },
		}),
		asks: () => ({}),
		setAsk: vi.fn(),
		message: vi.fn(),
		focused: () => new Set(),
		watchHosts: () => () => {},
		tick: () => () => {},
		now: () => 0,
	},
}));
vi.mock("@/lib/ipc/durePreviousBackend", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/durePreviousBackend")>()),
	startCurrentBackend: mocks.startCurrent,
}));
vi.mock("@/lib/ipc/dureAgentNativeInput", () => ({
	sendNativeAgentPrompt: (...args: unknown[]) => mocks.send(...args),
	answerNativeAgentApproval: (...args: unknown[]) => mocks.answer(...args),
	answerNativeAgentQuestion: (...args: unknown[]) =>
		mocks.answerQuestion(...args),
}));
vi.mock("@/lib/interactions/inboxWakeReads", () => ({
	inboxWakeReads: { known: () => undefined, read: async () => undefined },
}));
vi.mock("@/components/agents/chat/ChatMarkdown", () => ({
	ChatMarkdown: ({ markdown }: { markdown: string }) => <div>{markdown}</div>,
}));

const agent = {
	...managedAgentFixture(),
	id: "agent-one",
	provider: "codex",
	sessionId: "session-one",
	sessionKind: "pty",
	runtimeBinding: managedBindingFixture({
		sessionId: "session-one",
		workspaceId: "workspace-one",
		conversationIdentity: {
			...stopFenceFixture({ terminalEpoch: "epoch-one" }),
			schemaVersion: 1,
			sessionId: "session-one",
			workspaceId: "workspace-one",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			providerId: "codex",
			conversationId: "conversation-one",
		},
	}),
} as Agent;
function Terminal() {
	useEffect(() => {
		mocks.mounted();
		return () => {
			mocks.unmounted();
		};
	}, []);
	return <input aria-label="Native prompt" defaultValue="unsent draft" />;
}
type ViewProps = ComponentProps<typeof NativeAgentResponseView>;
function Pane({ paneId, ...props }: ViewProps & { paneId: string }) {
	const rehost = usePaneRehost(props.agent, paneId);
	return <NativeAgentResponseView {...props} rehost={rehost} />;
}
const view = (
	current = agent,
	disabled = false,
	paneId?: string,
	launchSelection?: AgentLaunchSelectionSurface,
) => {
	const props: ViewProps = {
		agent: current,
		disabled,
		launchSelection,
		setView: async (next) => setNativeAgentView(current.id, next),
		children: <Terminal />,
	};
	return paneId ? <Pane {...props} paneId={paneId} /> : <NativeAgentResponseView {...props} />;
};
const reply = (
	conversationId = "conversation-one",
	finalResponse = "Final answer",
) => ({
	schemaVersion: 1,
	provider: "codex",
	conversationId,
	historyComplete: true,
	finalResponse,
	entries: [{ role: "agent", text: "Tool preamble" }],
});
function runtime(
	state: AgentDisplayState,
	count = "1",
	terminalEpoch = "epoch-one",
	// Claude Code says it is working through its own status.
	programWorks = state === "working",
) {
	act(() => {
		useAgentAttention.setState({ displayStates: { [agent.id]: state } });
		useStore.setState({
			sessionAgentRuntimeState: {
				[agent.sessionId]: {
					terminalEpoch,
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
					lifecycle: "running",
					activity: state === "working" ? "working" : "waiting",
					...(programWorks ? { programStatus: { state: "working" } } : {}),
					attention:
						state === "blocked"
							? "approval_required"
							: state === "error"
								? "error"
								: "none",
					turnCompletedCount: count,
				},
			},
		});
	});
}
beforeEach(() => {
	vi.clearAllMocks();
	useAgentHostBuildStore.setState({ backends: {} });
	mocks.inputWhileWorking = "idle_only";
	vi.stubEnv("PROD", false);
	vi.stubEnv("VITE_DURE_INTERFACE_MODE_POLICY", "");
	useStore
		.getState()
		.setUiPrefs({ interfaceMode: "pro", agentFinalResponseOnly: true });
	mocks.read.mockResolvedValue(reply());
	// The pane's view is remembered on the Agent record in the store.
	useStore.setState({ agents: [agent] });
	runtime("waiting");
});
afterEach(() => {
	cleanup();
	vi.unstubAllEnvs();
	useBackendCompatibilityStore.setState({ localBackend: null });
	resetAgentUpdateRunForTest();
});

/** Dure 0.2.151 is installed and the agent's Host still runs 0.2.142: its
 * pane offers Update to 0.2.151. */
function olderRelease() {
	useBackendCompatibilityStore.setState({
		localBackend: {
			profileId: "local",
			remote: null,
			kind: "current",
			version: "0.2.151",
		},
	});
	useStore.setState({
		projects: [
			{
				id: agent.projectId,
				name: "Project",
				path: "/repo",
				kind: "local",
				isRepo: true,
			},
		],
		hmuxSessionMetadata: hmuxSessionMetadataFixture({
			sessionId: "session-one",
			workspaceId: "workspace-one",
			terminalEpoch: "epoch-one",
		}),
	});
	seedAgentHostBuild(agent, "0.2.142");
}

describe("Pro final response presentation", () => {
	it("does not cover a terminal with another generation's conversation identity", () => {
		runtime("waiting", "1", "epoch-replacement");
		render(view());
		expect(screen.getByRole("textbox")).toBeTruthy();
		expect(mocks.read).not.toHaveBeenCalled();
	});
	it("does not flash the previous final answer after an interrupted next request", async () => {
		render(view());
		await screen.findByText("Final answer");
		runtime("working");
		mocks.read.mockResolvedValue({ ...reply(), finalResponse: null });
		runtime("waiting");
		expect(screen.queryByText("Final answer")).toBeNull();
		await waitFor(() => expect(screen.getByRole("textbox")).toBeTruthy());
	});
	it("applies the settings toggle immediately, persists it, and keeps the native draft mounted", async () => {
		render(
			<>
				<TerminalPage />
				{view()}
			</>,
		);
		await screen.findByText("Final answer");
		expect(screen.queryByText("Tool preamble")).toBeNull();
		expect(screen.queryByRole("textbox", { name: "Native prompt" })).toBeNull();
		const toggle = screen.getByRole("switch", {
			name: t("settings.terminal.finalResponseOnly.title"),
		});
		fireEvent.click(toggle);
		expect(screen.getByRole("textbox")).toHaveProperty("value", "unsent draft");
		expect(
			normalizePersistedState(
				JSON.parse(JSON.stringify(persistedSlice(useStore.getState()))),
			),
		).toHaveProperty("uiPrefs.agentFinalResponseOnly", false);
		fireEvent.click(toggle);
		await screen.findByText("Final answer");
		expect(
			normalizePersistedState(
				JSON.parse(JSON.stringify(persistedSlice(useStore.getState()))),
			),
		).toHaveProperty("uiPrefs.agentFinalResponseOnly", true);
		expect(mocks.mounted).toHaveBeenCalledTimes(1);
		expect(mocks.unmounted).not.toHaveBeenCalled();
	});
	it("hides both the setting and presentation after switching to Basic, retaining the saved preference", async () => {
		render(
			<>
				<TerminalPage />
				{view()}
			</>,
		);
		await screen.findByText("Final answer");
		act(() => useStore.getState().setUiPrefs({ interfaceMode: "basic" }));
		expect(
			screen.queryByRole("switch", {
				name: t("settings.terminal.finalResponseOnly.title"),
			}),
		).toBeNull();
		expect(screen.getByRole("textbox")).toBeTruthy();
		expect(useStore.getState().uiPrefs.agentFinalResponseOnly).toBe(true);
	});
	it("obeys Basic-only build policy even with a saved Beta preference", () => {
		vi.stubEnv("VITE_DURE_INTERFACE_MODE_POLICY", "basic-only");
		render(
			<>
				<TerminalPage />
				{view()}
			</>,
		);
		expect(
			screen.queryByRole("switch", {
				name: t("settings.terminal.finalResponseOnly.title"),
			}),
		).toBeNull();
		expect(screen.getByRole("textbox")).toBeTruthy();
		expect(mocks.read).not.toHaveBeenCalled();
	});
	it("shows quiet work, allows native input, and refreshes after the next Host completion", async () => {
		runtime("working", "0");
		render(view());
		expect(screen.getByRole("status").textContent).toBe(t("common.working"));
		expect(mocks.read).not.toHaveBeenCalled();
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.finalResponse.continueInTerminal"),
			}),
		);
		expect(screen.getByRole("textbox")).toBeTruthy();
		runtime("waiting");
		await screen.findByText("Final answer");
		mocks.read.mockResolvedValue(reply("conversation-one", "Second answer"));
		runtime("waiting", "2");
		await screen.findByText("Second answer");
		expect(screen.queryByText("Final answer")).toBeNull();
	});
	it.each(["blocked", "input", "error", "unknown", "exited"] as const)(
		"exposes native interaction on %s",
		async (state) => {
			render(view());
			await screen.findByText("Final answer");
			runtime(state);
			expect(screen.getByRole("textbox")).toBeTruthy();
		},
	);
	it("cannot show a late response from a replaced conversation", async () => {
		let resolve!: (value: ReturnType<typeof reply>) => void;
		mocks.read.mockImplementationOnce(
			() =>
				new Promise((done) => {
					resolve = done;
				}),
		);
		const mounted = render(view());
		mocks.read.mockResolvedValue(reply("conversation-two", "New answer"));
		mounted.rerender(
			view({
				...agent,
				runtimeBinding: {
					...agent.runtimeBinding,
					conversationIdentity: {
						providerId: "codex",
						conversationId: "conversation-two",
						terminalEpoch: "epoch-one",
					},
				},
			} as Agent),
		);
		await screen.findByText("New answer");
		await act(async () => resolve(reply("conversation-one", "Stale answer")));
		expect(screen.queryByText("Stale answer")).toBeNull();
	});
	it("keeps recovery, unsupported providers, and remote terminals usable", () => {
		const mounted = render(view(agent, true));
		expect(screen.getByRole("textbox")).toBeTruthy();
		mounted.rerender(view({ ...agent, provider: "gemini" }));
		expect(screen.getByRole("textbox")).toBeTruthy();
		mounted.rerender(
			view({
				...agent,
				runtimeBinding: { ...agent.runtimeBinding, source: "ssh" },
			} as Agent),
		);
		expect(screen.getByRole("textbox")).toBeTruthy();
		expect(mocks.read).not.toHaveBeenCalled();
	});
	it.each([null, "reject"])(
		"exposes the terminal when final text is unavailable (%s)",
		async (result) => {
			if (result === "reject")
				mocks.read.mockRejectedValue(new Error("read failed"));
			else mocks.read.mockResolvedValue({ ...reply(), finalResponse: null });
			render(view());
			await waitFor(() => expect(screen.getByRole("textbox")).toBeTruthy());
		},
	);
});

describe("Pro conversation view", () => {
	const conversationName = () => t("agents.nativeChat.conversation");
	const history = (
		entries: ProviderConversationTranscriptV1["entries"] = [],
	) => ({
		...reply(),
		finalResponse: "Second answer",
		entries: [
			{ role: "user", text: "First question" },
			{ role: "agent", text: "First answer" },
			...entries,
		],
	});
	const composer = () =>
		screen.getByRole("textbox", {
			name: t("agents.chat.composerLabel"),
		}) as HTMLTextAreaElement;
	const send = () =>
		screen.getByRole("button", {
			name: t("agents.chat.send"),
		}) as HTMLButtonElement;
	const sendDisabled = () => buttonDisabled(send());
	// The pane toolbar's View menu writes the remembered view.
	const showConversation = () =>
		act(() => setNativeAgentView(agent.id, "conversation"));
	const showTerminal = () =>
		act(() => setNativeAgentView(agent.id, "terminal"));
	const nativePrompt = () =>
		screen.queryByRole("textbox", { name: "Native prompt" });
	const sendPrompt = async (text: string) => {
		fireEvent.change(composer(), { target: { value: text } });
		fireEvent.click(send());
		await screen.findByText(t("agents.nativeChat.reason.pending"));
	};

	beforeEach(() => {
		// jsdom has no layout; expose a visible viewport to the real virtualizer.
		vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
			function (this: HTMLElement) {
				return this.hasAttribute("data-index") ? 32 : 600;
			},
		);
		useStore.getState().setUiPrefs({ agentFinalResponseOnly: false });
		useStore.setState({ chatDrafts: {} });
		mocks.read.mockResolvedValue(history());
		mocks.send.mockResolvedValue({ terminalEpoch: "epoch-one", recordId: "1" });
	});
	afterEach(() => {
		vi.restoreAllMocks();
	});

	it("flips between the terminal and the conversation without losing either", async () => {
		render(view());
		expect(screen.getByRole("textbox", { name: "Native prompt" })).toBeTruthy();
		showConversation();
		await screen.findByText("First answer");
		expect(screen.getByText("First question")).toBeTruthy();
		expect(screen.queryByRole("textbox", { name: "Native prompt" })).toBeNull();
		fireEvent.change(composer(), { target: { value: "draft prompt" } });

		// The composer's way to the terminal is an icon control, named for
		// assistive technology and its tooltip.
		const toTerminal = screen.getByRole("button", {
			name: t("agents.finalResponse.continueInTerminal"),
		});
		expect(toTerminal.textContent).toBe("");
		expect(toTerminal.getAttribute("type")).toBe("button");
		fireEvent.click(toTerminal);
		expect(
			screen.getByRole("textbox", { name: "Native prompt" }),
		).toHaveProperty("value", "unsent draft");
		expect(screen.queryByText("First answer")).toBeNull();

		showConversation();
		await screen.findByText("First answer");
		expect(composer().value).toBe("draft prompt");
		showTerminal();
		expect(screen.getByRole("textbox", { name: "Native prompt" })).toBeTruthy();
		expect(mocks.mounted).toHaveBeenCalledTimes(1);
		expect(mocks.unmounted).not.toHaveBeenCalled();
		// The pane kept the read; flipping at the same cursor does not repeat it.
		expect(mocks.read).toHaveBeenCalledTimes(1);
	});

	it("shows the agent's tool calls as one collapsed line between the messages", async () => {
		mocks.read.mockResolvedValue({
			...history(),
			tools: [
				{
					afterEntries: 1,
					callId: "call-read",
					name: "Read",
					state: "completed",
					input: { file_path: "/repo/src/a.ts" },
				},
				{
					afterEntries: 1,
					callId: "call-run",
					name: "Bash",
					state: "failed",
					input: { command: "pnpm test" },
				},
			],
		});
		render(view());
		showConversation();
		const headline = await screen.findByText(
			[t("agents.chat.workReadOne"), t("agents.chat.workRunOne")].join(" · "),
		);
		expect(mocks.read).toHaveBeenCalledWith("codex", expect.any(String), {
			includeTools: true,
		});
		expect(screen.getByText(t("agents.chat.workFailedOne"))).toBeTruthy();
		// Between the prompt and the answer, collapsed until opened.
		const prompt = screen.getByText("First question");
		const answer = screen.getByText("First answer");
		expect(
			prompt.compareDocumentPosition(headline) &
				Node.DOCUMENT_POSITION_FOLLOWING,
		).toBeTruthy();
		expect(
			headline.compareDocumentPosition(answer) &
				Node.DOCUMENT_POSITION_FOLLOWING,
		).toBeTruthy();
		expect(screen.queryByText("pnpm test")).toBeNull();
	});

	it("sends at an idle prompt and keeps it pending until the transcript has it", async () => {
		runtime("waiting", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "Third question" } });
		fireEvent.click(send());

		await waitFor(() =>
			expect(mocks.send).toHaveBeenCalledWith(
				{
					agentId: "agent-one",
					backendProfileId: "local",
					expectedTerminalEpoch: "epoch-one",
				},
				"Third question",
			),
		);
		await screen.findByText(t("agents.nativeChat.reason.pending"));
		expect(screen.getByText("Third question")).toBeTruthy();
		expect(composer().value).toBe("");
		expect(sendDisabled()).toBe(true);

		runtime("working", "1");
		await screen.findByText(t("agents.nativeChat.reason.working"));
		expect(screen.getByText("Third question")).toBeTruthy();

		mocks.read.mockResolvedValue(
			history([
				{ role: "user", text: "Third question" },
				{ role: "agent", text: "Third answer" },
			]),
		);
		runtime("waiting", "2");
		await screen.findByText("Third answer");
		expect(screen.getAllByText("Third question")).toHaveLength(1);
		expect(
			screen.queryByText(t("agents.nativeChat.reason.pending")),
		).toBeNull();
		fireEvent.change(composer(), { target: { value: "Fourth" } });
		await waitFor(() => expect(sendDisabled()).toBe(false));
		expect(mocks.send).toHaveBeenCalledTimes(1);
	});

	it("sends after a turn that ended on a provider error, as typing in the terminal would", async () => {
		runtime("error", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		expect(
			screen.queryByText(t("agents.nativeChat.reason.attention")),
		).toBeNull();
		fireEvent.change(composer(), { target: { value: "retry" } });
		await waitFor(() => expect(sendDisabled()).toBe(false));
		fireEvent.click(send());

		await waitFor(() =>
			expect(mocks.send).toHaveBeenCalledWith(
				expect.objectContaining({ agentId: "agent-one" }),
				"retry",
			),
		);
		await screen.findByText(t("agents.nativeChat.reason.pending"));
	});

	it("explains a closed composer and shows a Host refusal inline", async () => {
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		expect(
			screen.getByText(t("agents.nativeChat.reason.working")),
		).toBeTruthy();

		runtime("blocked", "1");
		await screen.findByText(t("agents.nativeChat.reason.attention"));

		mocks.send.mockRejectedValueOnce({ code: "hmux_agent_prompt_refused" });
		fireEvent.change(composer(), { target: { value: "Try now" } });
		expect(sendDisabled()).toBe(true);
		runtime("waiting", "1");
		await waitFor(() => expect(sendDisabled()).toBe(false));
		fireEvent.click(send());
		const alert = await screen.findByRole("alert");
		expect(alert.textContent).toContain(t("agents.nativeChat.error.refused"));
		expect(alert.textContent).toContain("hmux_agent_prompt_refused");
		expect(composer().value).toBe("Try now");
	});

	describe("a send the backend failed", () => {
		// What the app's backend coordinator answered while its CLI bootstrap
		// kept failing (#1736).
		const startupFailed = {
			code: "backend_reconcile_cli_bootstrap_failed",
			message:
				"the local backend could not start; check the CLI installation and retry",
		};
		// Another request in this window gets the backend's answer, after
		// the failure on screen.
		const backendAnswers = async () => {
			await act(() => new Promise((resolve) => setTimeout(resolve, 2)));
			act(() => dureBackendAnswers.note("local"));
		};
		const failSend = async (text: string) => {
			fireEvent.change(composer(), { target: { value: text } });
			fireEvent.click(send());
			return screen.findByRole("alert");
		};
		afterEach(() => {
			useBackendCompatibilityStore.setState({
				compatibility: null,
				localBackend: null,
			});
			usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND });
			mocks.startCurrent.mockReset();
		});

		// This computer's backend runs an older release than this app.
		const olderBackend = () =>
			act(() =>
				useBackendCompatibilityStore.setState({
					compatibility: {
						mode: "current",
						comparisonBasis: "runtime-fingerprint",
						frontendBuildId: "0.2.116+front",
						frontendSourceRevision: null,
						frontendWorktreeOverlay: "unknown",
						frontendRuntimeFingerprint: null,
						backend: {
							name: "dure-backend",
							packageVersion: "0.2.116",
							protocolVersion: 1,
							buildId: "0.2.116+back",
							runtimeFingerprint: null,
							features: [],
						},
						missingFeatures: [],
					},
					localBackend: {
						profileId: "local",
						remote: null,
						kind: "behind",
						version: "0.2.99",
					},
				}),
			);

		it("says when and why, offers Try again, and goes once the backend answers", async () => {
			mocks.send
				.mockRejectedValueOnce(startupFailed)
				.mockRejectedValueOnce(startupFailed);
			render(view());
			showConversation();
			await screen.findByText("First answer");
			const alert = await failSend("Are you there?");
			expect(alert.textContent).toContain(
				t("agents.nativeChat.error.backendUnreachable"),
			);
			expect(alert.textContent).not.toContain("CLI installation");
			// When it failed and its code, on a details line under the sentence.
			const details = alert.querySelector("time")?.parentElement;
			expect(details?.textContent).toContain(
				"backend_reconcile_cli_bootstrap_failed",
			);
			expect(details?.textContent).not.toContain(
				t("agents.nativeChat.error.backendUnreachable"),
			);
			expect(composer().value).toBe("Are you there?");

			// Try again sends the kept draft again; the backend is still down.
			fireEvent.click(
				within(alert).getByRole("button", { name: t("common.retry") }),
			);
			await waitFor(() => expect(mocks.send).toHaveBeenCalledTimes(2));
			expect(mocks.send).toHaveBeenLastCalledWith(
				expect.objectContaining({ agentId: "agent-one" }),
				"Are you there?",
			);
			await screen.findByRole("alert");

			await backendAnswers();
			await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
			expect(composer().value).toBe("Are you there?");
		});

		it("names an older backend and its fix, and stays until a send gets through", async () => {
			olderBackend();
			mocks.send.mockRejectedValueOnce({
				code: "backend_transport_capability_missing",
				message: "the selected backend does not declare a required capability",
			});
			render(view());
			showConversation();
			await screen.findByText("First answer");
			const alert = await failSend("Are you there?");
			expect(alert.textContent).toContain(
				t("agents.nativeChat.error.backendOlder", {
					version: "0.2.99",
					app: "0.2.116",
				}),
			);
			// It keeps answering what it can; that does not end it, nor does
			// this window no longer knowing its release.
			await backendAnswers();
			act(() => useBackendCompatibilityStore.setState({ localBackend: null }));
			await backendAnswers();
			expect(screen.getByRole("alert")).toBe(alert);

			// The current backend runs again: Try again sends it.
			fireEvent.click(
				within(alert).getByRole("button", { name: t("common.retry") }),
			);
			await screen.findByText(t("agents.nativeChat.reason.pending"));
			expect(screen.queryByRole("alert")).toBeNull();
		});

		it("starts the current backend in the older one's place", async () => {
			olderBackend();
			mocks.send.mockRejectedValueOnce({
				code: "backend_transport_capability_missing",
			});
			let started!: () => void;
			mocks.startCurrent
				.mockRejectedValueOnce("an older Dure backend is still running")
				.mockReturnValueOnce(
					new Promise<void>((resolve) => {
						started = resolve;
					}),
				);
			render(view());
			showConversation();
			await screen.findByText("First answer");
			const alert = await failSend("Are you there?");
			expect(alert.textContent).not.toContain("dure backend activate");
			const start = () =>
				within(alert).getByRole("button", {
					name: t("agents.nativeChat.error.startCurrent", { app: "0.2.116" }),
				});
			// Until the new one runs, sending it again would fail the same way.
			const retry = () =>
				within(alert).queryByRole("button", { name: t("common.retry") });
			expect(retry()).toBeNull();

			// It can't take over: that is said here, in the CLI's words.
			fireEvent.click(start());
			await within(alert).findByText(
				t("agents.nativeChat.error.startCurrentFailed", { app: "0.2.116" }),
			);
			expect(alert.textContent).toContain(
				"an older Dure backend is still running",
			);
			expect(retry()).toBeNull();

			fireEvent.click(start());
			await within(alert).findByRole("button", {
				name: t("agents.nativeChat.error.startingCurrent", { app: "0.2.116" }),
			});
			expect(retry()).toBeNull();
			await act(async () => started());
			// It says so, whatever the window still knows of the older one.
			const running = t("agents.nativeChat.error.currentStarted", {
				app: "0.2.116",
			});
			await within(alert).findByText(running);
			act(() => useBackendCompatibilityStore.setState({ localBackend: null }));
			expect(alert.textContent).toContain(running);
			expect(composer().value).toBe("Are you there?");
			fireEvent.click(retry() as HTMLElement);
			await screen.findByText(t("agents.nativeChat.reason.pending"));
			expect(screen.queryByRole("alert")).toBeNull();
		});

		it("shows a start another Chat asked for, and where an older one in the way is settled", async () => {
			olderBackend();
			mocks.send.mockRejectedValueOnce({
				code: "backend_transport_capability_missing",
			});
			render(view());
			showConversation();
			await screen.findByText("First answer");
			const alert = await failSend("Are you there?");
			act(() =>
				usePreviousBackendStore.setState({
					shown: previousBackendFixture(null, null, true),
				}),
			);
			fireEvent.click(
				within(alert).getByRole("button", {
					name: t("agents.nativeChat.error.startingCurrent", {
						app: "0.2.116",
					}),
				}),
			);
			expect(mocks.startCurrent).not.toHaveBeenCalled();

			act(() =>
				usePreviousBackendStore.setState({
					shown: previousBackendFixture(null, null, true, true),
				}),
			);
			expect(
				within(alert).getByRole("button", {
					name: t("common.backend.updatingData"),
				}),
			).toBeTruthy();

			act(() =>
				usePreviousBackendStore.setState({ shown: previousBackendFixture() }),
			);
			const opened: (string | undefined)[] = [];
			const stop = onOpenSettings((page) => opened.push(page));
			fireEvent.click(
				within(alert).getByRole("button", {
					name: t("agents.nativeChat.error.showBackends", {
						page: t("settings.nav.servers").toLowerCase(),
					}),
				}),
			);
			stop();
			expect(opened).toEqual(["backends"]);
		});

		it("keeps a refusal until the next send, whatever the backend answers", async () => {
			mocks.send.mockRejectedValueOnce({ code: "hmux_agent_prompt_refused" });
			render(view());
			showConversation();
			await screen.findByText("First answer");
			const alert = await failSend("Are you there?");
			expect(
				within(alert).queryByRole("button", { name: t("common.retry") }),
			).toBeNull();
			await backendAnswers();
			expect(screen.getByRole("alert")).toBe(alert);
		});
	});

	describe("the pane's update strip shared with its large window", () => {
		const source = {
			action: "agent_rehost", agentId: agent.id, desktopId: "space",
			panelId: "pane-one", replyWindowLabel: "win-large-view",
		} as const;
		const watch = () => executeAgentSessionWindowCommand({ ...source, step: "watch" });
		const press = () => executeAgentSessionWindowCommand({ ...source, step: "run", command: "update" });
		const offer = { version: "0.2.151", refused: false, refreshing: false, rowText: null };
		const button = { name: t("agents.update.paneAction", { version: offer.version }) };
		const spaces = useStore.getState().spaces;
		function mountPane() {
			const pane = render(view(agent, false, source.panelId));
			showConversation();
			return pane;
		}
		beforeEach(() => {
			mocks.update.mockReset();
			mocks.inputWhileWorking = "host_predates";
			olderRelease();
			useStore.setState({
				spaces: [{ id: "space", name: "Source" }, { id: "other", name: "Other" }],
				layouts: { space: { panels: {
					"pane-one": { contentComponent: "agent", params: { agentRef: { agentId: agent.id } } },
				} } },
			});
			runtime("working");
			render(<AgentUpdateAutomatic />);
		});
		afterEach(async () => {
			await executeAgentSessionWindowCommand({ ...source, step: "unwatch" });
			act(() => useStore.setState({ spaces, layouts: {} }));
		});

		it("offers and runs the update from Work with only a saved layout", async () => {
			await expect(watch()).resolves.toMatchObject({ presentation: offer });
			mocks.update.mockResolvedValueOnce({ kind: "refused", message: "offline" });
			await act(press);
			expect(mocks.update).toHaveBeenCalledOnce();
			await expect(watch()).resolves.toMatchObject({
				presentation: { ...offer, refused: true, rowText: expect.stringContaining("offline") },
			});
		});

		it("keeps a running update when the Space leaves the cache", async () => {
			const pane = mountPane();
			mocks.update.mockResolvedValueOnce({ kind: "waiting", reason: "agent_working", message: "" });
			await act(press);
			pane.unmount();
			await expect(watch()).resolves.toMatchObject({
				presentation: { ...offer, version: null, rowText: t("agents.update.state.working") },
			});
		});

		it("runs the main window's offer through the original route after Move to New Window", async () => {
			await expect(watch()).resolves.toMatchObject({ presentation: offer });
			act(() => useStore.setState(({ layouts, spaces }) => ({
				spaces: [...spaces, { id: "popout", name: "Popout", kind: "popout" }],
				layouts: { popout: layouts.space },
			})));
			mocks.update.mockResolvedValueOnce({ kind: "waiting", reason: "agent_working", message: "" });
			await act(press);
			expect(mocks.update).toHaveBeenCalledOnce();
			await expect(watch()).resolves.toMatchObject({
				presentation: { ...offer, version: null, rowText: t("agents.update.state.working") },
			});
		});

		it("accepts the original route after Move to Space and rejects it once the pane is gone", async () => {
			await expect(watch()).resolves.toMatchObject({ presentation: offer });
			act(() => useStore.setState(({ layouts }) => ({ layouts: { other: layouts.space } })));
			mocks.update.mockResolvedValueOnce({ kind: "refused", message: "offline" });
			await act(press);
			expect(mocks.update).toHaveBeenCalledOnce();
			act(() => useStore.setState({ layouts: {} }));
			await expect(press()).rejects.toThrow(/mismatch/);
			expect(mocks.update).toHaveBeenCalledOnce();
		});

		it.each(["the large window", "both windows"])("adds one row for two presses in %s and publishes its progress", async (where) => {
			mountPane();
			expect(screen.getByRole("button", button)).toBeTruthy();
			await expect(watch()).resolves.toMatchObject({ presentation: offer });
			let finish!: (outcome: unknown) => void;
			mocks.update.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
			await act(async () => {
				const first = press();
				if (where === "both windows") fireEvent.click(screen.getByRole("button", button));
				else await press();
				await first;
			});
			expect(mocks.update).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
				agentId: agent.id, sessionId: agent.sessionId, toVersion: offer.version,
			}));
			expect(getAgentUpdateRun().rows).toHaveLength(1);
			expect(mocks.rehost).not.toHaveBeenCalled();
			const updating = t("agents.update.state.updating");
			expect(screen.getByText(updating)).toBeTruthy();
			await expect(watch()).resolves.toMatchObject({ presentation: { ...offer, version: null, rowText: updating } });
			await act(async () => finish({ kind: "waiting", reason: "agent_working", message: "" }));
			const waiting = `${t("agents.update.state.working")}. ${t("agents.update.refreshNow")}`;
			expect(screen.getByText(waiting)).toBeTruthy();
			expect(screen.queryByRole("button", button)).toBeNull();
			await expect(watch()).resolves.toMatchObject({
				presentation: { ...offer, version: null, rowText: t("agents.update.state.working") },
			});
		});

		it("shares the pane's refusal, retry and Refresh lock", async () => {
			mountPane();
			let stop = () => {};
			act(() => { stop = beginPaneActionProgress(source.panelId, "rehost"); });
			try {
				await expect(watch()).resolves.toMatchObject({ presentation: { ...offer, refreshing: true } });
				expect(screen.getByRole("button", button)).toHaveProperty("disabled", true);
				await press();
				expect(mocks.update).not.toHaveBeenCalled();
			} finally {
				act(stop);
			}
			mocks.update.mockResolvedValueOnce({ kind: "refused", message: "offline" });
			await act(press);
			const rowText = t("agents.update.state.refused", { version: "0.2.142", message: "offline." });
			expect(screen.getByRole("alert").textContent).toContain(rowText);
			expect(screen.getByRole("button", button)).toHaveProperty("disabled", false);
			await expect(watch()).resolves.toMatchObject({ presentation: { ...offer, refused: true, rowText } });
		});
	});

	it("offers a local agent on an older Dure its update, which hands it to Update agents", async () => {
		mocks.inputWhileWorking = "host_predates";
		olderRelease();
		mocks.update.mockResolvedValueOnce({
			kind: "waiting",
			reason: "agent_working",
			message: "",
		});
		runtime("working", "1");
		render(view(agent, false, "pane-one"));
		showConversation();
		await screen.findByText("First answer");
		// Why Send is closed and what the update costs: never the idle-only
		// reason, which an update would not change.
		expect(
			screen.getByText(t("agents.nativeChat.reason.hostOutdated")),
		).toBeTruthy();
		expect(screen.getByText(t("agents.update.betweenTurns"))).toBeTruthy();
		expect(
			screen.queryByText(t("agents.nativeChat.reason.working")),
		).toBeNull();
		expect(composer().getAttribute("aria-describedby")).toBe(
			screen.getByText(t("agents.nativeChat.reason.hostOutdated")).id,
		);
		fireEvent.change(composer(), { target: { value: "Also check the logs" } });
		expect(sendDisabled()).toBe(true);

		const update = screen.getByRole("button", {
			name: t("agents.update.paneAction", { version: "0.2.151" }),
		});
		fireEvent.click(update);
		// The run is the one sender: it asks, and the backend refuses for now.
		await waitFor(() =>
			expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
				expect.objectContaining({
					agentId: "agent-one",
					sessionId: "session-one",
					name: agent.name,
					fromVersion: "0.2.142",
					toVersion: "0.2.151",
				}),
			),
		);
		expect(mocks.rehost).not.toHaveBeenCalled();
		// The run asks again once it rests: the strip says that row, quietly,
		// names Refresh, and has no button, since the run has it in hand.
		expect(
			await screen.findByText(
				`${t("agents.update.state.working")}. ${t("agents.update.refreshNow")}`,
			),
		).toBeTruthy();
		expect(screen.queryByRole("alert")).toBeNull();
		expect(screen.queryByRole("button", { name: /0\.2\.151/ })).toBeNull();
		expect(
			getAgentUpdateRun().rows.map((row) => [row.agentId, row.state.kind]),
		).toEqual([["agent-one", "waiting"]]);
		expect(composer().value).toBe("Also check the logs");
	});

	it("says why the run could not ask for a local agent's update, beside the way to try again", async () => {
		mocks.inputWhileWorking = "host_predates";
		olderRelease();
		mocks.update
			.mockResolvedValueOnce({ kind: "refused", message: "offline" })
			.mockResolvedValueOnce({ kind: "updated" });
		runtime("working", "1");
		render(view(agent, false, "pane-one"));
		showConversation();
		await screen.findByText("First answer");
		const update = () =>
			screen.getByRole("button", {
				name: t("agents.update.paneAction", { version: "0.2.151" }),
			});

		fireEvent.click(update());
		const alert = await screen.findByRole("alert");
		expect(alert.textContent).toContain(
			t("agents.update.state.refused", {
				message: "offline.",
				version: "0.2.142",
			}),
		);
		fireEvent.click(update());
		await waitFor(() => expect(mocks.update).toHaveBeenCalledTimes(2));
		await waitFor(() =>
			expect(
				getAgentUpdateRun().rows.map((row) => [row.agentId, row.state.kind]),
			).toEqual([["agent-one", "updated"]]),
		);
	});

	it("names Refresh for a local agent with no update to offer, and no rehost", async () => {
		mocks.inputWhileWorking = "host_predates";
		runtime("working", "1");
		render(view(agent, false, "pane-one"));
		showConversation();
		await screen.findByText("First answer");
		expect(
			screen.getByText(t("agents.nativeChat.reason.hostOutdated")),
		).toBeTruthy();
		expect(screen.getByText(t("agents.update.refreshNow"))).toBeTruthy();
		expect(
			screen.queryByRole("button", { name: t("workspace.rehost.action") }),
		).toBeNull();
		expect(mocks.rehost).not.toHaveBeenCalled();
	});

	it("only explains a Host started before the update where no pane can rehost it", async () => {
		mocks.inputWhileWorking = "host_predates";
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		expect(screen.getByRole("status").textContent).toBe(
			t("agents.nativeChat.reason.hostOutdated"),
		);
		expect(
			screen.queryByRole("button", { name: t("workspace.rehost.action") }),
		).toBeNull();
		expect(mocks.rehost).not.toHaveBeenCalled();
	});

	it("queues a message while the agent works when its provider's prompt takes typed input", async () => {
		mocks.inputWhileWorking = "accepted";
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		expect(
			screen.queryByText(t("agents.nativeChat.reason.working")),
		).toBeNull();
		fireEvent.change(composer(), { target: { value: "Also check the logs" } });
		expect(sendDisabled()).toBe(false);
		fireEvent.click(send());

		await screen.findByText(t("agents.chat.queuedInput"));
		expect(mocks.send).toHaveBeenCalledWith(
			expect.objectContaining({ agentId: "agent-one" }),
			"Also check the logs",
		);
		// Queued once, at the end of the conversation, below the running turn's
		// live line; the composer is clear and gives no second hint.
		expect(screen.getAllByText("Also check the logs")).toHaveLength(1);
		expect(
			screen
				.getByText(t("agents.chat.streaming"))
				.compareDocumentPosition(screen.getByText("Also check the logs")) &
				Node.DOCUMENT_POSITION_FOLLOWING,
		).toBeTruthy();
		expect(composer().value).toBe("");
		expect(screen.queryByRole("status")).toBeNull();

		// The turn took it up; the next read shows it where the agent did.
		mocks.read.mockResolvedValue(
			history([
				{ role: "user", text: "Also check the logs" },
				{ role: "agent", text: "The logs are clean" },
			]),
		);
		runtime("waiting", "2");
		await screen.findByText("The logs are clean");
		expect(screen.getAllByText("Also check the logs")).toHaveLength(1);
		expect(screen.queryByText(t("agents.chat.queuedInput"))).toBeNull();
	});

	it("queues a second and a third message during one turn, in the order sent", async () => {
		mocks.inputWhileWorking = "accepted";
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		const followUps = [
			"Also check the logs",
			"Then the metrics",
			"Keep it short",
		];
		for (const [index, text] of followUps.entries()) {
			fireEvent.change(composer(), { target: { value: text } });
			expect(sendDisabled()).toBe(false);
			fireEvent.click(send());
			await waitFor(() =>
				expect(screen.getAllByText(t("agents.chat.queuedInput"))).toHaveLength(
					index + 1,
				),
			);
			expect(composer().value).toBe("");
		}
		expect(mocks.send.mock.calls.map(([, text]) => text)).toEqual(followUps);
		// The first of the run says it for all; the others say it only to a
		// screen reader, and sit close under it.
		const captions = () =>
			screen
				.getAllByText(t("agents.chat.queuedInput"))
				.map((caption) => !caption.classList.contains("sr-only"));
		expect(captions()).toEqual([true, false, false]);
		const shown = () =>
			followUps
				.map((text) => screen.getByText(text))
				.sort((left, right) =>
					left.compareDocumentPosition(right) & Node.DOCUMENT_POSITION_FOLLOWING
						? -1
						: 1,
				)
				.map((element) => element.textContent);
		expect(shown()).toEqual(followUps);

		// No step of the turn took them up, so the agent runs them together as
		// the next turn. The read at the turn's end holds all three.
		const taken = followUps.map((text) => ({ role: "user", text }) as const);
		mocks.read.mockResolvedValue(history([...taken]));
		runtime("waiting", "2");
		await waitFor(() =>
			expect(screen.queryByText(t("agents.chat.queuedInput"))).toBeNull(),
		);
		expect(shown()).toEqual(followUps);
		// The Host counts that turn's end too, which brings its answer in.
		mocks.read.mockResolvedValue(
			history([...taken, { role: "agent", text: "All three are done" }]),
		);
		runtime("waiting", "3");
		await screen.findByText("All three are done");
		expect(shown()).toEqual(followUps);
	});

	/** The turn goes on past an approval, which reads the conversation again. */
	const turnGoesOn = (
		...taken: ProviderConversationTranscriptV1["entries"]
	) => {
		mocks.read.mockResolvedValue(history([...taken]));
		runtime("blocked", "1");
		runtime("working", "1");
	};

	it("shows messages taken up during the turn once, and what stays queued after them", async () => {
		mocks.inputWhileWorking = "accepted";
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		const queue = async (text: string, count: number) => {
			fireEvent.change(composer(), { target: { value: text } });
			fireEvent.click(send());
			await waitFor(() =>
				expect(screen.getAllByText(t("agents.chat.queuedInput"))).toHaveLength(
					count,
				),
			);
		};
		await queue("/review the build", 1);
		await queue("Also check the logs", 2);
		await queue("Then the metrics", 3);

		// The command runs after the turn; the last one came after the step.
		turnGoesOn({ role: "user", text: "Also check the logs" });
		await waitFor(() =>
			expect(screen.getAllByText(t("agents.chat.queuedInput"))).toHaveLength(2),
		);
		for (const text of [
			"/review the build",
			"Also check the logs",
			"Then the metrics",
		]) {
			expect(screen.getAllByText(text)).toHaveLength(1);
		}

		// The first is taken up: the caption moves to the new first.
		turnGoesOn(
			{ role: "user", text: "Also check the logs" },
			{ role: "user", text: "/review the build" },
		);
		await waitFor(() =>
			expect(screen.getAllByText(t("agents.chat.queuedInput"))).toHaveLength(1),
		);
		expect(
			screen
				.getByText(t("agents.chat.queuedInput"))
				.classList.contains("sr-only"),
		).toBe(false);
	});

	it("keeps queued messages queued when an inbox wake is taken up before them", async () => {
		mocks.inputWhileWorking = "accepted";
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		for (const text of ["Also check the logs", "Then the metrics"]) {
			fireEvent.change(composer(), { target: { value: text } });
			fireEvent.click(send());
			await screen.findByText(text);
		}
		const wake = {
			role: "user",
			text: "Dure inbox message: 02cd4ff143f1",
			origin: { kind: "inbox_wake", reference: "02cd4ff143f1", messages: 1 },
		} as const;
		const captions = () =>
			screen
				.queryAllByText(t("agents.chat.queuedInput"))
				.map((caption) => !caption.classList.contains("sr-only"));
		/** The wake's row and both messages, each once, from the top down. */
		const order = () =>
			[
				t("agents.chat.inbox.message"),
				"Also check the logs",
				"Then the metrics",
			]
				.map((text) => screen.getByText(text))
				.sort((left, right) =>
					left.compareDocumentPosition(right) & Node.DOCUMENT_POSITION_FOLLOWING
						? -1
						: 1,
				)
				.map((element) => element.textContent);

		turnGoesOn(wake);
		await screen.findByText(t("agents.chat.inbox.message"));
		expect(captions()).toEqual([true, false]);
		expect(order()).toEqual([
			t("agents.chat.inbox.message"),
			"Also check the logs",
			"Then the metrics",
		]);

		turnGoesOn(wake, { role: "user", text: "Also check the logs" });
		await waitFor(() => expect(captions()).toEqual([true]));
		expect(order()).toEqual([
			t("agents.chat.inbox.message"),
			"Also check the logs",
			"Then the metrics",
		]);

		mocks.read.mockResolvedValue(
			history([
				wake,
				{ role: "user", text: "Also check the logs" },
				{ role: "user", text: "Then the metrics" },
				{ role: "agent", text: "All done" },
			]),
		);
		runtime("waiting", "2");
		await screen.findByText("All done");
		expect(captions()).toEqual([]);
		expect(order()).toEqual([
			t("agents.chat.inbox.message"),
			"Also check the logs",
			"Then the metrics",
		]);
	});

	it("shows a message queued behind one sent before the first read once each", async () => {
		mocks.inputWhileWorking = "accepted";
		mocks.read.mockRejectedValueOnce(new Error("read failed"));
		render(view());
		showConversation();
		await screen.findByText(t("agents.nativeChat.transcriptUnavailable"));
		await sendPrompt("Look at the logs");
		turnGoesOn({ role: "user", text: "Look at the logs" });
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "Then the metrics" } });
		fireEvent.click(send());
		await screen.findByText(t("agents.chat.queuedInput"));

		turnGoesOn(
			{ role: "user", text: "Look at the logs" },
			{ role: "user", text: "Then the metrics" },
		);
		await waitFor(() =>
			expect(screen.queryByText(t("agents.chat.queuedInput"))).toBeNull(),
		);
		expect(screen.getAllByText("Look at the logs")).toHaveLength(1);
		expect(screen.getAllByText("Then the metrics")).toHaveLength(1);
	});

	it("keeps queued messages queued while the Host holds the turn open for them", async () => {
		mocks.inputWhileWorking = "accepted";
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "Also check the logs" } });
		fireEvent.click(send());
		await screen.findByText(t("agents.chat.queuedInput"));

		// The Host keeps activity at working until the queued prompt finishes
		// (#1620 / #2362), even past the idle grace period.
		vi.useFakeTimers({ shouldAdvanceTime: true });
		try {
			mocks.read.mockResolvedValue(
				history([{ role: "agent", text: "The turn is over" }]),
			);
			await act(async () => {
				vi.advanceTimersByTime(NATIVE_AGENT_PENDING_IDLE_GRACE_MS * 2);
			});
			expect(screen.getByText(t("agents.chat.queuedInput"))).toBeTruthy();
			expect(screen.getAllByText("Also check the logs")).toHaveLength(1);
			// It holds nothing: the next message queues behind it.
			fireEvent.change(composer(), { target: { value: "Then the metrics" } });
			fireEvent.click(send());
			await waitFor(() =>
				expect(screen.getAllByText(t("agents.chat.queuedInput"))).toHaveLength(
					2,
				),
			);
			// Once the Host settles the queued turn, queued input clears.
			runtime("waiting", "2");
			await waitFor(() =>
				expect(screen.queryByText(t("agents.chat.queuedInput"))).toBeNull(),
			);
		} finally {
			vi.useRealTimers();
		}
	});

	it("opens the composer and ends Responding when the program rests after an Escape interrupt", async () => {
		mocks.inputWhileWorking = "accepted";
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		expect(screen.getByText(t("agents.chat.streaming"))).toBeTruthy();

		// Escape leaves Host activity at working while Claude Code reports idle (#1727).
		act(() => {
			useStore.setState({
				sessionAgentRuntimeState: {
					[agent.sessionId]: {
						terminalEpoch: "epoch-one",
						revision: "2",
						observedThroughOutputSeq: "2",
						source: "provider_event",
						lifecycle: "running",
						activity: "working",
						attention: "none",
						programStatus: { state: "idle" },
						turnCompletedCount: "1",
					},
				},
			});
		});

		await waitFor(() =>
			expect(screen.queryByText(t("agents.chat.streaming"))).toBeNull(),
		);
		expect(
			screen.queryByText(t("agents.nativeChat.reason.unreported")),
		).toBeNull();
		fireEvent.change(composer(), { target: { value: "Continue from here" } });
		expect(sendDisabled()).toBe(false);
	});

	it("says an input that leaves no entry is queued only until the agent rests", async () => {
		mocks.inputWhileWorking = "accepted";
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "/status" } });
		fireEvent.click(send());
		await screen.findByText(t("agents.chat.queuedInput"));

		mocks.read.mockResolvedValue(
			history([{ role: "agent", text: "The turn is over" }]),
		);
		runtime("waiting", "2");
		await screen.findByText("The turn is over");
		await waitFor(() =>
			expect(screen.queryByText(t("agents.chat.queuedInput"))).toBeNull(),
		);
	});

	it("keeps the text of an unconfirmed message the turn ended without", async () => {
		mocks.inputWhileWorking = "accepted";
		mocks.send.mockRejectedValueOnce({
			code: "agent_runtime_native_input_unconfirmed",
		});
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "Also check the logs" } });
		fireEvent.click(send());
		await screen.findByRole("alert");

		// It never reached the terminal: the running turn ends as it would have.
		mocks.read.mockResolvedValue(
			history([{ role: "agent", text: "The turn is over" }]),
		);
		runtime("waiting", "2");
		await screen.findByText("The turn is over");
		// It may still stand in the terminal, so Send waits with it.
		expect(composer().value).toBe("Also check the logs");
		expect(sendDisabled()).toBe(true);
		// Nothing ever shows it: the idle grace opens Send, with the text.
		vi.useFakeTimers({ shouldAdvanceTime: true });
		try {
			runtime("working", "2");
			runtime("waiting", "2");
			await act(async () => {
				vi.advanceTimersByTime(NATIVE_AGENT_PENDING_IDLE_GRACE_MS + 500);
			});
			await waitFor(() => expect(sendDisabled()).toBe(false));
		} finally {
			vi.useRealTimers();
		}
		expect(composer().value).toBe("Also check the logs");
	});

	it("keeps the next message in the box when the terminal holds a person's unsent text", async () => {
		mocks.inputWhileWorking = "accepted";
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "Also check the logs" } });
		fireEvent.click(send());
		await screen.findByText(t("agents.chat.queuedInput"));

		// The person typed in the terminal meanwhile: the Host refuses.
		mocks.send.mockRejectedValueOnce({ code: "hmux_input_draft_pending" });
		fireEvent.change(composer(), { target: { value: "Then the metrics" } });
		fireEvent.click(send());
		const alert = await screen.findByRole("alert");
		expect(alert.textContent).toContain(
			t("agents.nativeChat.error.terminalDraft"),
		);
		expect(screen.getAllByText(t("agents.chat.queuedInput"))).toHaveLength(1);
		expect(composer().value).toBe("Then the metrics");
		expect(sendDisabled()).toBe(false);
	});

	it("holds an unconfirmed send like a sent one so it is never queued twice", async () => {
		mocks.inputWhileWorking = "accepted";
		mocks.send.mockRejectedValueOnce({
			code: "agent_runtime_native_input_unconfirmed",
		});
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "Also check the logs" } });
		fireEvent.click(send());

		const alert = await screen.findByRole("alert");
		expect(alert.textContent).toContain(
			t("agents.nativeChat.error.unconfirmed"),
		);
		// It may be in the terminal already: shown queued, Send held, and the
		// draft kept in case it is not.
		expect(screen.getByText(t("agents.chat.queuedInput"))).toBeTruthy();
		expect(composer().value).toBe("Also check the logs");
		expect(sendDisabled()).toBe(true);

		// It did arrive: once the conversation shows it, the kept draft goes,
		// so one click cannot queue it a second time.
		mocks.read.mockResolvedValue(
			history([
				{ role: "user", text: "Also check the logs" },
				{ role: "agent", text: "The logs are clean" },
			]),
		);
		runtime("waiting", "2");
		await screen.findByText("The logs are clean");
		await waitFor(() => expect(composer().value).toBe(""));
		expect(screen.getAllByText("Also check the logs")).toHaveLength(1);
	});

	it("queues a message the Host admitted after the turn started, though the view showed it idle", async () => {
		mocks.inputWhileWorking = "accepted";
		mocks.send.mockResolvedValueOnce({
			terminalEpoch: "epoch-one",
			recordId: "1",
			admittedRevision: "2",
		});
		runtime("waiting", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "Also check the logs" } });
		fireEvent.click(send());
		expect(await screen.findByText(t("agents.chat.queuedInput"))).toBeTruthy();
	});

	it("never types into an approval while the agent works: the card answers it", async () => {
		mocks.inputWhileWorking = "accepted";
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "keep going" } });
		expect(sendDisabled()).toBe(false);

		runtime("blocked", "1");
		await screen.findByText(t("agents.nativeChat.reason.attention"));
		expect(sendDisabled()).toBe(true);
		fireEvent.keyDown(composer(), { key: "Enter" });
		expect(mocks.send).not.toHaveBeenCalled();
	});

	it("shows a pending approval with its command and answers it from the card", async () => {
		const answerOnceItStood = async (answer: "allow" | "deny") => {
			const button = () =>
				screen.getByRole("button", { name: t(`agents.chat.${answer}`) });
			await waitFor(() =>
				expect(button().getAttribute("aria-disabled")).toBeNull(),
			);
			fireEvent.click(button());
		};
		const asking = (attentionId: string, answerable = true) =>
			act(() => {
				useAgentAttention.setState({
					displayStates: { [agent.id]: "blocked" },
				});
				useStore.setState({
					sessionAgentRuntimeState: {
						[agent.sessionId]: {
							terminalEpoch: "epoch-one",
							revision: "2",
							observedThroughOutputSeq: "1",
							source: "provider_event",
							lifecycle: "running",
							activity: "waiting",
							attention: "approval_required",
							attentionId,
							approvalRequest: {
								toolName: "Bash",
								summary: "cargo test -p dure",
								...(answerable
									? {
											choices: ["approve", "deny"],
											dialogName: "approve Bash: cargo test -p dure",
										}
									: { choices: [] }),
							},
							turnCompletedCount: "1",
						},
					},
				});
			});
		asking("attention-7");
		mocks.answer.mockRejectedValueOnce({
			code: "agent_runtime_native_answer_changed",
		});
		render(view());
		showConversation();
		await screen.findByText(
			t("agents.nativeChat.approval.title", { tool: "Bash" }),
		);
		expect(screen.getByText("cargo test -p dure")).toBeTruthy();
		expect(
			screen.getByText(t("agents.nativeChat.reason.request")),
		).toBeTruthy();

		await answerOnceItStood("deny");
		const alert = await screen.findByRole("alert");
		expect(alert.textContent).toContain(
			t("agents.nativeChat.answer.error.changed"),
		);
		expect(mocks.answer).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: agent.id,
				expectedTerminalEpoch: "epoch-one",
			}),
			"attention-7",
			"deny",
		);

		// Once its dialog is not on the terminal, the card only leads there.
		asking("attention-8", false);
		await screen.findByText(t("agents.nativeChat.approval.inTerminal"));
		// Said once: the composer neither repeats it nor offers the way again.
		for (const repeated of [
			"agents.nativeChat.reason.attention",
			"agents.chat.requestDetails",
		]) {
			expect(screen.queryByText(t(repeated))).toBeNull();
		}
		expect(
			screen.queryByRole("button", {
				name: t("agents.finalResponse.continueInTerminal"),
			}),
		).toBeNull();
		expect(screen.queryByRole("alert")).toBeNull();
		expect(screen.getByText("cargo test -p dure")).toBeTruthy();
		for (const name of ["deny", "allow", "allowAlways"]) {
			expect(
				screen.queryByRole("button", { name: t(`agents.chat.${name}`) }),
			).toBeNull();
		}
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.nativeChat.answer.openTerminal"),
			}),
		);
		await screen.findByRole("textbox", { name: "Native prompt" });
		showConversation();

		// The next approval is answered and leaves the chat once it landed.
		mocks.answer.mockResolvedValueOnce({
			terminalEpoch: "epoch-one",
			attentionId: "attention-9",
		});
		asking("attention-9");
		await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
		await answerOnceItStood("allow");
		await waitFor(() =>
			expect(
				screen.queryByText(
					t("agents.nativeChat.approval.title", { tool: "Bash" }),
				),
			).toBeNull(),
		);
		expect(mocks.answer).toHaveBeenLastCalledWith(
			expect.anything(),
			"attention-9",
			"approve",
		);
	});

	it("shows what a pending question asks and leads to the terminal until it closes", async () => {
		const runtime = (fields: Record<string, unknown>) =>
			act(() => {
				useAgentAttention.setState({
					displayStates: { [agent.id]: fields.attention === "none" ? "working" : "input" },
				});
				useStore.setState({
					sessionAgentRuntimeState: {
						[agent.sessionId]: {
							terminalEpoch: "epoch-one",
							revision: "2",
							observedThroughOutputSeq: "1",
							source: "provider_event",
							lifecycle: "running",
							activity: "waiting",
							attention: "input_required",
							attentionId: "attention-4",
							turnCompletedCount: "1",
							...fields,
						},
					},
				});
			});
		runtime({
			questionRequest: {
				questions: [
					{
						header: "Database",
						question: "Which database should the service use?",
						options: [
							{ label: "PostgreSQL", description: "Relational, with the team's tooling" },
							{ label: "SQLite", description: "One file, no server to run" },
						],
						otherAnswer: true,
					},
				],
			},
		});
		render(view());
		showConversation();
		await screen.findByText("Which database should the service use?");
		for (const shown of [
			"Database",
			"PostgreSQL",
			"One file, no server to run",
			t("agents.chat.questionOtherOption"),
			t("agents.nativeChat.question.inTerminal"),
		]) {
			expect(screen.getByText(shown)).toBeTruthy();
		}
		// Said once: the composer neither repeats it nor offers the way again.
		for (const repeated of [
			"agents.nativeChat.reason.attention",
			"agents.chat.requestDetails",
			"agents.chat.submitAnswer",
			"agents.chat.declineQuestion",
		]) {
			expect(screen.queryByText(t(repeated))).toBeNull();
		}
		expect(
			screen.queryByRole("button", {
				name: t("agents.finalResponse.continueInTerminal"),
			}),
		).toBeNull();
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.nativeChat.answer.openTerminal"),
			}),
		);
		await screen.findByRole("textbox", { name: "Native prompt" });
		showConversation();
		expect(screen.getByText("Which database should the service use?")).toBeTruthy();

		// Answered in the terminal, it leaves the chat at once.
		runtime({ attention: "none", attentionId: undefined, activity: "working" });
		await waitFor(() =>
			expect(screen.queryByText("Which database should the service use?")).toBeNull(),
		);
		expect(screen.queryByText(t("agents.nativeChat.question.inTerminal"))).toBeNull();
	});

	it("answers a question with one of its options while its dialog takes one", async () => {
		const asked = "Which database should the service use?";
		const asking = (attentionId: string, dialogName?: string) =>
			act(() => {
				useAgentAttention.setState({ displayStates: { [agent.id]: "input" } });
				useStore.setState({
					sessionAgentRuntimeState: {
						[agent.sessionId]: {
							terminalEpoch: "epoch-one",
							revision: "2",
							observedThroughOutputSeq: "1",
							source: "provider_event",
							lifecycle: "running",
							activity: "waiting",
							attention: "input_required",
							attentionId,
							turnCompletedCount: "1",
							questionRequest: {
								questions: [
									{
										header: "Database",
										question: asked,
										options: [
											{ label: "PostgreSQL", description: "Relational" },
											{ label: "SQLite", description: "One file" },
										],
										otherAnswer: true,
									},
								],
								...(dialogName ? { dialogName } : {}),
							},
						},
					},
				});
			});
		const submit = () =>
			screen.getByRole("button", { name: t("agents.chat.submitAnswer") });
		const pick = async (label: string) => {
			fireEvent.click(await screen.findByRole("radio", { name: label }));
			await waitFor(() => expect(submit().getAttribute("aria-disabled")).toBeNull());
			fireEvent.click(submit());
		};
		const NAME = `answer: ${asked} (PostgreSQL · SQLite)`;
		asking("attention-4", NAME);
		mocks.answerQuestion.mockRejectedValueOnce({
			code: "agent_runtime_native_answer_changed",
		});
		render(view());
		showConversation();
		await screen.findByText(asked);
		expect(screen.getByText(t("agents.nativeChat.reason.request"))).toBeTruthy();
		// A form inside the composer's would submit the page itself in a
		// browser, never the answer.
		expect(submit().closest("form")?.parentElement?.closest("form")).toBeNull();
		// The answer in the person's own words, and declining, are the
		// terminal's.
		for (const absent of [
			"agents.chat.questionOtherOption",
			"agents.chat.otherAnswer",
			"agents.chat.declineQuestion",
			"agents.nativeChat.question.inTerminal",
		]) {
			expect(screen.queryByText(t(absent))).toBeNull();
		}

		await pick("SQLite");
		const alert = await screen.findByRole("alert");
		expect(alert.textContent).toContain(t("agents.nativeChat.answer.error.changed"));
		expect(mocks.answerQuestion).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: agent.id,
				expectedTerminalEpoch: "epoch-one",
			}),
			"attention-4",
			asked,
			"SQLite",
		);

		// Once its dialog takes no answer, the card only leads to the terminal.
		asking("attention-5");
		await screen.findByText(t("agents.nativeChat.question.inTerminal"));
		expect(screen.queryByRole("radio", { name: "SQLite" })).toBeNull();
		expect(screen.queryByRole("alert")).toBeNull();

		// The next question is answered and leaves the chat once it landed.
		mocks.answerQuestion.mockResolvedValueOnce({
			terminalEpoch: "epoch-one",
			attentionId: "attention-6",
		});
		asking("attention-6", NAME);
		await pick("PostgreSQL");
		await waitFor(() => expect(screen.queryByText(asked)).toBeNull());
		expect(mocks.answerQuestion).toHaveBeenLastCalledWith(
			expect.anything(),
			"attention-6",
			asked,
			"PostgreSQL",
		);
	});

	it("leaves a question its Host says nothing of to the terminal, as before", async () => {
		act(() => {
			useAgentAttention.setState({ displayStates: { [agent.id]: "input" } });
			useStore.setState({
				sessionAgentRuntimeState: {
					[agent.sessionId]: {
						terminalEpoch: "epoch-one",
						revision: "2",
						observedThroughOutputSeq: "1",
						source: "provider_event",
						lifecycle: "running",
						activity: "waiting",
						attention: "input_required",
						attentionId: "attention-4",
						turnCompletedCount: "1",
					},
				},
			});
		});
		render(view());
		showConversation();
		await screen.findByText(t("agents.nativeChat.reason.attention"));
		expect(screen.queryByText(t("agents.nativeChat.question.inTerminal"))).toBeNull();
		expect(
			screen.getByRole("button", {
				name: t("agents.finalResponse.continueInTerminal"),
			}),
		).toBeTruthy();
	});

	it("re-reads for a new presentation owner instead of staying on loading", async () => {
		const mounted = render(view());
		showConversation();
		await screen.findByText("First answer");
		expect(mocks.read).toHaveBeenCalledTimes(1);
		mounted.rerender(
			view({
				...agent,
				executionProfile: {
					kind: "credential_reference",
					reference_id: "account-b",
					credential_generation: "2",
				},
			}),
		);
		await waitFor(() => expect(mocks.read).toHaveBeenCalledTimes(2));
		await screen.findByText("First answer");
		expect(screen.queryByText(t("common.loading"))).toBeNull();
	});

	it("lets a draft be typed while the agent works and sends only at an idle prompt", async () => {
		runtime("working", "1");
		render(view());
		showConversation();
		await screen.findByText("First answer");
		expect(composer().disabled).toBe(false);
		fireEvent.change(composer(), { target: { value: "Next step" } });
		expect(composer().value).toBe("Next step");
		expect(sendDisabled()).toBe(true);
		fireEvent.keyDown(composer(), { key: "Enter" });
		expect(mocks.send).not.toHaveBeenCalled();

		runtime("waiting", "1");
		await waitFor(() => expect(sendDisabled()).toBe(false));
		fireEvent.keyDown(composer(), { key: "Enter" });
		await waitFor(() =>
			expect(mocks.send).toHaveBeenCalledWith(
				expect.objectContaining({ agentId: "agent-one" }),
				"Next step",
			),
		);
	});

	it("keeps the draft in the shared draft store across a pane remount", async () => {
		const first = render(view());
		showConversation();
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "Moving draft" } });
		expect(useStore.getState().chatDrafts["agent-one"]).toEqual({
			[JSON.stringify(["local", "native:agent-one"])]: {
				text: "Moving draft",
				attachments: [],
			},
		});
		first.unmount();

		render(view());
		showConversation();
		await screen.findByText("First answer");
		expect(composer().value).toBe("Moving draft");
	});

	it("reopens the composer after a TUI-only input once the runtime stays idle, keeping the row as sent", async () => {
		vi.useFakeTimers({ shouldAdvanceTime: true });
		try {
			render(view());
			showConversation();
			await screen.findByText("First answer");
			await sendPrompt("/help");
			expect(mocks.send).toHaveBeenCalledWith(expect.anything(), "/help");

			// The Host stays at its idle prompt; no turn and no transcript entry.
			await act(async () => {
				vi.advanceTimersByTime(NATIVE_AGENT_PENDING_IDLE_GRACE_MS - 500);
			});
			expect(
				screen.getByText(t("agents.nativeChat.reason.pending")),
			).toBeTruthy();
			expect(screen.getByText("/help")).toBeTruthy();

			await act(async () => {
				vi.advanceTimersByTime(1_000);
			});
			expect(
				screen.queryByText(t("agents.nativeChat.reason.pending")),
			).toBeNull();
			// The sent row stays; only the composer reopens.
			expect(screen.getByText("/help")).toBeTruthy();
			fireEvent.change(composer(), { target: { value: "/status" } });
			expect(sendDisabled()).toBe(false);
		} finally {
			vi.useRealTimers();
		}
	});

	it("keeps a repeated prompt pending when the first read failed, showing it once", async () => {
		mocks.read.mockRejectedValueOnce(new Error("read failed"));
		render(view());
		showConversation();
		await screen.findByText(t("agents.nativeChat.transcriptUnavailable"));
		// The transcript (once readable) already ends with this same text.
		await sendPrompt("First question");

		runtime("working", "1");
		await screen.findByText("First answer");
		runtime("waiting", "1");
		await screen.findByText(t("agents.nativeChat.reason.pending"));
		expect(screen.getAllByText("First question")).toHaveLength(1);
		fireEvent.change(composer(), { target: { value: "again" } });
		expect(sendDisabled()).toBe(true);
	});

	it("does not settle a real prompt early while the agent works on it", async () => {
		vi.useFakeTimers({ shouldAdvanceTime: true });
		try {
			render(view());
			showConversation();
			await screen.findByText("First answer");
			await sendPrompt("Long task");
			runtime("working", "1");
			await act(async () => {
				vi.advanceTimersByTime(NATIVE_AGENT_PENDING_IDLE_GRACE_MS * 3);
			});
			expect(screen.getByText("Long task")).toBeTruthy();
			expect(
				screen.getByText(t("agents.nativeChat.reason.working")),
			).toBeTruthy();
		} finally {
			vi.useRealTimers();
		}
	});

	it("keeps a pending prompt through a brief runtime transition and never offers it again", async () => {
		let confirm!: (value: unknown) => void;
		mocks.send.mockImplementationOnce(
			() =>
				new Promise((done) => {
					confirm = done;
				}),
		);
		const mounted = render(view());
		showConversation();
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "Only once" } });
		fireEvent.click(send());
		// The line of a send on its way shows once it has lasted.
		await screen.findByText(
			t("agents.nativeChat.reason.sending"),
			undefined,
			{ timeout: 3_000 },
		);

		// A transition (resume / runtime switch) hides the conversation view
		// while the Host write is still in flight.
		mounted.rerender(view(agent, true));
		expect(screen.queryByText(conversationName())).toBeNull();
		await act(async () =>
			confirm({ terminalEpoch: "epoch-one", recordId: "1" }),
		);

		// The runtime projection also drops for a moment (reconnect).
		act(() => useStore.setState({ sessionAgentRuntimeState: {} }));
		mounted.rerender(view());
		runtime("waiting", "1");

		await screen.findByText(t("agents.nativeChat.reason.pending"));
		expect(screen.getByText("Only once")).toBeTruthy();
		fireEvent.change(composer(), { target: { value: "Only once" } });
		expect(sendDisabled()).toBe(true);
		fireEvent.keyDown(composer(), { key: "Enter" });
		expect(mocks.send).toHaveBeenCalledTimes(1);
	});

	it("shows the terminal itself when asked, even with final-response-only on", async () => {
		useStore.getState().setUiPrefs({ agentFinalResponseOnly: true });
		mocks.read.mockResolvedValue(history());
		render(view());
		// The final-response overlay covers the terminal at rest.
		await screen.findByText("Second answer");
		expect(nativePrompt()).toBeNull();

		showConversation();
		await screen.findByText("First answer");
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.finalResponse.continueInTerminal"),
			}),
		);
		expect(nativePrompt()).toBeTruthy();
		expect(screen.queryByText("Second answer")).toBeNull();
		expect(useStore.getState().agents[0]?.nativeView).toBe("terminal");

		showConversation();
		await screen.findByText("First answer");
		showTerminal();
		expect(nativePrompt()).toBeTruthy();
		expect(screen.queryByText("Second answer")).toBeNull();
	});

	it("keeps no control row over the live terminal", () => {
		const mounted = render(view());
		const terminal = nativePrompt() as HTMLElement;
		const terminalFrame = terminal.closest(".relative") as HTMLElement;
		// The View control lives in the pane toolbar; nothing here sits beside
		// the terminal frame, so the view's availability never resizes it.
		expect(terminalFrame.previousElementSibling).toBeNull();
		expect(screen.queryByRole("radiogroup")).toBeNull();
		mounted.rerender(view(agent, true));
		expect(terminalFrame.previousElementSibling).toBeNull();
		expect(mocks.mounted).toHaveBeenCalledTimes(1);
	});

	it("opens on the remembered view after a remount and an app restart", async () => {
		showConversation();
		const restored = normalizePersistedState(
			JSON.parse(JSON.stringify(persistedSlice(useStore.getState()))),
		);
		expect(restored.agents[0]?.nativeView).toBe("conversation");
		// A fresh store hydrated from disk: only the remembered choice carries.
		act(() =>
			useStore.setState({
				agents: [{ ...agent, nativeView: restored.agents[0]?.nativeView }],
			}),
		);
		render(view());
		await screen.findByText("First answer");
		expect(nativePrompt()).toBeNull();
	});

	it("shows a refusal's carried message instead of its raw token", async () => {
		mocks.send.mockRejectedValueOnce({
			code: "hmux_capability_missing",
			message: "This terminal cannot accept a prompt from the app.",
		});
		render(view());
		showConversation();
		await screen.findByText("First answer");
		fireEvent.change(composer(), { target: { value: "Hello" } });
		fireEvent.click(send());
		const alert = await screen.findByRole("alert");
		expect(alert.textContent).toContain(
			"This terminal cannot accept a prompt from the app.",
		);
		expect(alert.textContent).toContain("hmux_capability_missing");
		expect(composer().value).toBe("Hello");
	});

	it("offers the pane's model and effort in the composer, run where the pane owns them", async () => {
		const run = vi.fn(async () => {});
		const launchSelection: AgentLaunchSelectionSurface = {
			presentation: {
				loaded: true,
				hydrationError: false,
				model: "gpt-fixture",
				effort: "medium",
				permissionMode: "default",
				switching: false,
				error: null,
				observedModel: null,
				catalog: { offered: true, status: "idle" },
				modelOptions: [{ value: "gpt-fixture", label: "GPT Fixture" }],
				effortOptions: [
					{ value: "medium", label: "Medium" },
					{ value: "high", label: "High" },
				],
				permissionOptions: [{ value: "default", label: "Default" }],
			},
			run,
		};
		const pill = (key: string) =>
			screen.queryByRole("combobox", { name: t(key) });
		const mounted = render(view(agent, false, "agent:agent-one", launchSelection));
		// Over the terminal the toolbar has them; this view adds none.
		expect(pill("agents.chat.effortLabel")).toBeNull();
		showConversation();
		await screen.findByText("First answer");
		const effort = pill("agents.chat.effortLabel") as HTMLElement;
		expect(effort.closest("form")).toBe(composer().closest("form"));
		expect(effort.textContent).toContain("Medium");
		expect(pill("agents.chat.modelLabel")?.textContent).toContain("GPT Fixture");
		openSelect(effort);
		fireEvent.click(screen.getByRole("option", { name: "High" }));
		expect(run).toHaveBeenCalledWith({
			kind: "select",
			field: "effort",
			value: "high",
		});
		// The Agent's own pending account switch locks them, as in the toolbar.
		act(() =>
			useStore.setState({
				agents: [
					{
						...agent,
						nativeView: "conversation",
						pendingCredentialSwitch: {
							requestId: "switch-1",
						} as Agent["pendingCredentialSwitch"],
					},
				],
			}),
		);
		mounted.rerender(
			view(
				useStore.getState().agents[0] as Agent,
				false,
				"agent:agent-one",
				launchSelection,
			),
		);
		expect(
			(pill("agents.chat.effortLabel") as HTMLButtonElement).disabled,
		).toBe(true);
	});

	it("shows the Conversation only for a live local terminal of this generation, in Basic too", async () => {
		act(() => useStore.getState().setUiPrefs({ interfaceMode: "basic" }));
		showConversation();
		const mounted = render(view());
		await screen.findByText("First answer");
		mounted.rerender(view(agent, true));
		expect(nativePrompt()).toBeTruthy();
		mounted.rerender(view());
		runtime("waiting", "1", "epoch-replacement");
		expect(nativePrompt()).toBeTruthy();
		runtime("waiting", "1");
		await screen.findByText("First answer");
		expect(nativePrompt()).toBeNull();
		expect(mocks.send).not.toHaveBeenCalled();
	});
});
