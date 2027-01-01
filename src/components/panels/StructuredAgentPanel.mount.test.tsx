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
import type { ComponentProps, ReactNode } from "react";
import type { AgentConversationTarget } from "@/components/agents/AgentConversationControls";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentKey } from "@/lib/work/conversationList";
import { providerDefaultRemoteLoginCmd } from "@/lib/agents/providers";
import type { BackendSignInActions } from "@/components/agents/useBackendSignIn";
import type { AgentPanelDockProps } from "@/components/panels/agentPanelContract";
import { StructuredAgentPanel as StructuredAgentPanelImpl } from "@/components/panels/StructuredAgentPanel";
import type { AgentCredentialTransitionResult } from "@/lib/agents/agentCredentialTransition";
import type {
	AgentLaunchSelectionPresentationV1,
	AgentLaunchSelectionSurface,
} from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import { dispatchCliPaneActionRequest } from "@/lib/cli/cliPaneActions";
import { t } from "@/lib/i18n";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { publishConversationTitle } from "@/lib/agents/chat/conversationPresentationState";
import {
	invokePaneAction,
	paneActionSnapshot,
} from "@/lib/workspace/pane/paneActionRegistry";
import type { StructuredAgentPaneSurface } from "@/lib/agents/chat/structuredAgentPaneSurface";
import { AccountSwitchFailure } from "@/lib/agents/accountSwitchFailure";
import type { BackendSignInState } from "@/lib/agents/backendSignIn";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { executeAgentSessionLaunchSelectionStep } from "@/lib/workspace/window/agentSessionWindowLaunchSelection";
import { setAgentSessionSourceOpen } from "@/lib/workspace/window/agentSessionWindowSource";
import { qaChatSessionView } from "@/qa/chatSessionViewFixture";
import { workspacePerformance } from "@/lib/workspace/performance/workspacePerformance";
import { NO_PREVIOUS_BACKEND, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { codexLogin } from "@/test/loginUsageFixture";
import type { Project, SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	chatHook: vi.fn(),
	chatProps: undefined as Record<string, unknown> | undefined,
	historyProps: undefined as Record<string, unknown> | undefined,
	accountProps: undefined as Record<string, unknown> | undefined,
	profileProps: undefined as Record<string, unknown> | undefined,
	moveProps: undefined as Record<string, unknown> | undefined,
	project: undefined as Project | undefined,
	accounts: [] as Array<{
		id: string;
		provider: "codex" | "claude" | "antigravity";
		name: string;
		dir: string;
	}>,
	listConversations: vi.fn(),
	sshListConversations: vi.fn(),
	setAgentActivity: vi.fn(),
	automaticPaneTitle: vi.fn(),
	usageRecent: vi.fn(),
	autoSwitch: true,
	launchFreshConversation: vi.fn(async () => ({})),
	tell: vi.fn<typeof import("@/lib/work/writeFirst").writeFirst>(),
	openAgentSessionWindow: vi.fn(async () => {}),
	followApprovedPlan: vi.fn(),
	resumeRuntimeRepair: vi.fn(async () => {}),
	reveal: vi.fn(),
	openRow: vi.fn(),
	openCommand: vi.fn(),
	noteProviderSignedIn: vi.fn(),
	openProviderSignIn: vi.fn(() => true),
	openTerminal: vi.fn(async () => {}),
	runSignIn: vi.fn(),
	sshHosts: [] as SshHostConfig[],
	/** The surface the pane publishes for its large window. */
	published: undefined as
		| undefined
		| { paneId: string; surface: StructuredAgentPaneSurface },
}));

vi.mock(
	import("@/lib/workspace/window/agentSessionWindowChatPane"),
	async (importOriginal) => ({
	...(await importOriginal()),
	publishAgentSessionChatPane: (
		paneId: string,
		surface: StructuredAgentPaneSurface,
	) => {
		mocks.published = { paneId, surface };
		return {
			update: (next: StructuredAgentPaneSurface) => {
				mocks.published = { paneId, surface: next };
			},
			dispose: () => {
				mocks.published = undefined;
			},
		};
	},
	}),
);

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock(import("@/lib/workspace/window/windows"), async (importOriginal) => ({
	...(await importOriginal()),
	openAgentSessionWindow: mocks.openAgentSessionWindow,
}));
vi.mock(
	"@/components/agents/chat/useApprovedPlanPermissionSelection",
	() => ({ useApprovedPlanPermissionSelection: mocks.followApprovedPlan }),
);

vi.mock("@/components/agents/chat/useAgentChatSession", () => ({
	useAgentChatSession: mocks.chatHook,
}));
vi.mock("@/lib/agents/nextUpNavigation", async (original) => ({
	...(await original<object>()),
	revealAgent: mocks.reveal,
}));
vi.mock("@/lib/work/openWorkRow", () => ({ openWorkRow: mocks.openRow }));
vi.mock("@/lib/agents/agentCredentialTransition", () => ({
	requestAgentCredentialTransition: vi.fn(),
}));
vi.mock("@/lib/agents/agentRuntimeTransitionAction", () => ({
	recoverStructuredAgentRuntimeProjection: vi.fn(),
	resumeAgentRuntimeRepair: mocks.resumeRuntimeRepair,
	refreshAgentRuntimeRepair: vi.fn(async () => {}),
}));
vi.mock("@/components/panels/useAgentPanelState", () => ({
	useStructuredAgentPanelState: (agent: { worktreePath: string }) => ({
		agentCwd: agent.worktreePath,
		project: mocks.project,
		accounts: mocks.accounts,
		sshHosts: mocks.sshHosts,
		setAgentActivity: mocks.setAgentActivity,
		getActiveSpaceId: () => "desktop-1",
	}),
}));
vi.mock("@/lib/ipc", () => ({
	hostToOpts: vi.fn(),
	listConversations: mocks.listConversations,
	sshListConversations: mocks.sshListConversations,
	usageRecent: mocks.usageRecent,
}));
vi.mock("@/lib/work/writeFirst", () => ({ writeFirst: mocks.tell }));
vi.mock("@/lib/agents/providerMove", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/providerMove")>()),
	backendMovesAgent: async () => true,
}));
vi.mock("@/lib/ipc/providerCatalog", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/providerCatalog")>()),
	readProviderCatalog: async () => ({
		models: ["Claude Opus 5.5", "Gemini 4 Neon"].map((displayName) => ({
			value: displayName.toLowerCase().split(" ").join("-"),
			displayName,
			supportsEffort: true,
			supportedEffortLevels: ["high"],
		})),
	}),
}));
vi.mock("@/lib/sessions/managed/managedConversationLaunch", () => ({
	launchManagedConversationTargetInSibling: mocks.launchFreshConversation,
	managedConversationLaunchFailureMessage: (error: unknown) => String(error),
}));
/** The remote backend's registry; every other read goes as it would. */
const registry = vi.hoisted(() => ({ get: vi.fn() }));
vi.mock("@/lib/ipc/dureAccountRecovery", async (importOriginal) => {
	const real =
		await importOriginal<typeof import("@/lib/ipc/dureAccountRecovery")>();
	return {
		...real,
		createAccountRecoveryClient: (
			...args: Parameters<typeof real.createAccountRecoveryClient>
		) => ({
			...real.createAccountRecoveryClient(...args),
			...(["build-box", "sign-in-box"].includes(args[0] ?? "")
				? { get: registry.get }
				: {}),
		}),
	};
});
vi.mock("@/lib/workspace/dock/openCommandTerminal", () => ({
	openCommandTerminalOn: mocks.openCommand,
}));
vi.mock(import("@/lib/workspace/dock/terminalOpen"), async (importOriginal) => ({
	...(await importOriginal()),
	openTerminal: mocks.openTerminal,
}));
vi.mock("@/components/workspace/WorkspaceRuntimeContext", () => ({
	useWorkspaceRuntimeDesktopId: () => "desktop-1",
	useWorkspaceRuntimeActive: () => true,
}));
vi.mock("@/components/agents/useAgentPaneAttentionAck", () => ({
	useAgentPaneAttentionAck: vi.fn(),
}));
vi.mock("@/components/panels/AgentPanelToolbarFrame", () => ({
	AgentPanelToolbarFrame: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("@/components/agents/AgentConversationHistoryControl", () => ({
	AgentConversationHistoryControl: (props: Record<string, unknown>) => {
		mocks.historyProps = props;
		return <div data-testid="conversation-history" />;
	},
}));
vi.mock("@/components/agents/chat/StructuredAgentChatSurface", () => ({
	StructuredAgentChatSurface: (props: Record<string, unknown>) => {
		mocks.chatProps = props;
		return <div data-testid="structured-chat" />;
	},
}));
vi.mock("@/components/agents/AccountsDialog", () => ({
	AccountsDialog: () => null,
}));
vi.mock("@/components/agents/AgentStatusCard", () => ({
	AgentStatusCard: ({
		view,
		message,
		children,
	}: {
		view: string;
		message: (usual: ReactNode) => ReactNode;
		children?: ReactNode;
	}) => (
		<div data-testid="agent-status-card" data-view={view}>
			{message(<span data-testid="usual-line" />)}
			{children}
		</div>
	),
}));
vi.mock(import("@/lib/agents/backendSignIn"), async (importOriginal) => ({
	...(await importOriginal()),
	runBackendSignIn: mocks.runSignIn,
}));
vi.mock("@/lib/agents/providerSignIn", () => ({
	openProviderSignIn: mocks.openProviderSignIn,
	noteProviderSignedIn: mocks.noteProviderSignedIn,
}));
vi.mock("@/components/agents/AgentCredentialSwitcher", () => ({
	AgentCredentialSwitcher: (props: Record<string, unknown>) => {
		mocks.accountProps = props;
		return null;
	},
}));
vi.mock("@/components/agents/AgentProjectMove", () => ({
  AgentProjectMove: (props: Record<string, unknown>) => {
    mocks.moveProps = props;
    return <div data-testid="project-move" />;
  },
}));
vi.mock("@/components/agents/AgentRuntimeProfileSwitch", () => ({
	AgentRuntimeProfileSwitch: (props: Record<string, unknown>) => {
		mocks.profileProps = props;
		return null;
	},
}));
vi.mock("@/components/panels/AgentPanelWindowActions", () => ({
	AgentPanelWindowActions: () => null,
}));
vi.mock("@/components/plugins/AgentPluginClaimStatus", () => ({
	AgentPluginClaimStatus: () => null,
}));
vi.mock("@/lib/workspace/pane/paneTitleOverrideStore", () => ({
	applyAutomaticPaneTitle: mocks.automaticPaneTitle,
}));
vi.mock("@/lib/workspace/performance/workspacePerformance", () => ({
	workspacePerformance: {
		beginPaneOpen: vi.fn(),
		cancelPaneOpen: vi.fn(),
		markPaneReady: vi.fn(),
	},
}));

const profile: AgentStructuredInteractionProfileV1 = {
	schemaVersion: 1,
	kind: "structured_protocol",
	backendProfileId: "local",
	interactionSessionId: "interaction-1",
};

const agent = agentFixture({
	id: "agent-1",
	projectId: "project-1",
	worktreePath: "/repo",
	runtimeBinding: undefined,
	interactionProfile: profile,
	conversationId: "conversation-1",
});

const launchSelection: AgentRuntimeLaunchSelectionView = {
	ownerKey: "fixture-runtime",
	loaded: true,
	hydrationError: false,
	model: "gpt-5.6-sol",
	effort: "high",
	permissionMode: "default",
	switching: false,
	error: null,
	switchSelection: vi.fn<AgentRuntimeLaunchSelectionView["switchSelection"]>(
		async () => ({ outcome: "applied" }),
	),
	retryHydration: vi.fn(),
	dismissError: vi.fn(),
};

const panelProps = {
	api: {
		id: "agent:agent-1",
		isVisible: true,
		title: "Agent",
	},
	containerApi: {},
	params: {},
} as unknown as AgentPanelDockProps;

const historyActionLease = {
	busy: false,
	async run(_target: AgentConversationTarget, action: () => Promise<void>) {
		await action();
		return true;
	},
};

function StructuredAgentPanel(
	props: Omit<
		ComponentProps<typeof StructuredAgentPanelImpl>,
		"historyActionLease"
	>,
) {
	return (
		<StructuredAgentPanelImpl
			{...props}
			historyActionLease={historyActionLease}
		/>
	);
}

function busyCallback(props: Record<string, unknown> | undefined, name: string) {
  const callback = props?.[name];
  expect(callback).toBeTypeOf("function");
  return callback as (busy: boolean) => void;
}

const largeWindow = {
	action: "launch_selection",
	panelId: "agent:agent-1",
	replyWindowLabel: "win-large",
} as const;

/** The launch pills the pane publishes now, as its large window reads them. */
async function publishedPills(): Promise<AgentLaunchSelectionPresentationV1 | null> {
	const read = await executeAgentSessionLaunchSelectionStep({
		...largeWindow,
		step: "watch",
	});
	await executeAgentSessionLaunchSelectionStep({ ...largeWindow, step: "unwatch" });
	if (read.kind !== "launch_selection_watched") throw new Error(read.kind);
	return read.presentation;
}

describe("StructuredAgentPanel mount", () => {
	beforeEach(() => {
		mocks.chatProps = undefined;
		mocks.historyProps = undefined;
		mocks.accountProps = undefined;
		mocks.profileProps = undefined;
		mocks.moveProps = undefined;
		mocks.project = {
			id: "project-1",
			name: "Project",
			path: "/repo",
			kind: "local",
			isRepo: true,
		};
		useStore.setState({ projects: [mocks.project], sshHosts: [] });
		mocks.accounts = [];
		mocks.listConversations.mockReset().mockResolvedValue([]);
		mocks.sshListConversations.mockReset().mockResolvedValue([]);
		mocks.chatHook.mockReset().mockReturnValue({
			phase: "ready",
			reconnecting: false,
			sending: false,
			interrupting: false,
			answeringRequestId: undefined,
			activeTurn: undefined,
		});
		mocks.setAgentActivity.mockReset();
		mocks.automaticPaneTitle.mockReset();
	});

	afterEach(cleanup);

	it("reports a chat that couldn't connect yet as connecting while the backend starts (#4418)", () => {
		const tell = (start: "starting" | "failed" | null) =>
			act(() => usePreviousBackendStore.setState({ shown: { ...NO_PREVIOUS_BACKEND, start } }));
		mocks.chatHook.mockReturnValue({ phase: "error", reconnecting: true, sending: false, interrupting: false });
		tell("starting");
		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		expect(mocks.setAgentActivity).toHaveBeenLastCalledWith(agent.id, "connecting");
		tell("failed");
		expect(mocks.setAgentActivity).toHaveBeenLastCalledWith(agent.id, "waiting");
		tell(null);
	});

	it("connects runtime invalidation and the shared conversation history control", () => {
		const onRuntimeInvalidated = vi.fn();

		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={onRuntimeInvalidated}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);

		expect(screen.getByTestId("structured-chat")).toBeTruthy();
		expect(screen.getByTestId("conversation-history")).toBeTruthy();
		expect(mocks.chatHook).toHaveBeenCalledWith(
			agent.id,
			profile,
			expect.any(Function),
		);
		// The session's invalidation reaches the pane's handler, and the pane
		// reads its runtime's parked change again.
		const generation = {
			routeAuthority: testDureBackendRouteAuthority("local", "backend-1"),
			bindingRevision: 1,
			runtimeGeneration: "runtime-1",
			providerEpoch: "epoch-1",
		};
		const calls = mocks.chatHook.mock.calls;
		calls[calls.length - 1]?.[2]?.(generation);
		expect(onRuntimeInvalidated).toHaveBeenCalledWith(generation);
		expect(mocks.historyProps).toMatchObject({
			activeConversationId: "conversation-1",
			activity: "waiting",
			agent,
			binding: undefined,
			paneDesktopId: "desktop-1",
			panelId: "agent:agent-1",
			projectKind: "local",
		});
		expect(mocks.chatProps?.attachmentTarget).toEqual({
			kind: "this_computer",
		});
	});

	it("shows the status card instead of the chat view while crowded and keeps owning the session", () => {
		vi.mocked(workspacePerformance.beginPaneOpen).mockClear();
		const onRuntimeInvalidated = vi.fn();
		const props = {
			agent,
			profile,
			panelProps,
			launchSelection,
			onRuntimeInvalidated,
			switchCredential: vi.fn(),
			switchToNativeTerminal: vi.fn(),
		};
		const view = render(<StructuredAgentPanel {...props} statusCard />);

		expect(
			screen.getByTestId("agent-status-card").getAttribute("data-view"),
		).toBe("conversation");
		expect(screen.queryByTestId("structured-chat")).toBeNull();
		// The pane menu's history entry still has its control, inside the card.
		expect(
			within(screen.getByTestId("agent-status-card")).getByTestId(
				"conversation-history",
			),
		).toBeTruthy();
		// The pane stays the conversation's owner and its activity producer.
		expect(mocks.chatHook).toHaveBeenCalledWith(
			agent.id,
			profile,
			expect.any(Function),
		);
		expect(mocks.setAgentActivity).toHaveBeenCalledWith(agent.id, "waiting");
		expect(workspacePerformance.beginPaneOpen).not.toHaveBeenCalled();

		mocks.chatHook.mockClear();
		view.rerender(<StructuredAgentPanel {...props} statusCard={false} />);
		expect(screen.queryByTestId("agent-status-card")).toBeNull();
		expect(screen.getByTestId("structured-chat")).toBeTruthy();
		expect(mocks.chatHook).toHaveBeenCalledWith(
			agent.id,
			profile,
			expect.any(Function),
		);
		expect(workspacePerformance.beginPaneOpen).toHaveBeenCalledOnce();
	});

	it("says on its card that the session is gone, and resumes it from there", async () => {
		const resumeProvider = vi.fn(async () => {});
		const exited = qaChatSessionView({
			identity: {
				agentId: agent.id,
				backendProfileId: "local",
				interactionSessionId: "interaction-1",
			},
			rows: [
				{
					cursor: { epoch: "qa-timeline", sequence: 1 },
					item: {
						itemId: "exit-1",
						turnId: null,
						clientMessageId: null,
						providerMessageId: null,
						createdAtMs: 1,
						body: { type: "lifecycle", state: "session_exited", detail: null },
					},
				},
			],
		});
		mocks.chatHook.mockReturnValue({ ...exited, resumeProvider });
		const props = {
			agent,
			profile,
			panelProps,
			launchSelection,
			onRuntimeInvalidated: vi.fn(),
			switchCredential: vi.fn(),
			switchToNativeTerminal: vi.fn(),
			statusCard: true,
		};
		const view = render(<StructuredAgentPanel {...props} />);
		const card = within(screen.getByTestId("agent-status-card"));
		expect(card.getByRole("status").textContent).toContain(
			t("sessions.recovery.ended"),
		);
		expect(card.queryByTestId("usual-line")).toBeNull();
		const resume = () =>
			card.getByRole("button", {
				name: t("agents.chat.resumeSession"),
			}) as HTMLButtonElement;
		await act(async () => resume().click());
		expect(resumeProvider).toHaveBeenCalledOnce();

		// The pane is replacing the runtime itself.
		view.rerender(
			<StructuredAgentPanel
				{...props}
				launchSelection={{ ...launchSelection, switching: true }}
			/>,
		);
		expect(resume().disabled).toBe(true);

		mocks.chatHook.mockReturnValue(qaChatSessionView({
			identity: exited.draftIdentity,
			rows: [],
		}));
		view.rerender(<StructuredAgentPanel {...props} />);
		expect(card.queryByRole("status")).toBeNull();
		expect(card.getByTestId("usual-line")).toBeTruthy();
	});

	it("hands its conversation to the large window while staying the session's owner", () => {
		const onRuntimeInvalidated = vi.fn();
		const source = {
			windowLabel: "main",
			paneOwnerId: "desktop-1:agent:agent-1",
		};
		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={onRuntimeInvalidated}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		expect(screen.getByTestId("structured-chat")).toBeTruthy();

		try {
			act(() => setAgentSessionSourceOpen(agent.id, source, true));

			expect(screen.queryByTestId("structured-chat")).toBeNull();
			fireEvent.click(
				screen.getByRole("button", {
					name: t("terminal.largeView.bringToFront"),
				}),
			);
			expect(mocks.openAgentSessionWindow).toHaveBeenCalledWith(
				agent.id,
				undefined,
				source.paneOwnerId,
			);
			// The pane keeps the session, its toolbar and the launch selection's
			// follow-ups; only the conversation's presentation moved.
			expect(mocks.chatHook).toHaveBeenLastCalledWith(
				agent.id,
				profile,
				expect.any(Function),
			);
			expect(mocks.followApprovedPlan).toHaveBeenLastCalledWith(
				expect.objectContaining({ phase: "ready" }),
				launchSelection,
			);
			expect(screen.getByTestId("conversation-history")).toBeTruthy();
		} finally {
			act(() => setAgentSessionSourceOpen(agent.id, source, false));
		}

		expect(screen.getByTestId("structured-chat")).toBeTruthy();
	});

	it("owns the launch pills and publishes them, also while its large window presents the conversation (#2718)", async () => {
		mocks.chatHook.mockReturnValue(
			qaChatSessionView({
				identity: {
					agentId: agent.id,
					backendProfileId: "local",
					interactionSessionId: "interaction-1",
				},
				rows: [],
			}),
		);
		const source = {
			windowLabel: "main",
			paneOwnerId: "desktop-1:agent:agent-1",
		};
		const switchSelection = vi.fn<
			AgentRuntimeLaunchSelectionView["switchSelection"]
		>(async () => ({ outcome: "applied" }));
		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={{ ...launchSelection, switchSelection }}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		const pills = mocks.chatProps?.launchSelection as
			| AgentLaunchSelectionSurface
			| undefined;
		expect(pills?.presentation.model).toBe("gpt-5.6-sol");
		expect(mocks.chatProps?.replacing).toBe(false);

		try {
			expect(await publishedPills()).toMatchObject({
				model: "gpt-5.6-sol",
				effort: "high",
			});
			act(() => setAgentSessionSourceOpen(agent.id, source, true));
			expect(screen.queryByTestId("structured-chat")).toBeNull();
			// The composer is gone, and the pills are still the pane's to give.
			expect(await publishedPills()).toMatchObject({
				model: "gpt-5.6-sol",
				effort: "high",
			});
			await act(() =>
				executeAgentSessionLaunchSelectionStep({
					...largeWindow,
					step: "run",
					command: {
						kind: "select",
						field: "permissionMode",
						value: "skip_permissions",
					},
				}),
			);
			expect(switchSelection).toHaveBeenCalledOnce();
		} finally {
			act(() => setAgentSessionSourceOpen(agent.id, source, false));
		}
	});

	it("holds the picks it publishes while its composer sends, its draft moves or it switches (#2718)", async () => {
		mocks.chatHook.mockReturnValue(
			qaChatSessionView({
				identity: {
					agentId: agent.id,
					backendProfileId: "local",
					interactionSessionId: "interaction-1",
				},
				rows: [],
			}),
		);
		const pane = (selection: AgentRuntimeLaunchSelectionView) => (
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={selection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>
		);
		const view = render(pane(launchSelection));
		const moves = useStore.getState().chatDraftMoves;
		const busy = async () => (await publishedPills())?.busy;
		try {
			expect(await busy()).toBeUndefined();
			// A Claude Chat takes no pick from its next turn: its composer's
			// send on its way, such as files uploading, holds them all.
			const report = mocks.chatProps?.onSubmittingChange as (
				submitting: boolean,
			) => void;
			act(() => report(true));
			expect(await busy()).toBe(true);
			act(() => report(false));
			expect(await busy()).toBeUndefined();
			// A move of the draft to another window holds them too.
			act(() =>
				useStore.setState({
					chatDraftMoves: {
						...moves,
						[agent.id]: { role: "source" } as unknown as (typeof moves)[string],
					},
				}),
			);
			expect(await busy()).toBe(true);
			act(() => useStore.setState({ chatDraftMoves: moves }));
			expect(await busy()).toBeUndefined();
			// So does a switch of its own.
			view.rerender(pane({ ...launchSelection, switching: true }));
			expect(await busy()).toBe(true);
		} finally {
			act(() => useStore.setState({ chatDraftMoves: moves }));
		}
	});

	it("keeps its conversation while a large window presents another pane", () => {
		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		const otherPane = {
			windowLabel: "main",
			paneOwnerId: "desktop-2:agent:agent-1",
		};
		try {
			act(() => setAgentSessionSourceOpen(agent.id, otherPane, true));
			expect(screen.getByTestId("structured-chat")).toBeTruthy();
		} finally {
			act(() => setAgentSessionSourceOpen(agent.id, otherPane, false));
		}
	});

	it("publishes its own state and actions for the Agent's large window", () => {
		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);

		expect(mocks.published?.paneId).toBe("agent:agent-1");
		expect(mocks.published?.surface.presentation).toMatchObject({
			schemaVersion: 1,
			inputLocked: false,
			accountMovesLocked: false,
			runtimeSwitchLocked: false,
			newConversation: true,
			conversationFailure: null,
		});
	});

	it("opens only the holder the Chat pane still names when its large window asks", async () => {
		const holder = agentFixture({ id: "agent-2", displayName: "Release notes" });
		const wake = {
			operationId: "wake-1", routeAuthority: testDureBackendRouteAuthority("local", "backend-1"),
			conversationHolderSessionId: holder.sessionId,
			conversationHolder: { agentId: holder.id, name: "backend-name" },
		};
		const before = useStore.getState().agents;
		useStore.setState({ agents: [agent, holder], agentRuntimeRepair: { [agent.id]: wake } });
		try {
			render(
				<StructuredAgentPanel
					agent={agent}
					profile={profile}
					panelProps={panelProps}
					launchSelection={launchSelection}
					onRuntimeInvalidated={vi.fn()}
					switchCredential={vi.fn()}
					switchToNativeTerminal={vi.fn()}
				/>,
			);
			const open = () => mocks.published!.surface.run({ kind: "open_conversation_holder", holderId: holder.id });
			expect(mocks.published?.surface.presentation.runtimeRepair?.conversationHolder?.name).toBe(holder.displayName);
			await open();
			expect(mocks.reveal).toHaveBeenCalledExactlyOnceWith(holder.id);
			const remote = { ...holder, interactionProfile: { ...profile, backendProfileId: "remote" } };
			act(() => useStore.setState({ agents: [agent, remote, holder] }));
			await open();
			expect(mocks.openRow).toHaveBeenCalledWith({ key: agentKey("local", holder.id) });
			await expect(mocks.published!.surface.run({
				kind: "remove_superseded_agent", holderId: holder.id,
			})).rejects.toMatchObject({ code: "client_chat_pane_action_unavailable" });
			act(() => useStore.setState({ agentRuntimeRepair: {} }));
			await expect(open()).rejects.toMatchObject({ code: "client_chat_pane_action_unavailable" });
			expect(mocks.reveal).toHaveBeenCalledOnce();
		} finally {
			act(() => useStore.setState({ agents: before, agentRuntimeRepair: {} }));
		}
	});

	it("publishes a runtime change that did not start the session, and resumes it for its large window", async () => {
		const repair = {
			operationId: "switch-1",
			failureKind: "credential_unavailable" as const,
			providerCode: "codex_app_server_credential_unavailable",
			routeAuthority: testDureBackendRouteAuthority("local", "backend-1"),
			change: "account" as const,
		};
		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		const run = (command: Parameters<StructuredAgentPaneSurface["run"]>[0]) =>
			mocks.published!.surface.run(command);
		expect(mocks.published?.surface.presentation.runtimeRepair).toBeNull();
		await expect(run({ kind: "resume_runtime_repair" })).rejects.toMatchObject({
			code: "client_chat_pane_action_unavailable",
		});

		try {
			act(() =>
				useStore.setState({ agentRuntimeRepair: { [agent.id]: repair } }),
			);
			expect(mocks.published?.surface.presentation.runtimeRepair).toMatchObject({
				change: "account",
				cause: "sign_in",
				steps: ["resume"],
				resuming: false,
				resumeFailed: false,
			});
			await act(async () => {
				await run({ kind: "resume_runtime_repair" });
			});
			expect(mocks.resumeRuntimeRepair).toHaveBeenCalledWith(agent.id, repair);

			// The session's own sign-in failed: Resume would fail the same way.
			act(() =>
				useStore.setState({
					agentRuntimeRepair: {
						[agent.id]: { ...repair, operationId: "repair-2", change: "restart" },
					},
				}),
			);
			expect(mocks.published?.surface.presentation.runtimeRepair?.steps).toEqual([
				"sign_in",
				"choose_account",
			]);
			await expect(run({ kind: "resume_runtime_repair" })).rejects.toMatchObject({
				code: "client_chat_pane_action_unavailable",
			});

			// Only a sign-in that worked is noted for its login.
			await act(async () => void (await run({ kind: "sign_in" })));
			const { onExit } = mocks.openCommand.mock.lastCall![1];
			onExit({ exitCode: 1 });
			expect(mocks.noteProviderSignedIn).not.toHaveBeenCalled();
			onExit({ exitCode: 0 });
			expect(mocks.noteProviderSignedIn).toHaveBeenCalledOnce();
		} finally {
			act(() => useStore.setState({ agentRuntimeRepair: {} }));
		}
	});

	it("runs a large window's View switch on its own handler, refusal intact", async () => {
		const switchToNativeTerminal = vi.fn(async () => {
			throw new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError(
					"agent_runtime_source_busy",
					"source busy",
					{ kind: "operation", disposition: "retry_same" },
				),
				4,
			);
		});
		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={switchToNativeTerminal}
			/>,
		);

		let outcome: unknown;
		await act(async () => {
			outcome = await mocks.published?.surface.run({
				kind: "switch_to_terminal",
				sourceStopPolicy: "preserve",
			});
		});

		expect(switchToNativeTerminal).toHaveBeenCalledWith(
			agent.id,
			"preserve",
			undefined,
		);
		expect(outcome).toMatchObject({
			kind: "runtime_transition_refused",
			refusal: {
				code: "agent_runtime_source_busy",
				sourceActive: { expectedSourceRevision: 4 },
			},
		});
		expect(mocks.published?.surface.presentation.runtimeSwitchBusy).toBe(false);
	});

	it("runs only the commands it offers, and reports a failed new conversation", async () => {
		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		const run = (command: Parameters<StructuredAgentPaneSurface["run"]>[0]) =>
			mocks.published!.surface.run(command);

		// No usage-limit failure is on screen, so there is nothing to recover.
		await expect(run({ kind: "recovery_switch_account" })).rejects.toMatchObject(
			{ code: "client_chat_pane_action_unavailable", submitted: false },
		);

		mocks.launchFreshConversation.mockClear();
		await act(async () => {
			await run({ kind: "new_conversation" });
		});
		expect(mocks.launchFreshConversation).toHaveBeenCalledWith({
			sourceAgentId: agent.id,
			desktopId: "desktop-1",
			referencePanelId: "agent:agent-1",
			target: { kind: "fresh" },
		});

		mocks.launchFreshConversation.mockRejectedValueOnce(new Error("no sibling"));
		await expect(run({ kind: "new_conversation" })).rejects.toThrow(
			"no sibling",
		);
	});

	it("goes on with a model that has room from the agent's own Chat, as Work's card does (#4621)", async () => {
		const at = Date.now();
		const window = (group: string, usedPercent: number) => ({
			group,
			window: "5h",
			usedPercent,
			resetsAtMs: at + 3_600_000,
			capturedAtMs: at,
		});
		mocks.accounts = [
			{ id: "acc-agy", provider: "antigravity", name: "Team", dir: "/accounts/antigravity-team" },
		];
		useStore.setState({ accounts: mocks.accounts as never });
		mocks.usageRecent.mockResolvedValue({
			antigravityLogins: [
				{
					credentialId: "acc-agy",
					usage: {
						capturedAtMs: at,
						source: "check",
						fiveHour: null,
						weekly: null,
						modelWeekly: [],
						quotaGroups: [],
						groupWindows: [window("Claude and GPT models", 100), window("Gemini Models", 2)],
					},
				},
			],
		});
		mocks.chatHook.mockReturnValue({
			...mocks.chatHook(),
			page: {
				...chatComposerSessionFixture("antigravity").page,
				latestFailure: { itemId: "failed-agy", createdAtMs: at, reason: "usage_limit", userInput: "Review" },
			},
		});
		mocks.tell.mockReset().mockResolvedValue({ taken: true });
		const switchSelection = vi.fn<AgentRuntimeLaunchSelectionView["switchSelection"]>(
			async () => ({ outcome: "applied" }),
		);
		const grouped = { ...agent, provider: "antigravity" as const, credentialId: "acc-agy" };
		const pane = (switching: boolean) => (
			<StructuredAgentPanel
				agent={grouped}
				profile={profile}
				panelProps={panelProps}
				launchSelection={{ ...launchSelection, model: "claude-opus-5.5", switching, switchSelection }}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>
		);
		const { rerender } = render(pane(false));
		const offered = () => mocks.published?.surface.presentation.recovery?.goOnWithModel;
		await waitFor(() => expect(offered()).toEqual({ name: "Gemini 4 Neon", moving: false }));
		// While the agent's runtime changes the press waits, and a second does nothing.
		rerender(pane(true));
		expect(offered()).toEqual({ name: "Gemini 4 Neon", moving: true });
		await expect(
			mocks.published!.surface.run({ kind: "recovery_go_on_with_model" }),
		).rejects.toMatchObject({ code: "client_chat_pane_action_unavailable" });
		rerender(pane(false));
		const recovery = mocks.chatProps?.recovery as { goOnWithModel?: { run(): void } };
		await act(async () => recovery.goOnWithModel?.run());
		expect(switchSelection).toHaveBeenCalledOnce();
		expect(mocks.tell).toHaveBeenCalledOnce();
		// It was told: Work's card and this Chat offer no second press.
		expect(offered()).toBeUndefined();
	});

	it("gives the composer's /clear the history menu's fresh sibling launch", async () => {
		mocks.launchFreshConversation.mockClear();
		const { rerender } = render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		const onNewConversation = mocks.chatProps?.onNewConversation;
		expect(onNewConversation).toBeTypeOf("function");
		(onNewConversation as () => void)();
		await vi.waitFor(() =>
			expect(mocks.launchFreshConversation).toHaveBeenCalledWith({
				sourceAgentId: agent.id,
				desktopId: "desktop-1",
				referencePanelId: "agent:agent-1",
				target: { kind: "fresh" },
			}),
		);

		mocks.project = { ...mocks.project!, kind: "ssh" };
		rerender(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		expect(mocks.chatProps?.onNewConversation).toBeUndefined();
	});

	describe("project moves", () => {
		let previousPrefs: ReturnType<typeof useStore.getState>["uiPrefs"];
		beforeEach(() => {
			previousPrefs = useStore.getState().uiPrefs;
			useStore.setState({
				uiPrefs: {
					...previousPrefs,
					hiddenToolbarControls: [],
				},
			});
		});
		afterEach(() => useStore.setState({ uiPrefs: previousPrefs }));

		it("shares the project move dialog and blocks other mutations while it applies", () => {
			render(
				<StructuredAgentPanel
					agent={agent}
					profile={profile}
					panelProps={panelProps}
					launchSelection={launchSelection}
					onRuntimeInvalidated={vi.fn()}
					switchCredential={vi.fn()}
					switchToNativeTerminal={vi.fn()}
				/>,
			);
			expect(screen.getByTestId("project-move")).toBeTruthy();
			// The Chat pane prepares its move in its own window.
			expect(mocks.moveProps).toMatchObject({
				port: { prepare: expect.any(Function) },
				disabled: false,
			});
			act(() => busyCallback(mocks.moveProps, "onBusyChange")(true));
			expect(mocks.chatProps?.disabled).toBe(true);
			expect(mocks.accountProps?.disabled).toBe(true);
			expect(mocks.profileProps?.disabled).toBe(true);
			expect(paneActionSnapshot("agent:agent-1")?.actions).not.toContain(
				"switch_runtime:terminal",
			);
			act(() => busyCallback(mocks.moveProps, "onBusyChange")(false));
			expect(mocks.chatProps?.disabled).toBe(false);
		});
		it("withholds pane interrupt when a turn appears while project move preparation is pending", async () => {
			const interrupt = vi.fn().mockResolvedValue(undefined);
			const props = {
				agent,
				profile,
				panelProps,
				launchSelection,
				onRuntimeInvalidated: vi.fn(),
				switchCredential: vi.fn(),
				switchToNativeTerminal: vi.fn(),
			};
			const view = render(<StructuredAgentPanel {...props} />);
			act(() => busyCallback(mocks.moveProps, "onBusyChange")(true));
			mocks.chatHook.mockReturnValue({
				phase: "ready",
				sending: false,
				interrupting: false,
				reconnecting: false,
				activeTurn: { turnId: "turn-from-another-client" },
				interrupt,
			});
			view.rerender(<StructuredAgentPanel {...props} />);
			expect(mocks.chatProps?.disabled).toBe(true);
			expect(paneActionSnapshot("agent:agent-1")?.actions).not.toContain(
				"interrupt",
			);
		});
		it("a replaced runtime's late completion cannot clear the new owner's move lock", () => {
			const props = {
				agent,
				profile,
				panelProps,
				launchSelection,
				onRuntimeInvalidated: vi.fn(),
				switchCredential: vi.fn(),
				switchToNativeTerminal: vi.fn(),
			};
			const view = render(<StructuredAgentPanel {...props} />);
			const oldBusy = busyCallback(mocks.moveProps, "onBusyChange");
			act(() => oldBusy(true));
			const nextProfile = { ...profile, interactionSessionId: "interaction-2" };
			view.rerender(
				<StructuredAgentPanel
					{...props}
					agent={{ ...agent, interactionProfile: nextProfile }}
					profile={nextProfile}
				/>,
			);
			expect(mocks.chatProps?.disabled).toBe(false);
			act(() => busyCallback(mocks.moveProps, "onBusyChange")(true));
			act(() => oldBusy(false));
			expect(mocks.chatProps?.disabled).toBe(true);
			expect(mocks.profileProps?.disabled).toBe(true);
		});
		it("profile switching locks project moves", async () => {
			let finish!: () => void;
			const switchToNativeTerminal = vi.fn(
				() =>
					new Promise<void>((resolve) => {
						finish = resolve;
					}),
			);
			render(
				<StructuredAgentPanel
					agent={agent}
					profile={profile}
					panelProps={panelProps}
					launchSelection={launchSelection}
					onRuntimeInvalidated={vi.fn()}
					switchCredential={vi.fn()}
					switchToNativeTerminal={switchToNativeTerminal}
				/>,
			);
			expect(mocks.moveProps?.disabled).toBe(false);
			const onSwitch = mocks.profileProps?.onSwitch as (
				policy: "preserve" | "discard",
			) => Promise<void>;
			let switching!: Promise<void>;
			act(() => {
				switching = onSwitch("preserve");
			});
			expect(switchToNativeTerminal).toHaveBeenCalledWith(
				agent.id,
				"preserve",
				undefined,
			);
			expect(mocks.moveProps?.disabled).toBe(true);
			await act(async () => {
				finish();
				await switching;
			});
			expect(mocks.moveProps?.disabled).toBe(false);
		});
		it.each([
			{ activeTurn: { turnId: "busy-turn" } },
			{ sending: true },
			{ interrupting: true },
			{ answeringRequestId: "request-1" },
		])("blocks moving a Chat session with a pending mutation: %j", (busy) => {
			mocks.chatHook.mockReturnValue({
				phase: "ready",
				sending: false,
				interrupting: false,
				...busy,
			});
			render(
				<StructuredAgentPanel
					agent={agent}
					profile={profile}
					panelProps={panelProps}
					launchSelection={launchSelection}
					onRuntimeInvalidated={vi.fn()}
					switchCredential={vi.fn()}
					switchToNativeTerminal={vi.fn()}
				/>,
			);
			expect(mocks.moveProps?.disabled).toBe(true);
		});
	});

	it("registers the chat pane's status and exact interrupt handler as named pane actions", async () => {
		const interrupt = vi.fn().mockResolvedValue(undefined);
		mocks.chatHook.mockReturnValue({
			phase: "ready",
			reconnecting: false,
			sending: false,
			interrupting: false,
			answeringRequestId: undefined,
			activeTurn: { turnId: "turn-1" },
			interrupt,
		});

		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);

		// `dure client pane state agent:agent-1` reads this snapshot; before the
		// registration it answered pane_not_found for a pane that is on screen.
		expect(paneActionSnapshot("agent:agent-1")).toEqual({
			paneId: "agent:agent-1",
			status: "turn_active",
			context:
				"agent=agent-1 pane=agent:agent-1 session=interaction-1 conversation=conversation-1",
			actions: ["interrupt", "switch_runtime:terminal"],
		});
		await expect(invokePaneAction("agent:agent-1", "interrupt")).resolves.toEqual(
			{ ok: true, paneId: "agent:agent-1", action: "interrupt" },
		);
		expect(interrupt).toHaveBeenCalledTimes(1);

		cleanup();
		expect(paneActionSnapshot("agent:agent-1")).toBeUndefined();
	});

	it("registers an idle chat pane with no actions", () => {
		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);

		expect(paneActionSnapshot("agent:agent-1")).toMatchObject({
			status: "idle",
			actions: ["switch_runtime:terminal"],
		});
	});

	it("uses the provider conversation title as the structured pane title", () => {
		const titledAgent = { ...agent, id: "agent-thread-title" };

		render(
			<StructuredAgentPanel
				agent={titledAgent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		act(() => {
			publishConversationTitle(titledAgent.id, "Review authentication flow");
		});

		expect(mocks.automaticPaneTitle).toHaveBeenLastCalledWith(
			panelProps.api,
			"Review authentication flow",
		);
	});

	it("keeps an explicit Agent display name ahead of a conversation title", () => {
		const titledAgent = {
			...agent,
			id: "agent-explicit-title",
			displayName: "fix-uiux",
		};

		render(
			<StructuredAgentPanel
				agent={titledAgent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		act(() => {
			publishConversationTitle(titledAgent.id, "Review authentication flow");
		});

		expect(mocks.automaticPaneTitle).toHaveBeenLastCalledWith(
			panelProps.api,
			"fix-uiux",
		);
	});

	it("saves a server project's attachments on its Host", () => {
		mocks.project = {
			id: "project-1",
			name: "Remote Project",
			path: "/repo",
			kind: "ssh",
			sshHostId: "host-1",
			isRepo: true,
		};
		useStore.setState({
			projects: [mocks.project],
			sshHosts: [{ id: "host-1", name: "devbox", host: "devbox", port: 22 } as never],
		});

		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);

		expect(mocks.chatProps?.attachmentTarget).toEqual({
			kind: "host",
			hostId: "host-1",
			hostName: "devbox",
		});
	});

	it.each([
		["codex", "windows"],
		["claude", "windows"],
		["claude", "macos"],
	] as const)("offers a local %s agent Add account on %s", (provider, platform) => {
		setDesktopPlatform(platform);
		render(
			<StructuredAgentPanel
				agent={{ ...agent, provider }}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		expect(mocks.accountProps).toBeDefined();
		expect(mocks.accountProps?.signIn).toBeUndefined();
		expect(mocks.accountProps?.onManageAccounts).toBeTypeOf("function");
	});

	it.each(["linux", "windows"] as const)("offers a remote backend's own logins and switches only to one of them from %s (#1432)", async (platform) => {
		setDesktopPlatform(platform);
		const switchCredential = vi.fn(async () => ({
			kind: "completed" as const,
			conversationId: null,
		}));
		registry.get.mockResolvedValue({
			profiles: [
				{
					schemaVersion: 1,
					providerId: "codex",
					referenceId: "codex-work",
					credentialGeneration: "generation-work",
				},
			],
			policy: null,
			logins: null,
		});
		mocks.project = {
			id: "project-1",
			name: "Remote Project",
			path: "/srv/repo",
			kind: "ssh",
			sshHostId: "host-1",
			isRepo: true,
		};
		mocks.accounts = [
			{
				id: "account-a",
				provider: "codex",
				name: "A",
				dir: "/home/user/.dure/accounts/codex-a",
			},
		];
		const remoteProfile = { ...profile, backendProfileId: "build-box" };
		render(
			<StructuredAgentPanel
				agent={{
					...agent,
					interactionProfile: remoteProfile,
					executionProfile: {
						kind: "credential_reference",
						reference_id: "codex-work",
						credential_generation: "generation-work",
					},
				}}
				profile={remoteProfile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={switchCredential}
				switchToNativeTerminal={vi.fn()}
			/>,
		);

		await vi.waitFor(() =>
			expect(mocks.accountProps).toMatchObject({
				accounts: [{ id: "codex-work", name: "work" }],
				currentAccount: { id: "codex-work", name: "work" },
				hostName: "build-box",
			}),
		);
		// An account is added there from here (#2298).
		const { signIn } = mocks.accountProps as { signIn: BackendSignInActions };
		act(() => signIn.add());
		expect(screen.getByRole("dialog").textContent).toContain("build-box");
		// Nothing of this computer is offered on that host.
		expect(mocks.accountProps?.onManageAccounts).toBeUndefined();
		expect(mocks.accountProps?.hostActions).toBeUndefined();
		const run = (command: Parameters<StructuredAgentPaneSurface["run"]>[0]) =>
			mocks.published!.surface.run(command);
		await expect(
			run({ kind: "switch_account", accountId: "account-a" }),
		).rejects.toThrow("credential_reference_unavailable");
		await act(async () => {
			await run({ kind: "switch_account", accountId: null });
		});
		expect(switchCredential).toHaveBeenCalledExactlyOnceWith("agent-1", null);
	});

	describe("a remote backend's named login", () => {
		const label = t("agents.chat.recovery.signInToOn", {
			account: "Work",
			host: "sign-in-box",
		});
		const parked = {
			operationId: "repair-1",
			failureKind: "credential_unavailable" as const,
			providerCode: "codex_app_server_credential_unavailable",
			routeAuthority: testDureBackendRouteAuthority("backend-1", "generation-1", "sign-in-box"),
			change: "restart" as const,
		};
		let say: (state: BackendSignInState) => void;
		const cancel = vi.fn();
		const recovery = () =>
			mocks.chatProps?.recovery as {
				signIn: { label: string; run(): void };
			};

		beforeEach(() => {
			cancel.mockClear();
			mocks.openCommand.mockClear();
			mocks.openTerminal.mockClear();
			mocks.runSignIn
				.mockReset()
				.mockImplementation((_target: unknown, onState: typeof say) => {
					say = onState;
					return { answer: vi.fn(), cancel };
				});
		});
		afterEach(() => act(() => useStore.setState({ agentRuntimeRepair: {} })));

		async function show() {
			// The agent runs on the app's ID; a second ID of the login names its
			// folder.
			registry.get.mockResolvedValue({
				profiles: ["app-id", "codex-work"].map((referenceId) => ({
					schemaVersion: 1,
					providerId: "codex",
					referenceId,
					credentialGeneration: "generation-work",
				})),
				policy: null,
				logins: null,
				names: new Map([["generation-work", "Work"]]),
			});
			mocks.project = {
				id: "project-1",
				name: "Remote Project",
				path: "/srv/repo",
				kind: "ssh",
				sshHostId: "host-1",
				isRepo: true,
			};
			const remoteProfile = { ...profile, backendProfileId: "sign-in-box" };
			const view = render(
				<StructuredAgentPanel
					agent={{
						...agent,
						interactionProfile: remoteProfile,
						executionProfile: {
							kind: "credential_reference",
							reference_id: "app-id",
							credential_generation: "generation-work",
						},
					}}
					profile={remoteProfile}
					panelProps={panelProps}
					launchSelection={launchSelection}
					onRuntimeInvalidated={vi.fn()}
					switchCredential={vi.fn()}
					switchToNativeTerminal={vi.fn()}
				/>,
			);
			await vi.waitFor(() => expect(recovery()).toMatchObject({ signIn: { label } }));
			return view;
		}
		const steps = () =>
			mocks.published!.surface.presentation.runtimeRepair?.steps;

		it("signs in again in the dialog, on its own backend (#1230, #3940)", async () => {
			await show();
			act(() => recovery().signIn.run());
			expect(screen.getByRole("dialog").textContent).toContain(
				t("agents.signIn.againTitle", {
					account: "Work",
					provider: "Codex",
					server: "sign-in-box",
				}),
			);
			expect(mocks.runSignIn.mock.calls.map(([target]) => target)).toEqual([
				{
					profileId: "sign-in-box",
					provider: "codex",
					directory: "codex-work",
					again: true,
				},
			]);
			expect(mocks.openCommand).not.toHaveBeenCalled();
			expect(mocks.openTerminal).not.toHaveBeenCalled();
		});

		it("offers Resume once signed in, and not when the dialog is closed before", async () => {
			await show();
			act(() =>
				useStore.setState({ agentRuntimeRepair: { [agent.id]: parked } }),
			);
			const repair = () =>
				mocks.chatProps?.runtimeRepair as { run(step: string): void };
			expect(steps()).toEqual(["sign_in", "choose_account"]);
			act(() => repair().run("sign_in"));
			fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
			expect(cancel).toHaveBeenCalledOnce();
			expect(screen.queryByRole("dialog")).toBeNull();
			expect(steps()).toEqual(["sign_in", "choose_account"]);

			act(() => repair().run("sign_in"));
			await act(async () => say({ kind: "done", name: "work" }));
			expect(steps()).toEqual(["resume", "choose_account"]);
		});

		it("takes no other account's sign-in for its own", async () => {
			await show();
			// A change of its own: a sign-in is remembered for the one it was for.
			const other = { ...parked, operationId: "0d1f9b52-6a43-4c5e-8b1b-3d6f0e1c7a90" };
			act(() =>
				useStore.setState({ agentRuntimeRepair: { [agent.id]: other } }),
			);
			const { signIn } = mocks.accountProps as { signIn: BackendSignInActions };
			act(() => signIn.add());
			fireEvent.click(screen.getByRole("button", { name: t("common.login") }));
			await act(async () => say({ kind: "done", name: "side" }));
			expect(steps()).toEqual(["sign_in", "choose_account"]);
		});

		it("cancels when the pane closes", async () => {
			const { unmount } = await show();
			act(() => recovery().signIn.run());
			expect(cancel).not.toHaveBeenCalled();
			unmount();
			expect(cancel).toHaveBeenCalledOnce();
		});

		it("says a backend too old for it needs an update", async () => {
			await show();
			act(() => recovery().signIn.run());
			act(() =>
				say({ kind: "failed", reason: "outdated", detail: "provider_sign_in_unsupported" }),
			);
			expect(screen.getByRole("alert").textContent).toContain(
				t("agents.signIn.failed.outdated", {
					provider: "Codex",
					server: "sign-in-box",
				}),
			);
			expect(mocks.openCommand).not.toHaveBeenCalled();
		});
	});

	it("never signs in locally for a folderless SSH Chat without a known host", async () => {
		mocks.project = undefined;
		const remoteProfile = { ...profile, backendProfileId: "ssh-dev" };
		render(
			<StructuredAgentPanel
				agent={{
					...agent,
					projectId: agent.id,
					interactionProfile: remoteProfile,
				}}
				profile={remoteProfile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		expect(mocks.published?.surface.presentation.recovery?.signIn).toBeNull();
		await expect(
			mocks.published!.surface.run({ kind: "sign_in" }),
		).rejects.toMatchObject({ code: "client_chat_pane_action_unavailable" });
	});

	it("offers managing accounts, and no sign-in, for a login it can't tell (#1230)", async () => {
		// The account left the app's list while its agent kept running on it.
		mocks.accounts = [];
		render(
			<StructuredAgentPanel
				agent={{
					...agent,
					executionProfile: {
						kind: "credential_reference",
						reference_id: "removed-account",
						credential_generation: "generation-1",
					},
				}}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		expect(mocks.published?.surface.presentation.recovery?.signIn).toBeNull();
		expect(mocks.chatProps?.recovery).toEqual({
			chooseAccount: expect.any(Function),
			manageAccounts: expect.any(Function),
		});
		act(() => {
			(mocks.chatProps?.recovery as { chooseAccount?: () => void })?.chooseAccount?.();
		});
		expect(mocks.accountProps?.open).toBe(true);
		await expect(
			mocks.published!.surface.run({ kind: "sign_in" }),
		).rejects.toMatchObject({ code: "client_chat_pane_action_unavailable" });
	});

	it("signs a host's default login in on that host (#1230)", async () => {
		const host = {
			id: "host-1",
			name: "devbox",
			host: "devbox",
			port: 22,
		} as SshHostConfig;
		mocks.sshHosts = [host];
		mocks.project = {
			id: "project-1",
			name: "Remote Project",
			path: "/srv/repo",
			kind: "ssh",
			sshHostId: "host-1",
			isRepo: true,
		};
		const remoteProfile = { ...profile, backendProfileId: "sign-in-box" };
		try {
			render(
				<StructuredAgentPanel
					agent={{ ...agent, interactionProfile: remoteProfile }}
					profile={remoteProfile}
					panelProps={panelProps}
					launchSelection={launchSelection}
					onRuntimeInvalidated={vi.fn()}
					switchCredential={vi.fn()}
					switchToNativeTerminal={vi.fn()}
				/>,
			);
			const label = t("agents.chat.recovery.signInToOn", {
				account: "Codex",
				host: "devbox",
			});
			expect(mocks.chatProps?.recovery).toMatchObject({ signIn: { label } });
			mocks.openCommand.mockClear();
			await act(async () => {
				await mocks.published!.surface.run({ kind: "sign_in" });
			});
			expect(mocks.openTerminal).toHaveBeenCalledExactlyOnceWith(
				panelProps.containerApi,
				{
					kind: "ssh",
					hostId: "host-1",
					hostName: "devbox",
					commandLine: providerDefaultRemoteLoginCmd("codex"),
					title: label,
				},
			);
			expect(mocks.openCommand).not.toHaveBeenCalled();
		} finally {
			mocks.sshHosts = [];
		}
	});

	it("offers signing in to the account a switch found signed out, for this pane and its large window (#2662)", async () => {
		const accountB = {
			id: "account-b",
			provider: "codex" as const,
			name: "B",
			dir: "/home/user/.dure/accounts/codex-b",
		};
		mocks.accounts = [
			{
				id: "account-a",
				provider: "codex",
				name: "A",
				dir: "/home/user/.dure/accounts/codex-a",
			},
			accountB,
		];
		const signedOut = new AccountSwitchFailure(
			"account_switch_target_signed_out",
			t("agents.accountSwitch.targetSignedOut", { account: "B" }),
		);
		const underWay = new AccountSwitchFailure(
			"account_switch_under_way",
			t("agents.accountSwitch.underWay", {
				account: "B",
				pending: t("agents.accountPending.loginExposed"),
			}),
		);
		const switchCredential = vi
			.fn()
			.mockRejectedValueOnce(signedOut)
			.mockRejectedValueOnce(underWay);
		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={switchCredential}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		const switchToB = () =>
			act(async () => {
				await mocks.published?.surface
					.run({ kind: "switch_account", accountId: "account-b" })
					.catch(() => {});
			});

		await switchToB();
		expect(mocks.published?.surface.presentation).toMatchObject({
			accountFailure: signedOut.message,
			failedAccountId: "account-b",
		});
		const offer = mocks.accountProps?.signInTarget as
			| { name: string; signIn: () => void }
			| undefined;
		expect(offer?.name).toBe("B");
		offer?.signIn();
		expect(mocks.openProviderSignIn).toHaveBeenCalledWith(
			"codex",
			"B",
			accountB,
		);

		// A switch under way failed nothing, so it names no account to sign in.
		await switchToB();
		expect(mocks.published?.surface.presentation.accountFailure).toBe(
			underWay.message,
		);
		expect(mocks.published?.surface.presentation).not.toHaveProperty(
			"failedAccountId",
		);
		expect(mocks.accountProps?.signInTarget).toBeUndefined();
	});

	it("keeps account and terminal switches available while chat reconnects", () => {
		mocks.accounts = [
			{
				id: "account-a",
				provider: "codex",
				name: "A",
				dir: "/home/user/.dure/accounts/codex-a",
			},
			{
				id: "account-b",
				provider: "codex",
				name: "B",
				dir: "/home/user/.dure/accounts/codex-b",
			},
		];
		mocks.chatHook.mockReturnValue({
			phase: "connecting",
			reconnecting: true,
			sending: false,
			interrupting: false,
			answeringRequestId: undefined,
			activeTurn: undefined,
		});

		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);

		expect(mocks.accountProps).toMatchObject({
			allowCurrentAccountReselect: true,
			disabled: false,
		});
		expect(mocks.profileProps).toMatchObject({ disabled: false });
	});

	it.each([
		[
			"a login registered again",
			"managed_provider_credential_stale",
			"lifecycle-2",
			true,
		],
		[
			"a login that can't be used",
			"managed_provider_credential_unavailable",
			"lifecycle-2",
			false,
		],
		[
			"a refusal of an earlier exit",
			"managed_provider_credential_stale",
			"lifecycle-1",
			false,
		],
	])(
		"takes the current account again at a ready Chat for a Resume refused for %s: %s (#2662)",
		(_case, loginFailure, exitItemId, again) => {
			mocks.chatHook.mockReturnValue({
				phase: "ready",
				reconnecting: false,
				sending: false,
				interrupting: false,
				answeringRequestId: undefined,
				activeTurn: undefined,
				page: {
					rows: [
						{
							cursor: { epoch: "timeline-1", sequence: 2 },
							item: {
								itemId: "lifecycle-2",
								turnId: null,
								clientMessageId: null,
								providerMessageId: null,
								createdAtMs: 2,
								body: {
									type: "lifecycle",
									state: "session_exited",
									detail: null,
								},
							},
						},
					],
				},
				providerResume: {
					exitItemId,
					state: "failed",
					refusal: {
						code: "agent_conversation_conflict",
						message: "refused",
						loginFailure,
					},
				},
			});

			render(
				<StructuredAgentPanel
					agent={agent}
					profile={profile}
					panelProps={panelProps}
					launchSelection={launchSelection}
					onRuntimeInvalidated={vi.fn()}
					switchCredential={vi.fn()}
					switchToNativeTerminal={vi.fn()}
				/>,
			);

			expect(mocks.accountProps).toMatchObject({
				allowCurrentAccountReselect: again,
			});
		},
	);

	it("keeps the terminal escape available while a stale active turn reconnects", () => {
		mocks.chatHook.mockReturnValue({
			phase: "connecting",
			reconnecting: true,
			sending: false,
			interrupting: false,
			answeringRequestId: undefined,
			activeTurn: {
				turnId: "turn-stale",
				clientMessageId: "message-stale",
			},
		});

		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);

		expect(mocks.profileProps).toMatchObject({ disabled: false });
	});

	it("lets the user dismiss a conversation-history launch error", () => {
		render(
			<StructuredAgentPanel
				agent={agent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		const onHistoryError = mocks.historyProps?.onError;
		if (typeof onHistoryError !== "function") {
			throw new Error("history control did not expose an error callback");
		}
		act(() => {
			onHistoryError("history launch failed");
		});

		expect(screen.getByRole("alert").textContent).toContain(
			"history launch failed",
		);
		fireEvent.click(screen.getByRole("button"));
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("loads Recent Work from the committed credential profile", async () => {
		const account = {
			id: "acc-work",
			provider: "codex" as const,
			name: "Work",
			dir: "/home/user/.dure/accounts/codex-work",
		};
		mocks.accounts = [account];
		const credentialAgent = {
			...agent,
			credentialId: account.id,
			executionProfile: {
				kind: "credential_reference" as const,
				reference_id: account.id,
				credential_generation: "credential-work-1",
			},
		};

		render(
			<StructuredAgentPanel
				agent={credentialAgent}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		const onLoad = mocks.historyProps?.onLoad;
		if (typeof onLoad !== "function") {
			throw new Error("history control did not expose a load callback");
		}
		act(() => onLoad());

		await waitFor(() =>
			expect(mocks.listConversations).toHaveBeenCalledWith(
				credentialAgent.worktreePath,
				credentialAgent.provider,
				{ referenceId: account.id, directory: account.dir },
			),
		);
	});

	it("rejects a late Recent Work result from the replaced credential runtime", async () => {
		let resolveAccountA: (
			value: Array<{ id: string; title: string; mtime: number }>,
		) => void;
		let resolveAccountB: (
			value: Array<{ id: string; title: string; mtime: number }>,
		) => void;
		const accountAResult = new Promise<
			Array<{ id: string; title: string; mtime: number }>
		>((resolve) => {
			resolveAccountA = resolve;
		});
		const accountBResult = new Promise<
			Array<{ id: string; title: string; mtime: number }>
		>((resolve) => {
			resolveAccountB = resolve;
		});
		mocks.listConversations
			.mockReturnValueOnce(accountAResult)
			.mockReturnValueOnce(accountBResult);
		mocks.accounts = [
			{
				id: "account-a",
				provider: "codex",
				name: "A",
				dir: "/home/user/.dure/accounts/codex-a",
			},
			{
				id: "account-b",
				provider: "codex",
				name: "B",
				dir: "/home/user/.dure/accounts/codex-b",
			},
		];
		const accountAgent = (referenceId: string, generation: string) => ({
			...agent,
			credentialId: referenceId,
			executionProfile: {
				kind: "credential_reference" as const,
				reference_id: referenceId,
				credential_generation: generation,
			},
		});
		const rendered = render(
			<StructuredAgentPanel
				agent={accountAgent("account-a", "generation-a")}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		const loadAccountA = mocks.historyProps?.onLoad;
		if (typeof loadAccountA !== "function") {
			throw new Error("history control did not expose a load callback");
		}
		act(() => loadAccountA());

		rendered.rerender(
			<StructuredAgentPanel
				agent={accountAgent("account-b", "generation-b")}
				profile={profile}
				panelProps={panelProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		const loadAccountB = mocks.historyProps?.onLoad;
		if (typeof loadAccountB !== "function") {
			throw new Error("history control did not expose a load callback");
		}
		act(() => loadAccountB());
		await act(async () => {
			resolveAccountB!([{ id: "conversation-b", title: "B", mtime: 2 }]);
			await accountBResult;
		});
		await waitFor(() =>
			expect(mocks.historyProps?.conversations).toEqual([
				{ id: "conversation-b", title: "B", mtime: 2 },
			]),
		);

		await act(async () => {
			resolveAccountA!([{ id: "conversation-a", title: "A", mtime: 1 }]);
			await accountAResult;
		});
		expect(mocks.historyProps?.conversations).toEqual([
			{ id: "conversation-b", title: "B", mtime: 2 },
		]);
	});
});

const switchCredentialMock = () =>
	vi
		.fn<
			(
				agentId: string,
				targetCredentialId: string | null,
			) => Promise<AgentCredentialTransitionResult>
		>()
		.mockResolvedValue({
			kind: "completed",
			conversationId: null,
			runtime: { continuesTurnStoppedBy: "usage_limit" },
		} as AgentCredentialTransitionResult);

describe("StructuredAgentPanel usage-limit handoff", () => {
	const NOW_SEC = Math.floor(Date.now() / 1000);
	const failedAt = Date.now() + 60_000;
	const failedTurnPage = {
		recovery: null,
		latestFailure: { itemId: "item-2", createdAtMs: failedAt, reason: "usage_limit", userInput: "finish the report" },
		rows: [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "item-1",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_started", detail: null },
					createdAtMs: 1_000,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 15 },
				item: {
					itemId: "item-15",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "message", role: "user", markdown: "finish the report" },
					createdAtMs: 1_500,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 2 },
				item: {
					itemId: "item-2",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_failed", detail: "usage_limit" },
					// Newer than any mount in this file: the automatic move only
					// acts on a failure that happened while the pane was up.
					createdAtMs: failedAt,
				},
			},
		],
	};
	const pinnedAgent = agentFixture({
		...agent,
		id: "agent-handoff",
		provider: "codex",
		credentialId: "acc-a",
	});

	beforeEach(() => {
		mocks.autoSwitch = true;
		mocks.accounts = [
			{ id: "acc-a", provider: "codex", name: "personal", dir: "/accounts/codex-personal" },
			{ id: "acc-b", provider: "codex", name: "work", dir: "/accounts/codex-work" },
		];
		mocks.usageRecent.mockReset().mockResolvedValue({
			claude: {},
			codex: {},
			codexAccounts: [],
			codexLogins: [
				{
					credentialId: "acc-b",
					capturedAt: NOW_SEC - 60,
					attemptedAt: NOW_SEC - 60,
					error: null,
					rateLimits: [{ limitId: "codex", limitName: null, usedPercent: 20, usedPercentWeekly: 10, resetsAt: NOW_SEC + 3600, weeklyResetsAt: null }],
				},
			].map(codexLogin),
		});
		mocks.chatHook.mockReturnValue({
			phase: "ready",
			reconnecting: false,
			sending: false,
			interrupting: false,
			answeringRequestId: undefined,
			activeTurn: undefined,
			page: failedTurnPage,
			interrupt: vi.fn(),
		});
	});

	afterEach(cleanup);

	function pinnedPanel(switchCredential: ReturnType<typeof switchCredentialMock>, id = "agent-handoff") {
		return (
			<StructuredAgentPanel
				agent={{ ...pinnedAgent, id }}
				profile={profile}
				panelProps={{ ...panelProps, api: { ...panelProps.api, id: `agent:${id}` } } as AgentPanelDockProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={switchCredential}
				switchToNativeTerminal={vi.fn()}
			/>
		);
	}

	function renderPinned(switchCredential: ReturnType<typeof switchCredentialMock>, id = "agent-handoff") {
		return render(pinnedPanel(switchCredential, id));
	}

	function answered() {
		return (mocks.chatProps?.recovery as { answered?: boolean } | undefined)
			?.answered;
	}


    function observedRecovery(turnState: "prepared" | "accepted" | "uncertain" | "failed" | null) {
        const current = mocks.chatHook.mock.results[mocks.chatHook.mock.results.length - 1]?.value ?? {
            phase: "ready", sending: false, reconnecting: false, interrupting: false,
        };
        mocks.chatHook.mockReturnValue({ ...current, page: { ...failedTurnPage, recovery: {
            attemptId: "server-attempt", failureItemId: failedTurnPage.latestFailure.itemId,
            target: { profile: { schemaVersion: 1, providerId: "codex", referenceId: "acc-b", credentialGeneration: "generation-b" }, name: "work" },
            stopped: turnState === "failed" ? { kind: "failed", code: "target_unavailable" } : null,
            turnState, createdAtMs: Date.now(),
        } } });
    }

    it.each(["handoff", "switch_account:acc-b"])("renders a server failure and accepts explicit recovery through %s", async (action) => {
        const id = `backend-failure-${action}`;
        observedRecovery("failed");
        const recover = switchCredentialMock();
        const pane = renderPinned(recover, id);
        await waitFor(() => expect(paneActionSnapshot(`agent:${id}`)?.actions).toContain("handoff"));
        expect(paneActionSnapshot(`agent:${id}`)?.error).toBeTruthy();
        expect(recover).not.toHaveBeenCalled();
        await act(async () => { await expect(invokePaneAction(`agent:${id}`, action)).resolves.toMatchObject({ ok: true }); });
        await waitFor(() => expect(answered()).toBe(true));
        expect(paneActionSnapshot(`agent:${id}`)?.actions).not.toContain("handoff");
        expect(recover).toHaveBeenCalledExactlyOnceWith(id, "acc-b");
        pane.unmount();
    });

	it("names the next login of another provider once the first one's folder is taken (#2857)", async () => {
		mocks.accounts = [
			{ id: "acc-a", provider: "codex", name: "personal", dir: "/accounts/codex-personal" },
			{ id: "acc-c", provider: "claude", name: "Claude work", dir: "/accounts/claude-work" },
			{ id: "acc-d", provider: "claude", name: "Claude home", dir: "/accounts/claude-home" },
		];
		const read = (credentialId: string, usedPercent: number) => ({
			credentialId,
			usage: {
				capturedAtMs: Date.now(),
				source: "check",
				fiveHour: { usedPercent, resetsAtMs: null },
				weekly: { usedPercent, resetsAtMs: null },
			},
		});
		mocks.usageRecent.mockResolvedValue({
			claude: {},
			codex: {},
			codexAccounts: [],
			codexLogins: [read("acc-a", 100)],
			claudeLogins: [read("acc-c", 10), read("acc-d", 50)],
		});
		const move = switchCredentialMock().mockRejectedValueOnce(
			new AccountSwitchFailure("account_switch_folder_in_use", "Claude work's folder is taken."),
		);
		renderPinned(move, "agent-next-login");
		type GoOn = { provider: string; account?: string; run(): Promise<void> | void };
		const goOnWith = () => (mocks.chatProps?.recovery as { goOnWith?: GoOn } | undefined)?.goOnWith;
		await waitFor(() => expect(goOnWith()).toMatchObject({ provider: "claude" }));
		expect(goOnWith()).not.toHaveProperty("account");
		await act(async () => { await Promise.resolve(goOnWith()?.run()).catch(() => undefined); });
		await waitFor(() => expect(goOnWith()).toMatchObject({ provider: "claude", account: "Claude home" }));
		expect(move).toHaveBeenCalledTimes(1);
	});

	it("says a limit of one model from the provider's own words, where no reading tells (#4493)", async () => {
		const failedRow = failedTurnPage.latestFailure.itemId;
		const item = { turnId: null, clientMessageId: "message-1", providerMessageId: null, createdAtMs: 1 };
		const row = (sequence: number, itemId: string, body: unknown) => ({ cursor: { epoch: "e", sequence }, item: { ...item, itemId, body } });
		mocks.chatHook.mockReturnValue({
			phase: "ready", reconnecting: false, sending: false, interrupting: false, activeTurn: undefined, interrupt: vi.fn(),
			page: {
				...failedTurnPage,
				binding: { interactionSessionId: "interaction", providerId: "codex", runtime: { runtimeGeneration: "1", providerEpoch: "1" } },
				rows: [
					row(1, "words", { type: "error", code: "provider_assistant_error", message: "You've hit your Sol limit · resets 6pm" }),
					row(2, failedRow, { type: "lifecycle", state: "turn_failed", detail: "usage_limit" }),
				],
			},
		});
		render(
			<StructuredAgentPanel
				agent={{ ...pinnedAgent, id: "agent-model-limit" }}
				profile={profile}
				panelProps={{ ...panelProps, api: { ...panelProps.api, id: "agent:agent-model-limit" } } as AgentPanelDockProps}
				launchSelection={{ ...launchSelection, loaded: true, model: "gpt-5.6-sol" }}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={switchCredentialMock()}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		await waitFor(() => expect(mocks.chatProps?.recovery).toMatchObject({ limit: { model: "Sol" } }));
	});

	it("says the backend's reset of the failure on screen, here and in its large window (#4740)", async () => {
		const id = "agent-backend-reset";
		const resetsAtMs = Date.now() + 90 * 3_600_000;
		const listed = (attentionId: string) =>
			act(() =>
				useAgentAttention.setState({
					chatLimits: { [id]: { agentId: id, terminalEpoch: "interaction-1:timeline-1", attentionId, resetsAtMs } },
				}),
			);
		const limit = () => (mocks.chatProps?.recovery as { limit?: { resetsAtMs?: number } } | undefined)?.limit;
		renderPinned(switchCredentialMock(), id);
		await act(async () => {});
		listed("an-older-failure");
		expect(limit()?.resetsAtMs).toBeUndefined();
		listed(failedTurnPage.latestFailure.itemId);
		expect(limit()).toMatchObject({ resetsAtMs });
		expect(mocks.published?.surface.presentation.recovery?.limit).toMatchObject({ resetsAtMs });
		// It stays while the backend can't be asked.
		act(() => useAgentAttention.setState({ chatLimits: {} }));
		expect(limit()).toMatchObject({ resetsAtMs });
	});

    it.each(["prepared", "accepted", "uncertain"] as const)("reads a shared %s delivery as answered, offering nothing more", async (outcome) => {
        const id = `backend-resume-${outcome}`;
        observedRecovery(outcome);
        const transition = switchCredentialMock();
        const view = renderPinned(transition, id);
        await act(async () => {});
        expect(paneActionSnapshot(`agent:${id}`)?.actions).not.toContain("handoff");
        expect(answered()).toBe(true);
        view.rerender(pinnedPanel(transition, id));
        expect(transition).not.toHaveBeenCalled();
    });

	it.each(["handoff", "switch_account:acc-b"])("keeps the failed turn's actions when a switch through %s doesn't say it continues the turn", async (action) => {
		const id = `handoff-untold-${action}`;
		const untold = switchCredentialMock().mockResolvedValue({ kind: "completed", conversationId: null });
		renderPinned(untold, id);
		await waitFor(() => expect(paneActionSnapshot(`agent:${id}`)?.actions).toContain("handoff"));
		await act(async () => { await invokePaneAction(`agent:${id}`, action); });
		await waitFor(() => expect(paneActionSnapshot(`agent:${id}`)?.actions).not.toContain("handoff"));
		expect(untold).toHaveBeenCalledExactlyOnceWith(id, "acc-b");
		expect(answered()).toBeFalsy();
	});

	// A switch from the pane names where it goes, so the failure it answers
	// reads as answered once the agent runs there, though the switch came back
	// under way (#2662).
	it.each(["handoff", "switch_account:acc-b"])("answers the failure once a switch through %s that came back under way gets there", async (action) => {
		const id = `handoff-arrives-${action}`;
		const underWay = switchCredentialMock().mockRejectedValue(
			new AccountSwitchFailure("account_switch_under_way", "It finishes by itself."),
		);
		const view = renderPinned(underWay, id);
		await waitFor(() => expect(paneActionSnapshot(`agent:${id}`)?.actions).toContain("handoff"));
		await act(async () => { await invokePaneAction(`agent:${id}`, action).catch(() => undefined); });
		await waitFor(() => expect(paneActionSnapshot(`agent:${id}`)?.error).toBeTruthy());
		view.rerender(
			<StructuredAgentPanel
				agent={{ ...pinnedAgent, id, credentialId: "acc-b" }}
				profile={profile}
				panelProps={{ ...panelProps, api: { ...panelProps.api, id: `agent:${id}` } } as AgentPanelDockProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={underWay}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		await waitFor(() => expect(paneActionSnapshot(`agent:${id}`)?.error).toBeUndefined());
		expect(paneActionSnapshot(`agent:${id}`)?.actions).not.toContain("handoff");
		expect(underWay).toHaveBeenCalledOnce();
	});

	it("hands the pane off once on request to the account with the lowest fresh usage", async () => {
		const switchCredential = switchCredentialMock();
		const view = renderPinned(switchCredential);
        await waitFor(() => expect(paneActionSnapshot("agent:agent-handoff")?.actions).toContain("handoff"));
        expect(switchCredential).not.toHaveBeenCalled();
        await act(async () => { await invokePaneAction("agent:agent-handoff", "handoff"); });
		await waitFor(() =>
			expect(switchCredential).toHaveBeenCalledWith("agent-handoff", "acc-b"),
		);
		// A rerender with the same failed row must not fire again.
		view.rerender(
			<StructuredAgentPanel
				agent={{ ...pinnedAgent, name: "renamed" }}
				profile={profile}
				panelProps={{ ...panelProps, api: { ...panelProps.api, id: "agent:agent-handoff" } } as AgentPanelDockProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={switchCredential}
				switchToNativeTerminal={vi.fn()}
			/>,
		);
		await act(async () => {});
		expect(switchCredential).toHaveBeenCalledTimes(1);
		// The episode is over for this pane: pane state no longer reports the
		// failure and offers no handoff back to the account it just left.
		await waitFor(() =>
			expect(paneActionSnapshot("agent:agent-handoff")?.error).toBeUndefined(),
		);
		expect(paneActionSnapshot("agent:agent-handoff")?.actions).toEqual([
			"switch_account:acc-b",
			"switch_account:default",
			"switch_runtime:terminal",
		]);
		// The failed turn offers nothing more: the conversation's own notice
		// says the move continues it.
		expect(answered()).toBe(true);
	});

	it("does not move the pane by itself for a failure replayed from before it mounted", async () => {
		mocks.chatHook.mockReturnValue({
			phase: "ready",
			reconnecting: false,
			sending: false,
			interrupting: false,
			answeringRequestId: undefined,
			activeTurn: undefined,
			page: {
				recovery: null,
				latestFailure: { ...failedTurnPage.latestFailure, createdAtMs: Date.now() - 60_000 },
				rows: failedTurnPage.rows.map((row) =>
					row.item.itemId === "item-2"
						? { ...row, item: { ...row.item, createdAtMs: Date.now() - 60_000 } }
						: row,
				),
			},
			interrupt: vi.fn(),
		});
		const switchCredential = switchCredentialMock();
		renderPinned(switchCredential, "agent-replayed");
		await waitFor(() =>
			expect(paneActionSnapshot("agent:agent-replayed")?.actions).toContain("handoff"),
		);
		expect(switchCredential).not.toHaveBeenCalled();
		await expect(invokePaneAction("agent:agent-replayed", "handoff")).resolves.toMatchObject({
			ok: true,
		});
		expect(switchCredential).toHaveBeenCalledWith("agent-replayed", "acc-b");
	});

	it("names the manual target without moving by itself", async () => {
		const switchCredential = switchCredentialMock();
		renderPinned(switchCredential, "agent-optout");
		await waitFor(() =>
			expect(paneActionSnapshot("agent:agent-optout")?.actions).toEqual([
				"handoff",
				"switch_account:acc-b",
				"switch_account:default",
				"switch_runtime:terminal",
			]),
		);
		expect(paneActionSnapshot("agent:agent-optout")?.error).toBe("turn_failed:usage_limit");
		expect(switchCredential).not.toHaveBeenCalled();
		// An operating agent can still move the pane explicitly.
		await expect(invokePaneAction("agent:agent-optout", "switch_account:acc-b")).resolves.toEqual({
			ok: true,
			paneId: "agent:agent-optout",
			action: "switch_account:acc-b",
		});
		expect(switchCredential).toHaveBeenCalledWith("agent-optout", "acc-b");
	});

	it("continues through the registered alternative when usage readings are missing", async () => {
		mocks.usageRecent.mockResolvedValue({
			claude: {},
			codex: {},
			codexAccounts: [],
			codexLogins: [],
		});
		const switchCredential = switchCredentialMock();
		renderPinned(switchCredential, "agent-stale");
        await waitFor(() => expect(paneActionSnapshot("agent:agent-stale")?.actions).toContain("handoff"));
        expect(switchCredential).not.toHaveBeenCalled();
        await act(async () => { await invokePaneAction("agent:agent-stale", "handoff"); });
		await waitFor(() =>
			expect(switchCredential).toHaveBeenCalledExactlyOnceWith("agent-stale", "acc-b"),
		);
		await waitFor(() =>
			expect(paneActionSnapshot("agent:agent-stale")?.error).toBeUndefined(),
		);
		expect(answered()).toBe(true);
	});
});

describe("StructuredAgentPanel runtime switch action", () => {
	afterEach(cleanup);

	it.each(["runtime", "conversation", "name"])(
		"keeps a claimed profile switch on its committed recipient (%s)",
		async (change) => {
			mocks.chatHook.mockReturnValue({
				phase: "ready",
				reconnecting: false,
				sending: false,
				interrupting: false,
				page: { rows: [] },
				interrupt: vi.fn(),
			});
			const next =
				change === "runtime"
					? {
							...agent,
							interactionProfile: {
								...profile,
								interactionSessionId: "replacement-interaction",
							},
						}
					: change === "conversation"
						? { ...agent, conversationId: "replacement-conversation" }
						: { ...agent, name: "updated name" };
			const switchToNativeTerminal = vi.fn().mockResolvedValue(undefined);
			const paneId = "pane-profile-claim";
			const props = {
				agent,
				profile,
				panelProps: {
					...panelProps,
					api: { ...panelProps.api, id: paneId },
				} as AgentPanelDockProps,
				launchSelection,
				onRuntimeInvalidated: vi.fn(),
				switchCredential: vi.fn(),
				switchToNativeTerminal,
			};
			const view = render(<StructuredAgentPanel {...props} />);
			const complete = vi.fn(async () => {});
			await dispatchCliPaneActionRequest(
				{
					reqId: "profile-claim",
					action: "pane.act",
					params: { targetPanelId: paneId, actionId: "switch_runtime:terminal" },
				},
				{
					claim: async () => {
						act(() =>
							view.rerender(
								<StructuredAgentPanel
									{...props}
									agent={next}
									profile={next.interactionProfile!}
								/>,
							),
						);
						return true;
					},
					complete,
					isFallbackWindow: () => false,
					delay: async () => {},
				},
			);
			if (change === "name") {
				expect(switchToNativeTerminal).toHaveBeenCalledExactlyOnceWith(
					agent.id,
					"preserve",
					undefined,
				);
				expect(complete).toHaveBeenCalledWith(
					"profile-claim",
					expect.objectContaining({ ok: true }),
					"pane.act",
				);
			} else {
				expect(switchToNativeTerminal).not.toHaveBeenCalled();
				expect(complete).toHaveBeenCalledWith(
					"profile-claim",
					{ ok: false, error: expect.objectContaining({ code: "pane_changed" }) },
					"pane.act",
				);
			}
		},
	);

	it("exposes the toolbar's Switch to Terminal as switch_runtime:terminal with preserve", async () => {
		mocks.chatHook.mockReturnValue({
			phase: "ready",
			reconnecting: false,
			sending: false,
			interrupting: false,
			answeringRequestId: undefined,
			activeTurn: undefined,
			page: { rows: [] },
			interrupt: vi.fn(),
		});
		const switchToNativeTerminal = vi.fn().mockResolvedValue(undefined);
		render(
			<StructuredAgentPanel
				agent={{ ...agent, id: "agent-runtime" }}
				profile={profile}
				panelProps={{ ...panelProps, api: { ...panelProps.api, id: "agent:agent-runtime" } } as AgentPanelDockProps}
				launchSelection={launchSelection}
				onRuntimeInvalidated={vi.fn()}
				switchCredential={vi.fn()}
				switchToNativeTerminal={switchToNativeTerminal}
			/>,
		);
		await expect(invokePaneAction("agent:agent-runtime", "switch_runtime:terminal")).resolves.toEqual({
			ok: true,
			paneId: "agent:agent-runtime",
			action: "switch_runtime:terminal",
		});
		expect(switchToNativeTerminal).toHaveBeenCalledWith(
			"agent-runtime",
			"preserve",
			undefined,
		);
	});
});
