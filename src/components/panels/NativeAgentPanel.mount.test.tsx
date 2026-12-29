// @vitest-environment jsdom

import { ServerSignInNeededError } from "@/lib/agents/serverSignIn";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { createDockview } from "dockview-react";
import type { ComponentProps, ReactNode } from "react";
import type { AgentConversationTarget } from "@/components/agents/AgentConversationControls";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useStore } from "@/store";
import type { ManagedRecoveryRequest } from "@/components/agents/useManagedRecoveryRequest";
import type { AgentPanelDockProps } from "@/components/panels/agentPanelContract";
import { NativeAgentPanel as NativeAgentPanelImpl } from "@/components/panels/NativeAgentPanel";
import type { ConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { StructuredTerminalRecoveryStatus } from "@/components/terminal/structured/StructuredTerminalRecoveryStatus";
import type { AgentCredentialTransitionResult } from "@/lib/agents/agentCredentialTransition";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import { dispatchCliPaneActionRequest } from "@/lib/cli/cliPaneActions";
import { t } from "@/lib/i18n";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { beginHmuxPaneRecovery, getHmuxPaneHealth } from "@/lib/terminal/hmuxPaneHealthStore";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import { hmuxPaneHealthId } from "@/lib/terminal/terminalHealth";
import { invokePaneAction, paneActionSnapshot, registerPaneActions } from "@/lib/workspace/pane/paneActionRegistry";
import { requestManagedRecovery } from "@/lib/workspace/pane/paneMenuSignals";
import { agentSessionRehost } from "@/lib/workspace/window/agentSessionWindowRehost";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import type { Agent, SshHostConfig } from "@/types";
import { publishConversationTitle } from "@/lib/agents/chat/conversationPresentationState";
import { workspacePerformance } from "@/lib/workspace/performance/workspacePerformance";

const mocks = vi.hoisted(() => ({
	moveToChat: vi.fn(async () => ({ kind: "waits" as const })),
	inspectExact: vi.fn(),
	splitHandler: undefined as ((direction: "right" | "below") => void) | undefined,
	startTerminal: vi.fn(),
	ensureLocal: vi.fn(),
	ensureRemote: vi.fn(),
	workflowInspect: vi.fn(),
	workflowRebind: vi.fn(),
	providerInputInspect: vi.fn(),
	terminalProviderHints: [] as Array<"codex" | "claude" | undefined>,
	terminalInputDisabled: [] as boolean[],
	terminalRecoveryVisible: false,
	terminalError: undefined as string | undefined,
	terminalRecoveryPresentationChange: undefined as
		| ((visible: boolean) => void)
		| undefined,
	terminalAttachRecovery: undefined as TerminalAttachRecovery | undefined,
	terminalFallbackDisabled: [] as boolean[],
	exitedResuming: [] as boolean[],
	exitedProps: undefined as Record<string, unknown> | undefined,
	historyProps: undefined as Record<string, unknown> | undefined,
	credentialSwitcherProps: undefined as Record<string, unknown> | undefined,
	accounts: [] as Array<{
		id: string;
		provider: "codex" | "claude";
		name: string;
		dir: string;
	}>,
	activeAccounts: {} as Partial<Record<"codex" | "claude", string>>,
	listConversations: vi.fn(),
	recoverExitedConversation: vi.fn(),
	resumeExactConversation: vi.fn(),
	openRemoteLogin: vi.fn(),
	openCommandTerminalOn: vi.fn(),
	sshHosts: [] as SshHostConfig[],
	continuation: { state: "none" } as ConversationContinuation,
	revealAgent: vi.fn(),
	activity: "running" as "running" | "exited",
	terminalTitle: undefined as string | undefined,
	automaticPaneTitle: vi.fn(),
	projectOverride: null as
		| null
		| undefined
		| {
				id: string | undefined;
				name: string;
				path: string;
				kind: "local" | "ssh";
				sshHostId?: string;
				isRepo: boolean;
		  },
}));

vi.mock("@/lib/workspace/dock/terminalOpen", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/dock/terminalOpen")>()),
	openTerminal: mocks.startTerminal,
	openTerminalPanel: mocks.startTerminal,
}));
vi.mock("@/lib/workspace/dock/openCommandTerminal", () => ({
	openCommandTerminalOn: mocks.openCommandTerminalOn,
}));
vi.mock("@tauri-apps/api/event", () => ({ emit: vi.fn() }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/hmux/identity/exactHmuxSessionInspection", () => ({
	inspectHmuxSessionExact: mocks.inspectExact,
}));
vi.mock("@/lib/sessions/managed/managedAgentRuntime", () => ({
	ensureManagedAgentRuntime: mocks.ensureLocal,
	MANAGED_BOOTSTRAP_GEOMETRY: { columns: 120, rows: 30 },
}));
vi.mock("@/lib/sessions/launch/remoteManagedAgentRuntime", () => ({
	ensureRemoteManagedAgentRuntime: mocks.ensureRemote,
}));
vi.mock("@/lib/ipc/geminiExtension", () => ({
	geminiExtensions: async () => ({
		authority: testDureBackendRouteAuthority("local", "one"),
		source: "/dure/gemini-extensions/dure-lifecycle-v2",
		homes: [{ key: "a".repeat(64), directory: null, home: "/home/me", dismissed: false }],
	}),
}));

vi.mock("@/lib/ipc/dureWorkflow", async (importOriginal) => {
	const original =
		await importOriginal<typeof import("@/lib/ipc/dureWorkflow")>();
	return {
		...original,
		createDureWorkflowTransport: () => ({
			...original.createDureWorkflowTransport(),
			inspectDispatchSession: mocks.workflowInspect,
			rebindDispatchSession: mocks.workflowRebind,
		}),
	};
});
vi.mock("@/components/workspace/WorkspaceRuntimeContext", () => ({
	useWorkspaceRuntimeDesktopId: () => undefined,
	useWorkspaceRuntimeActive: () => true,
}));
vi.mock(
	"@/lib/agents/providerConversationInputAuthority",
	async (importOriginal) => ({
		...(await importOriginal<
			typeof import("@/lib/agents/providerConversationInputAuthority")
		>()),
		inspectProviderConversationInputAuthority: mocks.providerInputInspect,
	}),
);
vi.mock("@/components/agents/useManagedAgentTerminalFallback", () => ({
	useManagedAgentTerminalFallback: ({ disabled }: { disabled?: boolean }) => {
		mocks.terminalFallbackDisabled.push(disabled ?? false);
		return {
		authoritativeExit: false,
		openingShell: false,
		onHmuxSessionExit: vi.fn(),
		onOpenShell: undefined,
		onTerminalKeyDown: vi.fn(),
		};
	},
}));
vi.mock("@/components/agents/useAgentPaneAttentionAck", () => ({
	useAgentPaneAttentionAck: vi.fn(),
}));
vi.mock("@/components/panels/useRemoteAgentCredentialActions", () => ({
	useRemoteAgentCredentialActions: () => ({
		busy: false,
		openRemoteLogin: mocks.openRemoteLogin,
		copyAccountToHost: vi.fn(),
	}),
}));
function mockedProject(agent: Agent) {
	return mocks.projectOverride === null
		? {
				id: agent.projectId,
				name: "Project",
				path: "/repo",
				kind: "local",
				isRepo: true,
			}
		: mocks.projectOverride;
}
vi.mock("@/components/panels/useAgentPanelState", () => ({
	useNativeAgentToolbarState: (agent: Agent) => ({
		accounts: mocks.accounts,
		project: mockedProject(agent),
		agentRuntimeState: undefined,
		getAgentById: () => agent,
	}),
	useNativeAgentPanelState: (agent: Agent) => ({
		agentCwd: agent.worktreePath,
		terminalTitle: mocks.terminalTitle,
		activity: mocks.activity,
		continuation: mocks.continuation,
		setAgentActivity: vi.fn(),
		accounts: mocks.accounts,
		activeAccounts: mocks.activeAccounts,
		sshHosts: mocks.sshHosts,
		project: mockedProject(agent),
		getActiveSpaceId: () => undefined,
		getProjectSshHost: () => undefined,
	}),
}));
vi.mock("@/lib/workspace/performance/workspacePerformance", () => ({
	workspacePerformance: {
		beginPaneOpen: vi.fn(),
		cancelPaneOpen: vi.fn(),
		markPaneReady: vi.fn(),
	},
}));
vi.mock("@/lib/agents/nextUpNavigation", () => ({
	revealAgent: mocks.revealAgent,
}));
vi.mock("@/lib/workspace/pane/paneTitleOverrideStore", () => ({
	applyAutomaticPaneTitle: mocks.automaticPaneTitle,
}));
vi.mock("@/lib/sessions/managed/managedConversationLaunch", () => ({
	recoverExitedManagedConversationPane: mocks.recoverExitedConversation,
}));
vi.mock("@/lib/sessions/managed/managedExactConversationResume", () => ({
	resumeExactManagedAgentPane: mocks.resumeExactConversation,
}));
// The View control's move into Chat is the request the agent's backend may
// keep for its rest (#3902).
vi.mock("@/lib/agents/agentRuntimeTransitionAction", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/agents/agentRuntimeTransitionAction")
	>()),
	transitionAgentRuntimeAtRest: mocks.moveToChat,
}));
vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	homeDir: () => new Promise<string>(() => {}),
	listConversations: mocks.listConversations,
}));

vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: (props: {
		paneApi?: { id: string };
		onSplit?: (direction: "right" | "below") => void;
		attachRecovery?: TerminalAttachRecovery;
		inputDisabled?: boolean;
		onAttachRecoveryPresentationChange?: (visible: boolean) => void;
		providerHint?: "codex" | "claude";
	}) => {
		mocks.splitHandler = props.onSplit;
		mocks.terminalProviderHints.push(props.providerHint);
		mocks.terminalInputDisabled.push(props.inputDisabled ?? false);
		mocks.terminalRecoveryPresentationChange =
			props.onAttachRecoveryPresentationChange;
		mocks.terminalAttachRecovery = props.attachRecovery;
		return (
			<div data-testid="terminal-view">
				{mocks.terminalError && (
					<StructuredTerminalRecoveryStatus
						paneId={props.paneApi?.id}
						error={mocks.terminalError}
						attachRecovery={props.attachRecovery}
					/>
				)}
				{mocks.terminalRecoveryVisible && (
					<div data-testid="structured-attach-recovery" />
				)}
			</div>
		);
	},
}));
vi.mock("@/components/panels/AgentPanelToolbarFrame", () => ({
	AgentPanelToolbarFrame: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("@/components/agents/AgentViewControl", () => ({
	AgentViewControl: ({
		port,
		disabled,
	}: {
		port: { requestChat(): Promise<unknown> };
		disabled?: boolean;
	}) => (
		<button
			type="button"
			disabled={disabled}
			onClick={() => void port.requestChat()}
		>
			profile switch
		</button>
	),
}));
vi.mock("@/components/agents/AgentCredentialSwitcher", () => ({
	AgentCredentialSwitcher: (props: {
		disabled?: boolean;
		failure?: string;
		onSwitch(accountId: string | null): void;
		currentAccount?: { id: string };
		followsGlobal?: boolean;
	}) => {
		mocks.credentialSwitcherProps = props;
		return (
		<button
			type="button"
			disabled={props.disabled}
			data-testid="credential-switch"
			data-failure={props.failure ?? ""}
			onClick={() => props.onSwitch(null)}
		>
			credential switch
		</button>
		);
	},
}));
vi.mock("@/components/agents/AgentConversationHistoryControl", () => ({
	AgentConversationHistoryControl: (props: Record<string, unknown>) => {
		mocks.historyProps = props;
		return null;
	},
}));
vi.mock("@/components/agents/AgentExitedSessionSurface", () => ({
	AgentExitedSessionSurface: (props: Record<string, unknown>) => {
		mocks.exitedProps = props;
		mocks.exitedResuming.push(Boolean(props.resuming));
		return props.structuredAttachRecoveryVisible ? null : (
			<div data-testid="agent-exited-recovery" />
		);
	},
}));
vi.mock("@/components/panels/AgentPanelWindowActions", () => ({
	AgentPanelWindowActions: () => null,
}));
vi.mock("@/components/plugins/AgentPluginClaimStatus", () => ({
	AgentPluginClaimStatus: () => null,
}));
vi.mock("@/components/agents/DelegateTaskControl", () => ({
	DelegateTaskControl: () => null,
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

function panelProps(agentId: string): AgentPanelDockProps {
	return {
		api: {
			id: `agent:${agentId}`,
			isVisible: true,
			onDidVisibilityChange: () => ({ dispose() {} }),
			title: agentId,
			close: vi.fn(),
		},
		containerApi: {},
		params: { agentRef: { agentId } },
	} as unknown as AgentPanelDockProps;
}

function launchSelection(): AgentRuntimeLaunchSelectionView {
	return {
		ownerKey: "fixture-runtime",
		loaded: false,
		hydrationError: false,
		model: null,
		effort: null,
		permissionMode: "default",
		switching: false,
		error: null,
		switchSelection: vi.fn<AgentRuntimeLaunchSelectionView["switchSelection"]>(
			async () => ({ outcome: "applied" }),
		),
		retryHydration: vi.fn(),
		dismissError: vi.fn(),
	};
}

const historyActionLease = {
	busy: false,
	async run(_target: AgentConversationTarget, action: () => Promise<void>) {
		await action();
		return true;
	},
};

function NativeAgentPanel(
	props: Omit<
		ComponentProps<typeof NativeAgentPanelImpl>,
		"historyActionLease"
	>,
) {
	return (
		<NativeAgentPanelImpl
			{...props}
			historyActionLease={historyActionLease}
		/>
	);
}

function mountedAgent(index: number): Agent {
	const id = `agent-${index}`;
	const sessionId = `session-${index}`;
	const workspaceId = `workspace-${index}`;
	return agentFixture({
		id,
		name: id,
		sessionId,
		started: true,
		runtimeBinding:
			index % 2 === 0
				? managedBindingFixture({ sessionId, workspaceId })
				: {
						schemaVersion: 1,
						runtime: "hmux_managed_v1",
						source: "ssh",
						hostId: "host-1",
						sessionId,
						workspaceId,
						createIdempotencyKey: `create-${index}`,
						commandBridgeNonce: `bridge-${index}`,
					},
	});
}

describe("NativeAgentPanel mount", () => {
	it.each(["local", "ssh"])("leaves update publication to the window when showing a status card (%s)", async (host) => {
		const agent = mountedAgent(host === "local" ? 0 : 1);
		const props = panelProps(agent.id);
		const command = {
			action: "agent_rehost", panelId: props.api.id, replyWindowLabel: "win-large-view",
		} as const;
		const view = render(<NativeAgentPanel
			agent={agent} backendManaged panelProps={props} statusCard
			launchSelection={launchSelection()} switchCredential={vi.fn()} switchToStructuredChat={vi.fn()}
		/>);
		try {
			const watch = () => agentSessionRehost.execute({ ...command, step: "watch" });
			await expect(watch()).resolves.toMatchObject({ presentation: null });
			view.unmount();
			await expect(watch()).resolves.toMatchObject({ presentation: null });
		} finally {
			await agentSessionRehost.execute({ ...command, step: "unwatch" });
		}
	});

	it.each([
		["right", 0],
		["below", 0],
		["right", 1],
		["below", 1],
	] as const)(
		"reserves a launcher for body split %s from agent %i",
		(direction, index) => {
			const previous = useStore.getState();
			const agent = mountedAgent(index);
			useStore.setState({
				agents: [agent],
				sessionCwd: { [agent.sessionId!]: "/current directory" },
			});
			const container = document.createElement("div");
			document.body.append(container);
			const api = createDockview(container, {
				createComponent: () => ({
					element: document.createElement("div"),
					init() {},
				}),
			});
			api.layout(1000, 700);
			const props = panelProps(agent.id);
			const source = api.addPanel({ id: props.api.id, component: "agent" });
			const view = render(
				<NativeAgentPanel
					agent={agent}
					backendManaged
					panelProps={{ ...props, api: source.api, containerApi: api }}
					launchSelection={launchSelection()}
					switchCredential={vi.fn()}
					switchToStructuredChat={vi.fn()}
				/>,
			);
			try {
				act(() => mocks.splitHandler?.(direction));
				expect(api.panels).toHaveLength(2);
				const launcher = api.panels.find((panel) => panel.id !== source.id)!;
				expect(launcher.toJSON().contentComponent).toBe("launcher");
				expect(launcher.params).toEqual({
					cwd: "/current directory",
					...(index === 1 ? { hostId: "host-1" } : {}),
				});
				expect(launcher.group).not.toBe(source.group);
				expect(api.getPanel(source.id)).toBe(source);
				expect(mocks.startTerminal).not.toHaveBeenCalled();
			} finally {
				view.unmount();
				api.dispose();
				container.remove();
				useStore.setState(previous);
			}
		},
	);

	beforeEach(() => {
		vi.clearAllMocks();
		mocks.splitHandler = undefined;
		// Most mounted toolbar flows exercise the Permissions pill, which only
		// Beta (pro) shows. Credential switching is also exercised in Basic.
		useStore.setState((state) => ({
			uiPrefs: { ...state.uiPrefs, interfaceMode: "pro" as const },
		}));
		mocks.terminalProviderHints.length = 0;
		mocks.terminalInputDisabled.length = 0;
		mocks.terminalRecoveryVisible = false;
		mocks.terminalError = undefined;
		mocks.terminalRecoveryPresentationChange = undefined;
		mocks.terminalAttachRecovery = undefined;
		mocks.terminalFallbackDisabled.length = 0;
		mocks.exitedResuming.length = 0;
		mocks.exitedProps = undefined;
		mocks.historyProps = undefined;
		mocks.credentialSwitcherProps = undefined;
		mocks.accounts = [];
		mocks.activeAccounts = {};
		mocks.listConversations.mockReset().mockResolvedValue([]);
		mocks.recoverExitedConversation
			.mockReset()
			.mockResolvedValue("conversation-recovered");
		mocks.resumeExactConversation.mockReset().mockResolvedValue({});
		mocks.openRemoteLogin.mockReset().mockResolvedValue(undefined);
		mocks.sshHosts = [];
		mocks.continuation = { state: "none" };
		mocks.activity = "running";
		mocks.terminalTitle = undefined;
		mocks.projectOverride = null;
		mocks.ensureLocal.mockResolvedValue(undefined);
		mocks.ensureRemote.mockResolvedValue(false);
		mocks.workflowInspect.mockResolvedValue(undefined);
		mocks.workflowRebind.mockResolvedValue(undefined);
		mocks.inspectExact.mockImplementation(
			async (target: { sessionId: string; workspaceId: string }) => ({
				...target,
				sessionName: target.sessionId,
				sessionClass: "managed",
				lifecycle: "ready",
				health: "current_healthy",
				terminalEpoch: "terminal-1",
				outputSeq: "0",
				capabilities: [],
			}),
		);
	});

	it("keeps a running Gemini pane interactive beside its offer and removes the offer on exit", async () => {
		const agent = { ...mountedAgent(0), provider: "gemini" as const };
		const props = panelProps(agent.id);
		const pane = () => (
			<NativeAgentPanel
				agent={agent} backendManaged panelProps={props}
				launchSelection={launchSelection()} switchCredential={vi.fn()} switchToStructuredChat={vi.fn()}
			/>
		);
		const view = render(pane());
		const label = t("agents.geminiExtension.install");
		expect(await screen.findByText(label)).toBeTruthy();
		expect(screen.getByTestId("terminal-view")).toBeTruthy();
		expect(mocks.terminalInputDisabled[mocks.terminalInputDisabled.length - 1]).toBe(false);
		mocks.activity = "exited";
		view.rerender(pane());
		expect(screen.queryByText(label)).toBeNull();
	});

	it("keeps a launch replacement's exited source out of recovery until settlement", () => {
		mocks.terminalError = "session_exited";
		const agent = { ...mountedAgent(0), conversationId: "conversation-exact" };
		const props = {
			agent,
			backendManaged: true,
			panelProps: panelProps(agent.id),
			switchCredential: vi.fn(),
			switchToStructuredChat: vi.fn(),
		};
		const view = render(
			<NativeAgentPanel
				{...props}
				launchSelection={{ ...launchSelection(), switching: true }}
			/>,
		);
		const terminal = screen.getByTestId("terminal-view");
		expect(screen.queryByText(t("terminal.recovery.title"))).toBeNull();
		expect(paneActionSnapshot(`agent:${agent.id}`)?.actions).not.toContain(
			"resume",
		);
		view.rerender(
			<NativeAgentPanel {...props} launchSelection={launchSelection()} />,
		);
		expect(screen.getByTestId("terminal-view")).toBe(terminal);
		expect(paneActionSnapshot(`agent:${agent.id}`)?.actions).toContain(
			"resume",
		);
	});

	it("keeps the terminal mounted through credential replacement and restores a settled failure", async () => {
		useStore.setState((state) => ({
			accounts: [],
			uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" },
		}));
		let reject!: (error: Error) => void;
		const switchCredential = vi.fn(
			() =>
				new Promise<AgentCredentialTransitionResult>((_resolve, fail) => {
					reject = fail;
				}),
		);
		const agent = { ...mountedAgent(0), conversationId: "conversation-exact" };
		const props = {
			agent,
			backendManaged: true,
			panelProps: panelProps(agent.id),
			switchCredential,
			switchToStructuredChat: vi.fn(),
			launchSelection: launchSelection(),
		};
		const view = render(<NativeAgentPanel {...props} />);
		const terminal = screen.getByTestId("terminal-view");
		fireEvent.click(screen.getByTestId("credential-switch"));
		mocks.terminalError = "session_exited";
		view.rerender(<NativeAgentPanel {...props} />);
		expect(switchCredential).toHaveBeenCalledOnce();
		expect(paneActionSnapshot(`agent:${agent.id}`)?.actions).not.toContain(
			"resume",
		);
		expect(screen.getByTestId("terminal-view")).toBe(terminal);
		await act(async () => reject(new Error("replacement failed")));
		expect(paneActionSnapshot(`agent:${agent.id}`)?.actions).toContain(
			"resume",
		);
		expect(
			screen.getByTestId("credential-switch").getAttribute("data-failure"),
		).toBe("replacement failed");
	});

	it.each([true, false])("keeps terminal input live until exit with applying=%s", (applying) => {
		const agent = mountedAgent(0);
		useStore.setState({
			agentRuntimeLaunchPresentation: {
				[agent.id]: {
					ownerKey: agentRuntimePresentationOwnerKey(agent),
					routeAuthority: testDureBackendRouteAuthority("local", "gen-1"),
					selectionRevision: 1,
					launchSelection: { model: null, effort: null, permissionMode: "default" },
					pendingNativeRehost: applying
						? { state: "applying", operationId: "held" }
						: { state: "unavailable" },
				},
			},
		});
		const props = {
			agent,
			backendManaged: true,
			panelProps: panelProps(agent.id),
			launchSelection: launchSelection(),
			switchCredential: vi.fn(),
			switchToStructuredChat: vi.fn(),
		};
		const view = render(<NativeAgentPanel {...props} />);
		const terminal = screen.getByTestId("terminal-view");
		expect(mocks.terminalInputDisabled[mocks.terminalInputDisabled.length - 1]).toBe(false);
		mocks.activity = "exited";
		view.rerender(<NativeAgentPanel {...props} />);
		expect(screen.getByTestId("terminal-view")).toBe(terminal);
		expect(mocks.terminalInputDisabled[mocks.terminalInputDisabled.length - 1]).toBe(true);
		expect(mocks.terminalAttachRecovery?.transitioning).toBe(applying);
		// Ctrl+C must not swap the pane for a shell while a restart is held.
		expect(mocks.terminalFallbackDisabled[mocks.terminalFallbackDisabled.length - 1]).toBe(applying);
		view.unmount();
		useStore.setState({ agentRuntimeLaunchPresentation: {} });
	});

	it("disables terminal input on exit and restores it with the live lifecycle", () => {
		const agent = mountedAgent(0);
		const props = {
			agent,
			backendManaged: true,
			panelProps: panelProps(agent.id),
			launchSelection: launchSelection(),
			switchCredential: vi.fn(),
			switchToStructuredChat: vi.fn(),
		};
		const view = render(<NativeAgentPanel {...props} />);
		expect(mocks.terminalInputDisabled[mocks.terminalInputDisabled.length - 1]).toBe(false);
		mocks.activity = "exited";
		view.rerender(<NativeAgentPanel {...props} />);
		expect(mocks.terminalInputDisabled[mocks.terminalInputDisabled.length - 1]).toBe(true);
		mocks.activity = "running";
		view.rerender(<NativeAgentPanel {...props} />);
		expect(mocks.terminalInputDisabled[mocks.terminalInputDisabled.length - 1]).toBe(false);
	});

	it("renders one canonical recovery surface for an exited dead attach", () => {
		mocks.activity = "exited";
		mocks.terminalRecoveryVisible = true;
		const agent = {
			...mountedAgent(0),
			conversationId: "conversation-exact",
		};

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		act(() => mocks.terminalRecoveryPresentationChange?.(true));

		expect(screen.getByTestId("structured-attach-recovery")).toBeTruthy();
		expect(screen.queryByTestId("agent-exited-recovery")).toBeNull();

		mocks.terminalRecoveryVisible = false;
		act(() => mocks.terminalRecoveryPresentationChange?.(false));
		expect(screen.queryByTestId("structured-attach-recovery")).toBeNull();
		expect(screen.getByTestId("agent-exited-recovery")).toBeTruthy();
	});

	it("wires collision-safe worktree recreation into exact attach recovery", () => {
		const agent = {
			...mountedAgent(0),
			branch: "agent/codex-pane",
			worktreePath: "/repo/.worktrees/codex-pane",
			conversationId: "conversation-exact",
		};

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		expect(mocks.terminalAttachRecovery?.worktree).toEqual(
			expect.objectContaining({
				path: agent.worktreePath,
				branch: agent.branch,
			}),
		);
		expect(mocks.terminalAttachRecovery?.resume).toEqual(expect.any(Function));
		expect(mocks.exitedProps?.attachRecovery).toBe(
			mocks.terminalAttachRecovery,
		);
		expect(mocks.terminalAttachRecovery?.intent).toBe("resume");
		// Mount and attach are projections only. A failed attach must leave the
		// exact Resume action available without starting a replacement Host.
		expect(mocks.terminalAttachRecovery?.automatic).not.toBe(true);
	});

	it("points an exited pane at the running Agent that continues its conversation", () => {
		mocks.activity = "exited";
		const agent = { ...mountedAgent(0), conversationId: "conversation-exact" };
		const panel = () => (
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>
		);
		const view = render(panel());
		expect(mocks.terminalAttachRecovery?.continuation).toBeUndefined();

		// Nothing to resume is offered before the other Host has answered.
		mocks.continuation = { state: "checking" };
		view.rerender(panel());
		expect(mocks.terminalAttachRecovery?.checkingContinuation).toBe(true);

		mocks.continuation = { state: "named", agentId: "agent-2", name: "Resumed" };
		view.rerender(panel());
		expect(mocks.terminalAttachRecovery?.continuation?.agentName).toBe("Resumed");
		mocks.terminalAttachRecovery?.continuation?.show();
		expect(mocks.revealAgent).toHaveBeenCalledWith("agent-2");
	});

	it("presents an exited Agent without an exact conversation as a fresh start", () => {
		mocks.activity = "exited";
		const agent = mountedAgent(0);

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		expect(mocks.terminalAttachRecovery?.intent).toBe("start_fresh");
		expect(mocks.exitedProps?.attachRecovery).toBe(
			mocks.terminalAttachRecovery,
		);
	});

	it("gives a refused remote start the question about its server sign-in, and opens no login itself", async () => {
		const account = {
			id: "account-remote", provider: "codex" as const,
			name: "Remote account", dir: "/credentials/codex-remote",
		};
		const agent = {
			...mountedAgent(1), provider: "codex" as const, credentialId: account.id,
		};
		mocks.accounts = [account];
		mocks.sshHosts = [{
			id: "host-1", name: "Remote", host: "remote.example.test",
			port: 22, user: "dev", auth: "auto",
		}];
		mocks.projectOverride = {
			id: agent.projectId, name: "Remote project", path: agent.worktreePath,
			kind: "ssh", sshHostId: "host-1", isRepo: false,
		};
		const failure = new ServerSignInNeededError("Remote account", "Remote");
		mocks.recoverExitedConversation.mockRejectedValueOnce(failure);
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged={false}
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		expect(mocks.openRemoteLogin).not.toHaveBeenCalled();
		const action = mocks.terminalAttachRecovery!;
		expect(action.intent).toBe("start_fresh");
		await act(async () => {
			await expect(action.resume()).rejects.toBe(failure);
		});
		expect(action.askServerSignIn).toBeTypeOf("function");
		expect(mocks.openRemoteLogin).not.toHaveBeenCalled();
		expect(mocks.recoverExitedConversation).toHaveBeenCalledOnce();
		await act(async () => { await action.resume(); });
		expect(mocks.recoverExitedConversation).toHaveBeenLastCalledWith({
			agentId: agent.id, panelId: `agent:${agent.id}`, target: { kind: "fresh" },
		});
		expect(mocks.recoverExitedConversation).toHaveBeenCalledTimes(2);
		expect(mocks.openRemoteLogin).not.toHaveBeenCalled();
	});

	afterEach(() => {
		cleanup();
		vi.unstubAllEnvs();
	});

	function renderRemoteAgent(agent: Agent) {
		const account = {
			id: "account-remote", provider: agent.provider as "codex",
			name: "Remote account", dir: "/credentials/codex-remote",
		};
		mocks.accounts = [account];
		mocks.sshHosts = [{
			id: "host-1", name: "Remote", host: "remote.example.test",
			port: 22, user: "dev", auth: "auto",
		}];
		mocks.projectOverride = {
			id: agent.projectId, name: "Remote project", path: agent.worktreePath,
			kind: "ssh", sshHostId: "host-1", isRepo: false,
		};
		useStore.setState({ agents: [agent] });
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged={false}
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		return account;
	}

	it("gives Reconnect the start of an SSH session that was never created, and starts nothing on mount", async () => {
		const agent = { ...mountedAgent(1), provider: "codex" as const };
		renderRemoteAgent(agent);
		const startSession = mocks.terminalAttachRecovery?.startSession;
		expect(startSession).toBeTypeOf("function");
		expect(mocks.ensureRemote).not.toHaveBeenCalled();

		mocks.ensureRemote.mockResolvedValueOnce({ agent });
		await act(async () => {
			await expect(startSession?.()).resolves.toBe(true);
		});
		expect(mocks.ensureRemote).toHaveBeenCalledExactlyOnceWith(agent, {
			columns: 120,
			rows: 30,
		});
		expect(mocks.openRemoteLogin).not.toHaveBeenCalled();
	});

	it("starts a fork that already has its conversation's ID, instead of resuming a conversation nobody wrote yet", async () => {
		const agent = {
			...mountedAgent(0),
			provider: "grok" as const,
			conversationId: "conversation-of-the-fork",
			pendingCmd: "grok --resume source --fork-session",
		};
		useStore.setState({ agents: [agent] });
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged={false}
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		mocks.ensureLocal.mockResolvedValueOnce({
			agent,
			session: { sessionId: agent.sessionId, workspaceId: agent.projectId },
			idempotencyKey: agent.id,
		});
		await act(async () => {
			await mocks.terminalAttachRecovery?.resume();
		});
		expect(mocks.ensureLocal).toHaveBeenCalledOnce();
		expect(mocks.ensureLocal.mock.calls[0]?.[0]).toMatchObject({
			pendingCmd: agent.pendingCmd,
		});
	});

	it("leaves that start's missing server sign-in for the pane to ask about", async () => {
		const created = mountedAgent(1);
		const agent = {
			...created, provider: "codex" as const, credentialId: "account-remote",
		};
		renderRemoteAgent(agent);
		const required = new ServerSignInNeededError("Remote account", "Remote");
		mocks.ensureRemote.mockRejectedValueOnce(required);

		await act(async () => {
			await expect(
				mocks.terminalAttachRecovery?.startSession?.(),
			).rejects.toBe(required);
		});
		expect(mocks.terminalAttachRecovery?.askServerSignIn).toBeTypeOf("function");
		expect(mocks.openRemoteLogin).not.toHaveBeenCalled();
	});

	it.each([
		[
			"a local Agent whose session was created",
			{
				...mountedAgent(0),
				runtimeBinding: managedBindingFixture({ sessionId: "session-0", workspaceId: "workspace-0", stopFence: stopFenceFixture() }),
			},
		],
		[
			"an SSH Agent whose session was created",
			(() => {
				const agent = mountedAgent(1);
				return agent.runtimeBinding?.source === "ssh"
					? { ...agent, runtimeBinding: { ...agent.runtimeBinding, stopFence: stopFenceFixture() } }
					: agent;
			})(),
		],
	])("gives Reconnect no start for %s", (_name, agent) => {
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged={false}
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		expect(mocks.terminalAttachRecovery).toBeDefined();
		expect(mocks.terminalAttachRecovery?.startSession).toBeUndefined();
	});

	// Counts calls, not time: 32 panes take seconds on a busy machine.
	it("direct-attaches 32 local and SSH panes without runtime preflight", { timeout: 30_000 }, () => {
		const agents = Array.from({ length: 32 }, (_, index) =>
			mountedAgent(index),
		);

		render(
			agents.map((agent) => (
				<NativeAgentPanel
					key={agent.id}
					agent={agent}
					backendManaged={false}
					panelProps={panelProps(agent.id)}
					launchSelection={launchSelection()}
					switchCredential={vi.fn()}
					switchToStructuredChat={vi.fn()}
				/>
			)),
		);

		expect(mocks.terminalProviderHints).toEqual(
			agents.map((agent) => agent.provider),
		);
		expect(mocks.inspectExact).not.toHaveBeenCalled();
		expect(mocks.ensureLocal).not.toHaveBeenCalled();
		expect(mocks.ensureRemote).not.toHaveBeenCalled();
		expect(mocks.workflowInspect).not.toHaveBeenCalled();
		expect(mocks.workflowRebind).not.toHaveBeenCalled();
		expect(mocks.providerInputInspect).not.toHaveBeenCalled();
	});

	it("uses the live terminal title as the native Agent Dockview title", () => {
		const agent = mountedAgent(0);
		const props = panelProps(agent.id);
		mocks.terminalTitle = "Review authentication flow";

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={props}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		expect(mocks.automaticPaneTitle).toHaveBeenLastCalledWith(
			props.api,
			"Review authentication flow",
		);
	});

	it("uses the provider conversation title as the native Agent Dockview title", () => {
		const agent = {
			...mountedAgent(0),
			name: "codex-10",
			displayName: "codex-10",
			conversationId: "thread-native-title",
		};
		const props = panelProps(agent.id);
		publishConversationTitle(agent.id, "clean code");

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={props}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		expect(mocks.automaticPaneTitle).toHaveBeenLastCalledWith(
			props.api,
			"clean code",
		);
	});

	it("keeps an explicit Agent display name ahead of the terminal title", () => {
		const agent = { ...mountedAgent(0), displayName: "fix-uiux" };
		const props = panelProps(agent.id);
		mocks.terminalTitle = "Review authentication flow";

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={props}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		expect(mocks.automaticPaneTitle).toHaveBeenLastCalledWith(
			props.api,
			"fix-uiux",
		);
	});

	it("keeps Pro toolbar actions selectable in development", () => {
		const agent = mountedAgent(0);

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		expect(
			screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }),
		).toBeTruthy();
		expect(
			screen.getByRole("combobox", { name: t("agents.chat.effortLabel") }),
		).toBeTruthy();
		expect(
			screen.getByRole("combobox", { name: t("agents.chat.permissionLabel") }),
		).toBeTruthy();
	});

	it("keeps Pro toolbar actions folded when a Basic-only build receives direct store pro", () => {
		vi.stubEnv("VITE_DURE_INTERFACE_MODE_POLICY", "basic-only");
		const agent = mountedAgent(0);

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		// Model and Effort are Basic controls (#1977); Permissions stays Pro.
		expect(
			screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }),
		).toBeTruthy();
		expect(
			screen.getByRole("combobox", { name: t("agents.chat.effortLabel") }),
		).toBeTruthy();
		expect(
			screen.queryByRole("combobox", {
				name: t("agents.chat.permissionLabel"),
			}),
		).toBeNull();
	});

	it("does not require legacy conversation identity for a structured credential action", () => {
		const agent = mountedAgent(0);

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		expect(
			(screen.getByTestId("credential-switch") as HTMLButtonElement).disabled,
		).toBe(false);
	});

	it("signs in, and lists the conversations of, the account a login registered under its folder's name is (#3930)", async () => {
		const account = {
			id: "account-work",
			provider: "codex" as const,
			name: "Work",
			dir: "/home/user/.dure/accounts/codex-work",
		};
		mocks.accounts = [account];
		const agent = {
			...mountedAgent(0),
			provider: "codex" as const,
			executionProfile: {
				kind: "credential_reference" as const,
				reference_id: "codex-work",
				credential_generation: "generation-work",
			},
		};
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		const signIn = mocks.terminalAttachRecovery?.signIn;
		expect(signIn?.accountName).toBe("Work");
		act(() => signIn?.signIn?.());
		expect(mocks.openCommandTerminalOn).toHaveBeenCalledWith(
			expect.anything(),
			expect.objectContaining({
				command: expect.stringContaining(account.dir),
			}),
		);

		const onLoad = mocks.historyProps?.onLoad as (() => unknown) | undefined;
		await act(async () => onLoad?.());
		expect(mocks.listConversations).toHaveBeenCalledWith(
			agent.worktreePath,
			agent.provider,
			{ referenceId: "codex-work", directory: account.dir },
		);
	});

	it("loads terminal Recent Work from the committed credential profile", async () => {
		const account = {
			id: "account-work",
			provider: "codex" as const,
			name: "Work",
			dir: "/home/user/.dure/accounts/codex-work",
		};
		mocks.accounts = [account];
		const agent = {
			...mountedAgent(0),
			credentialId: "stale-account-id",
			executionProfile: {
				kind: "credential_reference" as const,
				reference_id: account.id,
				credential_generation: "generation-work",
			},
		};

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		const onLoad = mocks.historyProps?.onLoad;
		if (typeof onLoad !== "function") {
			throw new Error("history control did not expose a load callback");
		}
		await act(async () => onLoad());

		expect(mocks.listConversations).toHaveBeenCalledWith(
			agent.worktreePath,
			agent.provider,
			{ referenceId: account.id, directory: account.dir },
		);
	});

	it("projects the committed runtime credential after the global account changes", async () => {
		const accountA = {
			id: "account-a",
			provider: "codex" as const,
			name: "A",
			dir: "/home/user/.dure/accounts/codex-a",
		};
		const accountB = {
			id: "account-b",
			provider: "codex" as const,
			name: "B",
			dir: "/home/user/.dure/accounts/codex-b",
		};
		mocks.accounts = [accountA, accountB];
		mocks.activeAccounts = { codex: accountB.id };
		const agent = {
			...mountedAgent(0),
			accountId: undefined,
			executionProfile: {
				kind: "credential_reference" as const,
				reference_id: accountA.id,
				credential_generation: "generation-a",
			},
		};
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		expect(mocks.credentialSwitcherProps?.currentAccount).toBe(accountA);
		expect(mocks.credentialSwitcherProps?.followsGlobal).toBe(false);
		// The move names no account: the agent's backend keeps the login the
		// agent runs on.
		fireEvent.click(screen.getByRole("button", { name: "profile switch" }));
		await waitFor(() =>
			expect(mocks.moveToChat).toHaveBeenCalledWith({
				agentId: agent.id,
				edit: { chat: true },
			}),
		);
	});

	// A change the agent's backend keeps is no intent of this app: the pane's
	// account control asks that backend, as every other surface does (#3902).
	it("applies and cancels a waiting account change by asking the agent's backend", async () => {
		const agent = {
			...mountedAgent(0),
			atRest: {
				changeId: "change-1",
				askedRevision: 2,
				choice: { account: { id: "account-b" } },
				askedAtMs: 1_000,
				deadlineMs: 2_000,
			},
		};
		useStore.setState({ agents: [agent] });
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		const control = mocks.credentialSwitcherProps as {
			pending?: { targetCredentialId: string | null };
			onApplyNow(): void;
			onCancel(): void;
		};
		expect(control.pending?.targetCredentialId).toBe("account-b");

		control.onCancel();
		await waitFor(() =>
			expect(mocks.moveToChat).toHaveBeenCalledWith({
				agentId: agent.id,
				edit: { account: "drop" },
			}),
		);
		control.onApplyNow();
		await waitFor(() =>
			expect(mocks.moveToChat).toHaveBeenCalledWith({
				agentId: agent.id,
				edit: {},
				now: true,
			}),
		);
	});

	it("clears a transient Recent Work error after a successful retry", async () => {
		mocks.listConversations
			.mockRejectedValueOnce(new Error("history temporarily unavailable"))
			.mockResolvedValueOnce([]);
		const agent = mountedAgent(0);
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		const firstLoad = mocks.historyProps?.onLoad;
		if (typeof firstLoad !== "function") {
			throw new Error("history control did not expose a load callback");
		}
		act(() => firstLoad());
		expect((await screen.findByRole("alert")).textContent).toContain(
			"history temporarily unavailable",
		);

		const retry = mocks.historyProps?.onLoad;
		if (typeof retry !== "function") {
			throw new Error("history control did not expose a retry callback");
		}
		act(() => retry());
		await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
	});

	it("keeps the newest Recent Work result when an older request fails late", async () => {
		let rejectFirst: (error: Error) => void;
		let resolveSecond: (
			value: Array<{ id: string; title: string; mtime: number }>,
		) => void;
		const first = new Promise<never>((_, reject) => {
			rejectFirst = reject;
		});
		const second = new Promise<
			Array<{ id: string; title: string; mtime: number }>
		>((resolve) => {
			resolveSecond = resolve;
		});
		mocks.listConversations
			.mockReturnValueOnce(first)
			.mockReturnValueOnce(second);
		const agent = mountedAgent(0);
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		const onLoad = mocks.historyProps?.onLoad;
		if (typeof onLoad !== "function") {
			throw new Error("history control did not expose a load callback");
		}
		act(() => {
			onLoad();
			onLoad();
		});
		await act(async () => {
			resolveSecond!([{ id: "newest", title: "Newest", mtime: 2 }]);
			await second;
		});
		await waitFor(() =>
			expect(mocks.historyProps?.conversations).toEqual([
				{ id: "newest", title: "Newest", mtime: 2 },
			]),
		);

		await act(async () => {
			rejectFirst!(new Error("stale history failure"));
			await first.catch(() => undefined);
		});
		expect(mocks.historyProps?.conversations).toEqual([
			{ id: "newest", title: "Newest", mtime: 2 },
		]);
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("lets the user dismiss a terminal conversation-history error", async () => {
		const agent = mountedAgent(0);
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		const onError = mocks.historyProps?.onError;
		if (typeof onError !== "function") {
			throw new Error("history control did not expose an error callback");
		}
		act(() => onError("history launch failed"));

		expect(screen.getByRole("alert").textContent).toContain(
			"history launch failed",
		);
		fireEvent.click(
			screen.getByRole("button", { name: t("common.close") }),
		);
		await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
	});

	it("hides managed launch actions from a standalone Hmux pane", () => {
		const agent = agentFixture({
			id: "standalone-agent",
			name: "standalone-agent",
			sessionId: "standalone-session",
			started: true,
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_standalone_v1",
				source: "local",
				hostId: "local",
				sessionId: "standalone-session",
				workspaceId: "standalone-workspace",
			},
		});

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged={false}
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		expect(
			screen.queryByRole("combobox", { name: t("agents.chat.modelLabel") }),
		).toBeNull();
		expect(
			screen.queryByRole("combobox", { name: t("agents.chat.effortLabel") }),
		).toBeNull();
		expect(
			screen.queryByRole("combobox", { name: t("agents.chat.permissionLabel") }),
		).toBeNull();
	});

	it("serializes credential and profile actions behind a launch replacement", () => {
		const agent = {
			...mountedAgent(0),
			conversationId: "conversation-0",
		};

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={{ ...launchSelection(), switching: true }}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		expect(
			(
				screen.getByRole("button", {
					name: "credential switch",
				}) as HTMLButtonElement
			).disabled,
		).toBe(true);
		expect(
			(
				screen.getByRole("button", {
					name: "profile switch",
				}) as HTMLButtonElement
			).disabled,
		).toBe(true);
		expect(
			mocks.terminalInputDisabled[mocks.terminalInputDisabled.length - 1],
		).toBe(true);
		expect(
			mocks.terminalFallbackDisabled[mocks.terminalFallbackDisabled.length - 1],
		).toBe(true);
		expect(mocks.exitedResuming[mocks.exitedResuming.length - 1]).toBe(true);
	});

	it("attempts exact Resume before loading historical conversations", async () => {
		let resolveRecovery!: () => void;
		const recovery = new Promise<void>((resolve) => {
			resolveRecovery = () => resolve();
		});
		mocks.activity = "exited";
		mocks.resumeExactConversation.mockReturnValueOnce(recovery);
		const agent = {
			...mountedAgent(0),
			conversationId: "conversation-exact",
		};

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		const attachRecovery = mocks.exitedProps
			?.attachRecovery as TerminalAttachRecovery;
		if (!attachRecovery) {
			throw new Error("exited surface did not expose attach recovery");
		}
		let resumePromise: Promise<unknown> | undefined;
		act(() => {
			resumePromise = attachRecovery.resume();
		});

		await waitFor(() => {
			expect(mocks.exitedProps?.resuming).toBe(true);
			expect(mocks.credentialSwitcherProps?.disabled).toBe(true);
			expect(
				(screen.getByRole("button", { name: "profile switch" }) as HTMLButtonElement)
					.disabled,
			).toBe(true);
		});
		expect(mocks.listConversations).not.toHaveBeenCalled();
		expect(mocks.resumeExactConversation).toHaveBeenCalledWith(
			agent.id,
			`agent:${agent.id}`,
			"conversation-exact",
			undefined,
		);

		resolveRecovery();
		await act(async () => {
			await resumePromise;
		});
		expect(mocks.exitedProps?.resuming).toBe(false);
	});

	it("does not cancel an attempted Resume when the UI runtime owner changes", async () => {
		let resolveRecovery!: () => void;
		const recovery = new Promise<void>((resolve) => {
			resolveRecovery = () => resolve();
		});
		mocks.activity = "exited";
		mocks.resumeExactConversation.mockReturnValueOnce(recovery);
		const agent = {
			...mountedAgent(0),
			conversationId: "conversation-exact",
		};
		const rendered = render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		const attachRecovery = mocks.exitedProps
			?.attachRecovery as TerminalAttachRecovery;
		if (!attachRecovery) {
			throw new Error("exited surface did not expose attach recovery");
		}
		let resumePromise!: Promise<unknown>;
		act(() => {
			resumePromise = attachRecovery.resume();
		});
		await waitFor(() =>
			expect(mocks.resumeExactConversation).toHaveBeenCalledOnce(),
		);

		const replacementSessionId = `${agent.sessionId}-credential-replacement`;
		const replacement = {
			...agent,
			sessionId: replacementSessionId,
			executionProfile: { kind: "provider_default" as const },
			runtimeBinding: {
				...agent.runtimeBinding!,
				sessionId: replacementSessionId,
			},
		};
		rendered.rerender(
			<NativeAgentPanel
				agent={replacement}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		resolveRecovery();
		await expect(resumePromise).resolves.toBeUndefined();
		expect(mocks.listConversations).not.toHaveBeenCalled();
	});

	it("drops a late credential failure after the native runtime is replaced", async () => {
		const agent = {
			...mountedAgent(0),
			conversationId: "conversation-0",
		};
		const rejectSwitches: Array<(error: Error) => void> = [];
		const switchCredential = vi.fn(
			() =>
				new Promise<AgentCredentialTransitionResult>((_, reject) => {
					rejectSwitches.push(reject);
				}),
		);
		const rendered = render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={switchCredential}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		fireEvent.click(screen.getByTestId("credential-switch"));
		expect(switchCredential).toHaveBeenCalledWith(agent.id, null, undefined);

		const replacementSessionId = `${agent.sessionId}-replacement`;
		const replacement = {
			...agent,
			sessionId: replacementSessionId,
			runtimeBinding: {
				...agent.runtimeBinding!,
				sessionId: replacementSessionId,
			},
		};
		rendered.rerender(
			<NativeAgentPanel
				agent={replacement}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={switchCredential}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		const credentialSwitch = () =>
			screen.getByTestId("credential-switch") as HTMLButtonElement;
		expect(credentialSwitch().disabled).toBe(false);
		fireEvent.click(credentialSwitch());
		expect(switchCredential).toHaveBeenCalledTimes(2);
		expect(credentialSwitch().disabled).toBe(true);
		await act(async () => {
			rejectSwitches[0]?.(new Error("stale credential failure"));
			await Promise.resolve();
		});

		expect(credentialSwitch().disabled).toBe(true);
		expect(credentialSwitch().dataset.failure).toBe("");
		await act(async () => {
			rejectSwitches[1]?.(new Error("current credential failure"));
			await Promise.resolve();
		});
		expect(credentialSwitch().disabled).toBe(false);
		expect(credentialSwitch().dataset.failure).toContain(
			"current credential failure",
		);
	});

	it("exposes and completes the Chat action while cached project routing is absent", async () => {
		const agent = mountedAgent(0);
		mocks.projectOverride = undefined;

		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);

		fireEvent.click(screen.getByRole("button", { name: "profile switch" }));

		await waitFor(() =>
			expect(mocks.moveToChat).toHaveBeenCalledWith({
				agentId: agent.id,
				edit: { chat: true },
			}),
		);
	});

	it("shows the status card instead of the toolbar and terminal while crowded, and returns the terminal when larger", () => {
		useStore.setState((state) => ({
			uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" as const },
		}));
		const agent = mountedAgent(0);
		const props = {
			agent,
			backendManaged: true,
			panelProps: panelProps(agent.id),
			launchSelection: launchSelection(),
			switchCredential: vi.fn(),
			switchToStructuredChat: vi.fn(),
		};
		const view = render(<NativeAgentPanel {...props} statusCard />);

		expect(screen.getByTestId("agent-status-card").getAttribute("data-view")).toBe(
			"terminal",
		);
		// No terminal surface: its presentation is released, so this pane no
		// longer sizes the PTY for the large window or the phone.
		expect(screen.queryByTestId("terminal-view")).toBeNull();
		expect(screen.queryByTestId("credential-switch")).toBeNull();
		// Exit recovery stays a panel concern, but a card has one message: it
		// is the card's own, in place of its usual line, and never a cover.
		expect(screen.getAllByTestId("agent-exited-recovery")).toHaveLength(1);
		expect(
			screen
				.getByTestId("agent-status-card")
				.contains(screen.getByTestId("agent-exited-recovery")),
		).toBe(true);
		expect(mocks.exitedProps).toMatchObject({ placement: "card" });
		expect(mocks.exitedProps?.fallback).toBeTruthy();
		// The pane menu's history entry still has its control to open.
		expect(mocks.historyProps?.panelId).toBe(`agent:${agent.id}`);
		// A card paints no terminal, so it never opens a pane-open sample.
		expect(workspacePerformance.beginPaneOpen).not.toHaveBeenCalled();

		view.rerender(<NativeAgentPanel {...props} statusCard={false} />);
		expect(screen.queryByTestId("agent-status-card")).toBeNull();
		expect(screen.getAllByTestId("agent-exited-recovery")).toHaveLength(1);
		expect(mocks.exitedProps?.placement).toBeUndefined();
		expect(screen.getByTestId("terminal-view")).toBeTruthy();
		expect(screen.getByTestId("credential-switch")).toBeTruthy();
		expect(workspacePerformance.beginPaneOpen).toHaveBeenCalledOnce();
	});

	it("keeps a request to choose the conversation while the pane turns from its card to its terminal", () => {
		const agent = mountedAgent(0);
		const props = {
			agent,
			backendManaged: true,
			panelProps: panelProps(agent.id),
			launchSelection: launchSelection(),
			switchCredential: vi.fn(),
			switchToStructuredChat: vi.fn(),
		};
		const request = () =>
			mocks.exitedProps?.recoveryRequest as ManagedRecoveryRequest;
		const view = render(<NativeAgentPanel {...props} statusCard />);
		expect(request().requested).toBe(false);
		act(() => requestManagedRecovery(`agent:${agent.id}`));
		expect(request().requested).toBe(true);
		view.rerender(<NativeAgentPanel {...props} statusCard={false} />);
		expect(request().requested).toBe(true);
		act(() => request().clear());
		expect(request().requested).toBe(false);
	});

	it("drops what its health said about a session the card no longer presents", () => {
		const agent = mountedAgent(0);
		const healthId = hmuxPaneHealthId(undefined, `agent:${agent.id}`);
		const card = (runtimeBinding: Agent["runtimeBinding"]) => (
			<NativeAgentPanel
				agent={{ ...agent, runtimeBinding }}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				statusCard
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>
		);
		const view = render(card(agent.runtimeBinding));
		act(() => beginHmuxPaneRecovery(healthId, "reboot").fail("refused"));
		view.rerender(card(agent.runtimeBinding && { ...agent.runtimeBinding }));
		expect(getHmuxPaneHealth(healthId)?.state).toBe("error");

		// The person resumed it: a card attaches no terminal that would say so.
		view.rerender(card(managedBindingFixture({ sessionId: "resumed" })));
		expect(getHmuxPaneHealth(healthId)).toBeUndefined();
	});

	it("goes on saying a recovery is under way until the card presents its session", () => {
		const agent = mountedAgent(0);
		const healthId = hmuxPaneHealthId(undefined, `agent:${agent.id}`);
		const card = (runtimeBinding: Agent["runtimeBinding"], small = true) => (
			<NativeAgentPanel
				agent={{ ...agent, runtimeBinding }}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				statusCard={small}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>
		);
		const says = () => getHmuxPaneHealth(healthId)?.state;
		const view = render(card(agent.runtimeBinding));
		act(() =>
			beginHmuxPaneRecovery(healthId, "reboot").restoredElsewhere(60_000),
		);
		view.rerender(card(agent.runtimeBinding && { ...agent.runtimeBinding }));
		expect(says()).toBe("recovering");
		// Someone enlarges the pane to look, and makes it small again.
		view.rerender(card(agent.runtimeBinding, false));
		expect(says()).toBe("recovering");
		view.rerender(card(agent.runtimeBinding));
		expect(says()).toBe("recovering");
		view.rerender(card(managedBindingFixture({ sessionId: "recovered" })));
		expect(says()).toBeUndefined();

		// The card may present it before it hears that the recovery is over.
		const next = beginHmuxPaneRecovery(healthId, "reboot");
		view.rerender(card(managedBindingFixture({ sessionId: "recovered-again" })));
		expect(says()).toBe("recovering");
		act(() => next.restoredElsewhere(60_000));
		expect(says()).toBeUndefined();
	});

	it("keeps a running recovery while the pane turns from its card to its terminal", () => {
		const agent = mountedAgent(0);
		const healthId = hmuxPaneHealthId(undefined, `agent:${agent.id}`);
		const props = {
			agent,
			backendManaged: true,
			panelProps: panelProps(agent.id),
			launchSelection: launchSelection(),
			switchCredential: vi.fn(),
			switchToStructuredChat: vi.fn(),
		};
		const view = render(<NativeAgentPanel {...props} statusCard />);
		const recovery = beginHmuxPaneRecovery(healthId, "restore_all");
		view.rerender(<NativeAgentPanel {...props} statusCard={false} />);
		expect(getHmuxPaneHealth(healthId)?.state).toBe("recovering");
		recovery.fail("restore_all_failed");
		expect(getHmuxPaneHealth(healthId)).toMatchObject({
			state: "error",
			reason: "restore_all_failed",
		});
		view.unmount();
	});

	it("answers pane state from its status card, and gives way to the terminal's own status", async () => {
		const agent = mountedAgent(0);
		const paneId = `agent:${agent.id}`;
		const props = {
			agent,
			backendManaged: true,
			panelProps: panelProps(agent.id),
			launchSelection: launchSelection(),
			switchCredential: vi.fn(),
			switchToStructuredChat: vi.fn().mockResolvedValue(undefined),
		};
		const view = render(<NativeAgentPanel {...props} statusCard />);

		// `dure client pane state` reads this snapshot; before the panel owned a
		// status it answered pane_not_found for a pane that is on screen.
		const card = paneActionSnapshot(paneId);
		expect(card).toMatchObject({
			status: "detached",
			context: `agent=${agent.id} pane=${paneId} session=${agent.sessionId}`,
		});
		expect(card?.error).toBeUndefined();
		expect(card?.actions).toContain("switch_runtime:chat");
		const complete = vi.fn(async () => {});
		await dispatchCliPaneActionRequest(
			{
				reqId: "card-action",
				action: "pane.act",
				params: { targetPanelId: paneId, actionId: "switch_runtime:chat" },
			},
			{
				claim: async () => true,
				complete,
				isFallbackWindow: () => false,
				delay: async () => {},
			},
		);
		expect(complete).toHaveBeenCalledWith(
			"card-action",
			{
				ok: true,
				pane: { paneId, invoked: "switch_runtime:chat", status: "detached" },
			},
			"pane.act",
		);

		mocks.terminalError = "attach failed";
		view.rerender(<NativeAgentPanel {...props} statusCard={false} />);
		expect(paneActionSnapshot(paneId)).toMatchObject({
			status: "attach_failed",
			error: "attach failed",
		});
		view.rerender(<NativeAgentPanel {...props} statusCard />);
		expect(paneActionSnapshot(paneId)?.status).toBe("detached");
		view.unmount();
		expect(paneActionSnapshot(paneId)).toBeUndefined();
	});

	it("brings the toolbar back over a card while its message's account menu is open", () => {
		useStore.setState((state) => ({
			uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" as const },
		}));
		mocks.activity = "exited";
		const agent = mountedAgent(0);
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				statusCard
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		expect(screen.queryByTestId("credential-switch")).toBeNull();
		const attachRecovery = mocks.exitedProps
			?.attachRecovery as TerminalAttachRecovery;
		act(() => attachRecovery.signIn?.switchAccount?.());
		expect(screen.getByTestId("credential-switch")).toBeTruthy();
		expect(mocks.credentialSwitcherProps?.open).toBe(true);

		const onOpenChange = mocks.credentialSwitcherProps?.onOpenChange as
			| ((open: boolean) => void)
			| undefined;
		expect(onOpenChange).toBeTypeOf("function");
		act(() => onOpenChange?.(false));
		expect(screen.queryByTestId("credential-switch")).toBeNull();
		expect(screen.getByTestId("agent-status-card")).toBeTruthy();
	});
});

describe("NativeAgentPanel runtime switch action", () => {
	afterEach(cleanup);

	it.each(["runtime", "conversation", "name"])(
		"keeps a claimed profile switch on its committed recipient (%s)",
		async (change) => {
			const agent = {
				...mountedAgent(0),
				conversationId: "original-conversation",
			};
			const next =
				change === "runtime"
					? {
							...agent,
							sessionId: "replacement-session",
							runtimeBinding: managedBindingFixture({
								sessionId: "replacement-session",
							}),
						}
					: change === "conversation"
						? { ...agent, conversationId: "replacement-conversation" }
						: { ...agent, name: "updated name" };
			const switchToStructuredChat = vi.fn().mockResolvedValue(undefined);
			const originalProps = panelProps(agent.id);
			const paneId = "pane-native-profile-claim";
			const props = {
				agent,
				backendManaged: true,
				panelProps: {
					...originalProps,
					api: { ...originalProps.api, id: paneId },
				} as AgentPanelDockProps,
				launchSelection: launchSelection(),
				switchCredential: vi.fn(),
				switchToStructuredChat,
			};
			const view = render(<NativeAgentPanel {...props} />);
			const removeStatus = registerPaneActions({
				paneId,
				owner: {},
				status: "attached",
				actions: {},
			});
			const complete = vi.fn(async () => {});
			try {
				await dispatchCliPaneActionRequest(
					{
						reqId: "native-profile-claim",
						action: "pane.act",
						params: { targetPanelId: paneId, actionId: "switch_runtime:chat" },
					},
					{
						claim: async () => {
							act(() =>
								view.rerender(<NativeAgentPanel {...props} agent={next} />),
							);
							return true;
						},
						complete,
						isFallbackWindow: () => false,
						delay: async () => {},
					},
				);
			} finally {
				removeStatus();
			}
			if (change === "name") {
				expect(switchToStructuredChat).toHaveBeenCalledExactlyOnceWith(
					agent.id,
					null,
					"preserve",
					undefined,
				);
				expect(complete).toHaveBeenCalledWith(
					"native-profile-claim",
					expect.objectContaining({ ok: true }),
					"pane.act",
				);
			} else {
				expect(switchToStructuredChat).not.toHaveBeenCalled();
				expect(complete).toHaveBeenCalledWith(
					"native-profile-claim",
					{ ok: false, error: expect.objectContaining({ code: "pane_changed" }) },
					"pane.act",
				);
			}
		},
	);

	it("exposes the toolbar's Switch to Chat as switch_runtime:chat with preserve", async () => {
		const agent = mountedAgent(0);
		const switchToStructuredChat = vi.fn().mockResolvedValue(undefined);
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={switchToStructuredChat}
			/>,
		);
		await expect(invokePaneAction(`agent:${agent.id}`, "switch_runtime:chat")).resolves.toEqual({
			ok: true,
			paneId: `agent:${agent.id}`,
			action: "switch_runtime:chat",
		});
		expect(switchToStructuredChat).toHaveBeenCalledWith(
			agent.id,
			null,
			"preserve",
			undefined,
		);
	});

	it("treats the explicit pane action as authority to replace a retained idle source", async () => {
		const agent = mountedAgent(0);
		const retained = new DureAgentRuntimeSourceActiveError(
			new DureBackendRequestError(
				"agent_runtime_source_retained",
				"source retained",
				{ kind: "operation", disposition: "terminal" },
			),
			7,
		);
		const switchToStructuredChat = vi
			.fn()
			.mockRejectedValueOnce(retained)
			.mockResolvedValueOnce(undefined);
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={switchToStructuredChat}
			/>,
		);

		await expect(
			invokePaneAction(`agent:${agent.id}`, "switch_runtime:chat"),
		).resolves.toEqual({
			ok: true,
			paneId: `agent:${agent.id}`,
			action: "switch_runtime:chat",
		});
		expect(switchToStructuredChat).toHaveBeenNthCalledWith(
			1,
			agent.id,
			null,
			"preserve",
			undefined,
		);
		expect(switchToStructuredChat).toHaveBeenNthCalledWith(
			2,
			agent.id,
			null,
			"discard",
			7,
		);
	});

	it("does not offer the chat switch for a pane without backend management", async () => {
		const agent = mountedAgent(1);
		render(
			<NativeAgentPanel
				agent={agent}
				backendManaged={false}
				panelProps={panelProps(agent.id)}
				launchSelection={launchSelection()}
				switchCredential={vi.fn()}
				switchToStructuredChat={vi.fn()}
			/>,
		);
		await expect(invokePaneAction(`agent:${agent.id}`, "switch_runtime:chat")).resolves.toMatchObject({
			ok: false,
		});
	});
});
