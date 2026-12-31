// @vitest-environment jsdom
import { launchPill, launchRow, openLaunchRow } from "@/test/launchMenu";
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { getAgentUpdateRun } from "@/lib/agents/agentUpdateRun";
import {
	registerTerminalDocumentResizeSurface,
	terminalDocumentResizePhase,
} from "@/lib/terminal/geometry/terminalDocumentResizeTransaction";
import { hmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import type {
	LargeViewReturnIdentity,
	LargeViewReturnLifecycleRequestBackend,
	LargeViewReturnLifecycleSourceBackend,
	PreparedLargeViewReturn,
} from "@/lib/workspace/window/largeViewReturnHandoff";
import { LargeViewReturnSourceCoordinator } from "@/lib/workspace/window/largeViewReturnSourceCoordinator";
import { LargeViewReturnSourceTransaction } from "@/lib/workspace/window/largeViewReturnTransaction";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import {
	AGENT_TOOLBAR_CONTROLS,
	agentToolbarControlOffered,
} from "@/lib/workspace/pane/agentToolbarControls";
import { agentTitle } from "@/lib/agents/agentTitle";
import type { BackendSignInState } from "@/lib/agents/backendSignIn";
import { useStore } from "@/store";
import { applyingRestartFixture } from "@/test/managedRehostFixtures";
import { useContinuedConversationNotes } from "@/lib/sessions/recovery/continuedConversationNotes";
import { useContinuedConversations } from "@/lib/sessions/recovery/continuedConversations";
import { useContinuationProofs } from "@/lib/sessions/recovery/conversationContinuationProof";
import { useConversationWriterChecks } from "@/lib/sessions/recovery/conversationWriterCheck";
import {
	agentFixture,
	hmuxSessionMetadataFixture,
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { chooseSelectValue } from "@/test/select";
import type { AccountProfile, Agent } from "@/types";

const mocks = vi.hoisted(() => ({
	runBackendSignIn: vi.fn(),
	setTitle: vi.fn(async () => {}),
	startDragging: vi.fn(async () => {}),
	toggleMaximize: vi.fn(async () => {}),
	toggleWindowMaximizeAtomic: vi.fn(async () => {}),
	hide: vi.fn(async () => {}),
	show: vi.fn(async () => {}),
	unminimize: vi.fn(async () => {}),
	setFocus: vi.fn(async () => {}),
	close: vi.fn(async () => {}),
	windowLabel: "win-session-agent-1",
	onCloseRequested: vi.fn(),
	closeRequested: undefined as
		| undefined
		| ((event: { preventDefault: () => void }) => Promise<void>),
	restoreWindowAfterSecondaryClose: vi.fn(async () => {}),
	markLargeSurfaceRetired: vi.fn(async () => {}),
	beginLargeViewReturnToWindow: vi.fn(
		async (
			_identity: LargeViewReturnIdentity,
			_replyWindowLabel: string,
			_targetWindowLabel: string,
		): Promise<PreparedLargeViewReturn | undefined> => ({
			generation: "return-1",
			markLargeSurfaceRetired: mocks.markLargeSurfaceRetired,
		}),
	),
	currentAgentSessionSource: vi.fn(
		(
			_agentId: string,
			fallback: { windowLabel: string; paneOwnerId?: string },
		) => fallback,
	),
	subscribeAgentSessionSource: vi.fn(
		(
			_agentId: string,
			_onChanged: (source: { windowLabel: string; paneOwnerId?: string }) => void,
		) => vi.fn(),
	),
	startWebviewKeyboardFocus: vi.fn(() => vi.fn()),
	startWindowSync: vi.fn(() => vi.fn()),
	setAgentSessionSourceOpen: vi.fn(),
	agentSessionWindowIsOpen: vi.fn((_agentId: string) => false),
	followedSessionWindowAgent: vi.fn((_label: string): string | undefined => undefined),
	forgetFollowed: vi.fn(),
	followSessionWindow: vi.fn((_label: string, _agentId: string) => mocks.forgetFollowed),
	openAgentSessionWindow: vi.fn(async () => {}),
	resolveMountedWorkspaceWindow: vi.fn(),
	inspectConversation: vi.fn(),
	conversationWriter: vi.fn(),
	publishAgentSessionRuntimeState: vi.fn(async () => {}),
	settleDurableAppState: vi.fn(async () => {}),
	rehydrateDurableStore: vi.fn(async () => {}),
	requestAgentSessionCredentialCommand: vi.fn(
		async (_request: Record<string, unknown>) => ({
			kind: "completed" as const,
			conversationId: "conversation-1",
		}),
	),
	requestAgentSessionForkPresentation: vi.fn(async () => ({
		kind: "presented" as const,
	})),
	requestAgentSessionViewCommand: vi.fn(
		async (_request: Record<string, unknown>): Promise<unknown> => ({
			kind: "view_set" as const,
		}),
	),
	requestAgentSessionProjectMove: vi.fn(
		async (_request: Record<string, unknown>): Promise<unknown> => undefined,
	),
	requestAgentSessionLaunchSelection: vi.fn(
		async (_request: Record<string, unknown>): Promise<unknown> => undefined,
	),
	followRehost: vi.fn<(presentation: unknown) => void>(),
	rewatchRehost: vi.fn(),
	update: vi.fn(async (_request: unknown) => {}),
	/** The launch presentation the source pane publishes, and its follower. */
	launchPresentation: undefined as unknown,
	followLaunchPresentation: undefined as
		| undefined
		| ((presentation: unknown) => void),
	forkAgent: vi.fn(),
	messageDialog: vi.fn(async () => {}),
	requestManagedCredentialSwitch: vi.fn(async () => ({
		kind: "completed" as const,
		conversationId: "conversation-1",
	})),
	preloadTerminalFont: vi.fn(),
	terminalUnmounted: vi.fn(),
	structuredSurfaceRetirement: Promise.resolve() as Promise<void>,
	structuredSurfaceRetirementReporter: undefined as
		| undefined
		| ((retirement: Promise<void>) => void),
	autoObserveGeometry: true,
	geometryObserved: undefined as undefined | (() => void),
	liveResizeListener: undefined as
		| undefined
		| ((phase: "begin" | "end") => void),
	liveResizeUnsubscribe: vi.fn(),
	chatSession: vi.fn((agentId: string, profile: unknown) => ({
		phase: "ready",
		agentId,
		profile,
	})),
	autoChatReady: true,
	chatReady: undefined as undefined | (() => void),
	chatUnmounted: vi.fn(),
	chatProps: undefined as Record<string, unknown> | undefined,
	/** The surface the source Chat pane publishes, and its follower. */
	chatPanePresentation: undefined as unknown,
	followChatPane: undefined as undefined | ((presentation: unknown) => void),
	requestAgentSessionChatPane: vi.fn(
		async (_request: Record<string, unknown>): Promise<unknown> => undefined,
	),
}));

vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({
		label: mocks.windowLabel,
		setTitle: mocks.setTitle,
		startDragging: mocks.startDragging,
		toggleMaximize: mocks.toggleMaximize,
		hide: mocks.hide,
		show: mocks.show,
		unminimize: mocks.unminimize,
		setFocus: mocks.setFocus,
		close: mocks.close,
		onCloseRequested: mocks.onCloseRequested,
	}),
}));
const movePlan = vi.hoisted(() => ({
	operationId: "operation-1",
	workspaceMove: {
		sourceWorkspace: { rootPath: "/repo/.worktrees/agent-1" },
		targetProject: { projectId: "project-new" },
		targetWorkspace: { rootPath: "/new/.worktrees/agent-1" },
	},
}));
vi.mock("@/lib/workspace/window/agentSessionWindowCommand", () => {
	// The ports' own command mapping is covered by the bridge's tests; here
	// they record which source route each toolbar action was sent to.
	const route = (source: {
		agentId: string;
		sourceWindowLabel: string;
		sourcePaneOwnerId?: string;
	}) => {
		if (!source.sourcePaneOwnerId) throw new Error("source pane missing");
		return source;
	};
	type Route = Parameters<typeof route>[0];
	return {
		requestAgentSessionForkPresentation:
			mocks.requestAgentSessionForkPresentation,
		agentSessionWindowCredentialPort: (source: Route) => ({
			switch: async (targetCredentialId: string | null) =>
				mocks.requestAgentSessionCredentialCommand({
					action: "switch",
					targetCredentialId,
					...route(source),
				}),
			applyPending: async () =>
				mocks.requestAgentSessionCredentialCommand({
					action: "apply_pending",
					...route(source),
				}),
			cancelPending: async () =>
				mocks.requestAgentSessionCredentialCommand({
					action: "cancel_pending",
					...route(source),
				}),
		}),
		agentSessionWindowProjectMovePort: (source: Route) => {
			const send = (command: Record<string, unknown>) =>
				mocks.requestAgentSessionProjectMove({
					action: "project_move",
					...command,
					...route(source),
				});
			return {
				prepare: async () => {
					await send({ step: "prepare" });
					return {
						projects: [{ id: "project-new", displayName: "New" }],
						complete: true,
						preview: async (projectId: string) => {
							await send({ step: "preview", projectId });
							return movePlan;
						},
						status: async () => "unknown" as const,
						repair: async () => {},
						apply: async (plan: typeof movePlan) => {
							await send({ step: "apply", plan });
						},
					};
				},
			};
		},
		agentSessionWindowViewPort: (source: Route) => ({
			setView: async (view: string) => {
				await mocks.requestAgentSessionViewCommand({
					action: "set_native_view",
					view,
					...route(source),
				});
			},
			requestChat: async () =>
				mocks.requestAgentSessionViewCommand({
					action: "chat_handover",
					step: "request",
					...route(source),
				}),
			applyChatNow: async () => {
				await mocks.requestAgentSessionViewCommand({
					action: "chat_handover",
					step: "apply_now",
					...route(source),
				});
			},
			cancelChat: async () => {
				await mocks.requestAgentSessionViewCommand({
					action: "chat_handover",
					step: "cancel",
					...route(source),
				});
			},
		}),
	};
});
vi.mock("@/lib/workspace/window/agentSessionWindowPaneMirrors", () => {
	// The mirrors' own step mapping is covered by the bridge's tests; here
	// they follow the fixture presentation and record each command's route.
	const route = (source: {
		agentId: string;
		sourceWindowLabel: string;
		sourcePaneOwnerId?: string;
	}) => {
		if (!source.sourcePaneOwnerId) throw new Error("source pane missing");
		return source;
	};
	type Route = Parameters<typeof route>[0];
	return {
		agentSessionWindowRehost: (source: Route) =>
			source.sourcePaneOwnerId
				? {
						watch: (follow: (presentation: unknown) => void) => {
							mocks.followRehost.mockImplementation(follow);
							return () => mocks.followRehost.mockReset();
						},
						rewatch: mocks.rewatchRehost,
						run: (command: unknown) => mocks.update({ ...route(source), command }),
					}
				: undefined,
		agentSessionWindowLaunchSelection: (source: Route) =>
			source.sourcePaneOwnerId
				? {
						watch: (onPresentation: (presentation: unknown) => void) => {
							mocks.followLaunchPresentation = onPresentation;
							onPresentation(mocks.launchPresentation);
							return () => {
								mocks.followLaunchPresentation = undefined;
							};
						},
						run: async (command: unknown) => {
							await mocks.requestAgentSessionLaunchSelection({
								action: "launch_selection",
								step: "run",
								command,
								...route(source),
							});
						},
					}
				: undefined,
		agentSessionWindowChatPane: (source: Route) =>
			source.sourcePaneOwnerId
				? {
						watch: (onPresentation: (presentation: unknown) => void) => {
							mocks.followChatPane = onPresentation;
							onPresentation(mocks.chatPanePresentation);
							return () => {
								mocks.followChatPane = undefined;
							};
						},
						run: (command: unknown) =>
							mocks.requestAgentSessionChatPane({
								action: "chat_pane",
								step: "run",
								command,
								...route(source),
							}),
					}
				: undefined,
	};
});
vi.mock("@/lib/agents/agentInstalls", () => ({
	useAvailableProviders: () => ["codex"],
}));
vi.mock("@/lib/agents/backendSignIn", async (original) => ({
	...(await original<typeof import("@/lib/agents/backendSignIn")>()),
	runBackendSignIn: mocks.runBackendSignIn,
}));
vi.mock("@/lib/agents/fork", () => ({
	forkAgent: mocks.forkAgent,
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
	message: mocks.messageDialog,
}));
vi.mock("@/lib/sessions/credentials/deferredCredentialSwitchRuntime", () => ({
	applyDeferredCredentialSwitchNow: vi.fn(async () => {}),
	cancelDeferredCredentialSwitch: vi.fn(() => true),
	requestManagedCredentialSwitch: mocks.requestManagedCredentialSwitch,
}));
vi.mock("@/lib/ipc", async (original) => {
	const ipc = await original<typeof import("@/lib/ipc")>();
	return {
		...ipc,
		hmux: {
			...ipc.hmux,
			inspectManagedConversationIdentity: mocks.inspectConversation,
			conversationWriter: mocks.conversationWriter,
		},
	};
});
vi.mock("@/lib/workspace/window/mountedWorkspaceWindow", () => ({
	resolveMountedWorkspaceWindow: mocks.resolveMountedWorkspaceWindow,
}));
vi.mock("@/lib/workspace/window/windows", () => ({
	openAgentSessionWindow: mocks.openAgentSessionWindow,
	restoreWindowAfterSecondaryClose: mocks.restoreWindowAfterSecondaryClose,
	startWebviewKeyboardFocus: mocks.startWebviewKeyboardFocus,
	startWindowSync: mocks.startWindowSync,
	// The test renders the large window, not the main one.
	isMainWindow: () => false,
	useNativeShellGlass: vi.fn(),
	useNativeTrafficLightDrop: vi.fn(),
}));
vi.mock("@/lib/ipc/system", async (original) => ({
	...(await original<typeof import("@/lib/ipc/system")>()),
	usageRecent: vi.fn(async () => { throw new Error("Fixture usage snapshot unavailable"); }),
	toggleWindowMaximizeAtomic: mocks.toggleWindowMaximizeAtomic,
}));
vi.mock("@/lib/workspace/window/agentSessionWindowSource", () => ({
	currentAgentSessionSource: mocks.currentAgentSessionSource,
	normalizeAgentSessionSourcePaneOwnerId: (value: unknown) =>
		typeof value === "string" && value.length > 0 ? value : undefined,
	normalizeAgentSessionSourceWindowLabel: (value: unknown) =>
		typeof value === "string" && value.length > 0 ? value : "main",
	setAgentSessionSourceOpen: mocks.setAgentSessionSourceOpen,
	agentSessionWindowIsOpen: mocks.agentSessionWindowIsOpen,
	followSessionWindow: mocks.followSessionWindow,
	followedSessionWindowAgent: mocks.followedSessionWindowAgent,
	publishAgentSessionRuntimeState: mocks.publishAgentSessionRuntimeState,
	subscribeAgentSessionSource: mocks.subscribeAgentSessionSource,
}));
vi.mock("@/lib/terminal/renderer/terminalFontPreload", () => ({
	preloadTerminalFont: mocks.preloadTerminalFont,
}));
vi.mock("@/lib/workspace/window/largeViewReturnHandoff", () => ({
	beginLargeViewReturnToWindow: mocks.beginLargeViewReturnToWindow,
}));
vi.mock("@/lib/persistence/durableAppStateSettlement", () => ({
	settleDurableAppState: mocks.settleDurableAppState,
}));
vi.mock("@/lib/persistence/durableStoreRehydration", () => ({
	rehydrateDurableStore: mocks.rehydrateDurableStore,
}));
vi.mock("@/lib/workspace/window/currentWindowResize", () => ({
	subscribeCurrentWindowLiveResize: vi.fn(
		async (listener: (phase: "begin" | "end") => void) => {
			mocks.liveResizeListener = listener;
			return mocks.liveResizeUnsubscribe;
		},
	),
}));
vi.mock("@/lib/theme/themePreference", () => ({
	useResolvedDark: () => true,
	useRootDarkClass: vi.fn(),
}));
vi.mock("@/lib/platform/windowAppearance", () => ({
	nativeWindowTitle: (title: string) => title,
	useNativeWindowTheme: vi.fn(),
}));
vi.mock("@/lib/workspace/window/windowShellShape", () => ({
	secondaryTitleInset: () => 82,
	shellChromeClass: () => "rounded-shell shadow-shell",
	shellEdgeOverlayClass: () =>
		"pointer-events-none absolute inset-0 z-50 rounded-shell inset-ring-1 inset-ring-foreground/15",
	useWindowShellShape: () => false,
}));
vi.mock("@/components/settings/useAppLanguage", () => ({
	useAppLanguage: () => "ko",
}));
vi.mock("@/lib/workspace/window/windowShortcutHooks", () => ({
	useTerminalFontShortcut: vi.fn(),
}));
vi.mock("@/components/Toaster", () => ({ Toaster: () => null }));
// The toggle's native behavior has its own test; here it is a strip child.
vi.mock("@/components/workspace/WindowKeepOnTopToggle", () => ({
	WindowKeepOnTopToggle: () => <button type="button">keep-on-top</button>,
}));
vi.mock("@/components/scm/useGitAvailability", () => ({
	useGitAvailability: () => ({ state: { status: "available" } }),
}));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: ({
		sessionId,
		providerHint,
		onGeometryObserved,
		onStructuredSurfaceRetirement,
	}: {
		sessionId: string;
		providerHint?: "codex" | "claude";
		onGeometryObserved?: () => void;
		onStructuredSurfaceRetirement?: (retirement: Promise<void>) => void;
	}) => {
		useEffect(() => {
			mocks.geometryObserved = onGeometryObserved;
			mocks.structuredSurfaceRetirementReporter =
				onStructuredSurfaceRetirement;
			if (mocks.autoObserveGeometry) onGeometryObserved?.();
		}, [onGeometryObserved, onStructuredSurfaceRetirement]);
		useEffect(
			() => () => {
				onStructuredSurfaceRetirement?.(mocks.structuredSurfaceRetirement);
				mocks.terminalUnmounted();
			},
			[onStructuredSurfaceRetirement],
		);
		return (
			<div
				data-testid="terminal-view"
				data-session-id={sessionId}
				data-provider-hint={providerHint}
			/>
		);
	},
}));

vi.mock("@/components/agents/chat/useAgentChatSession", () => ({
	useAgentChatSession: mocks.chatSession,
}));
vi.mock("@/components/agents/chat/StructuredAgentChatSurface", () => ({
	StructuredAgentChatSurface: (props: {
		session: { agentId: string };
		attachmentTarget?: { kind: string };
		disabled?: boolean;
		onReady?: () => void;
	}) => {
		const { session, attachmentTarget, onReady } = props;
		mocks.chatProps = props;
		useEffect(() => {
			mocks.chatReady = onReady;
			if (mocks.autoChatReady) onReady?.();
		}, [onReady]);
		useEffect(() => () => mocks.chatUnmounted(), []);
		return (
			<div
				data-testid="chat-view"
				data-agent-id={session.agentId}
				data-attachments={attachmentTarget?.kind}
			/>
		);
	},
}));

import { AgentSessionWindowRoot } from "@/components/workspace/AgentSessionWindow";

const target: Agent = agentFixture({
	displayName: "UI polish",
	runtimeBinding: hmuxManagedBinding("session-1", "workspace-1"),
});

const chatProfile = {
	schemaVersion: 1,
	kind: "structured_protocol",
	backendProfileId: "local",
	interactionSessionId: "interaction-1",
} as const;

/** What a source Chat pane publishes while every action is open. */
function chatPanePresentation(patch: Record<string, unknown> = {}) {
	return {
		schemaVersion: 1,
		inputLocked: false,
		accountMovesLocked: false,
		accountBusy: false,
		accountFailure: null,
		recoveryAccountId: null,
		runtimeSwitchLocked: false,
		runtimeSwitchBusy: false,
		newConversation: true,
		conversationFailure: null,
		recovery: {
			switchAccountTarget: "Work",
			signIn: "Sign in to Work again…",
			signInDirectory: null,
			answered: true,
			continuesAtMs: null,
			held: null,
			moves: [],
			goOnWith: null,
			moveFailure: null,
		},
		runtimeRepair: null,
		...patch,
	};
}

/** The same Agent after its View moved it into Chat. */
const chatTarget: Agent = {
	...target,
	provider: "claude",
	runtimeBinding: undefined,
	interactionProfile: chatProfile,
};

/** What the source pane publishes for its launch pills. */
function launchPresentation(model = "gpt-5.5") {
	return {
		loaded: true,
		hydrationError: false,
		model,
		effort: null,
		permissionMode: "default",
		switching: false,
		error: null,
		observedModel: null,
		catalog: { offered: true, status: "idle" },
		modelOptions: [
			{ value: "gpt-5.5", label: "GPT-5.5" },
			{ value: "gpt-5.5-mini", label: "GPT-5.5 mini" },
		],
		effortOptions: [{ value: "high", label: "High" }],
		permissionOptions: [{ value: "default", label: "Default" }],
	};
}

beforeEach(() => {
	mocks.autoObserveGeometry = true;
	mocks.geometryObserved = undefined;
	mocks.autoChatReady = true;
	mocks.chatReady = undefined;
	mocks.chatProps = undefined;
	mocks.chatPanePresentation = chatPanePresentation();
	mocks.followChatPane = undefined;
	mocks.requestAgentSessionChatPane.mockReset().mockResolvedValue(undefined);
	mocks.liveResizeListener = undefined;
	mocks.liveResizeUnsubscribe.mockReset();
	mocks.closeRequested = undefined;
	mocks.structuredSurfaceRetirement = Promise.resolve();
	mocks.structuredSurfaceRetirementReporter = undefined;
	mocks.markLargeSurfaceRetired.mockReset().mockResolvedValue(undefined);
	mocks.beginLargeViewReturnToWindow.mockReset().mockResolvedValue({
		generation: "return-1",
		markLargeSurfaceRetired: mocks.markLargeSurfaceRetired,
	});
	mocks.restoreWindowAfterSecondaryClose
		.mockReset()
		.mockResolvedValue(undefined);
	mocks.hide.mockReset().mockResolvedValue(undefined);
	mocks.show.mockReset().mockResolvedValue(undefined);
	mocks.unminimize.mockReset().mockResolvedValue(undefined);
	mocks.setFocus.mockReset().mockResolvedValue(undefined);
	mocks.close.mockReset().mockResolvedValue(undefined);
	mocks.setAgentSessionSourceOpen.mockReset();
	mocks.publishAgentSessionRuntimeState
		.mockReset()
		.mockResolvedValue(undefined);
	mocks.settleDurableAppState.mockReset().mockResolvedValue(undefined);
	mocks.rehydrateDurableStore.mockReset().mockResolvedValue(undefined);
	mocks.requestAgentSessionCredentialCommand.mockReset().mockResolvedValue({
		kind: "completed",
		conversationId: "conversation-1",
	});
	mocks.requestAgentSessionForkPresentation.mockReset().mockResolvedValue({
		kind: "presented",
	});
	mocks.requestAgentSessionViewCommand.mockReset().mockResolvedValue({
		kind: "view_set",
	});
	mocks.requestAgentSessionProjectMove.mockReset().mockResolvedValue(undefined);
	mocks.requestAgentSessionLaunchSelection
		.mockReset()
		.mockResolvedValue(undefined);
	mocks.launchPresentation = launchPresentation();
	mocks.followLaunchPresentation = undefined;
	mocks.forkAgent.mockReset().mockResolvedValue({
		...target,
		id: "agent-fork",
		sessionId: "agent-fork",
		name: "UI polish-fork",
	});
	mocks.messageDialog.mockReset().mockResolvedValue(undefined);
	mocks.requestManagedCredentialSwitch.mockReset().mockResolvedValue({
		kind: "completed",
		conversationId: "conversation-1",
	});
	mocks.toggleWindowMaximizeAtomic.mockReset().mockResolvedValue(undefined);
	mocks.onCloseRequested.mockImplementation(async (handler) => {
		mocks.closeRequested = handler;
		return vi.fn();
	});
	useStore.setState({
		agents: [target],
		sessionCwd: { "session-1": "/repo/.worktrees/agent-1/src" },
		sessionAgentRuntimeState: {},
	});
});

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

describe("AgentSessionWindowRoot", () => {
	it("commits one final geometry after an ordinary native border drag", async () => {
		const commit = vi.fn();
		render(<AgentSessionWindowRoot agentId="agent-1" />);
		await waitFor(() =>
			expect(terminalDocumentResizePhase(document)).toBe("idle"),
		);
		const registration = registerTerminalDocumentResizeSurface(document, {
			surfaceKey: "session-1",
			sessionKey: "session-1",
			canCommit: () => true,
			commit,
		});

		mocks.liveResizeListener?.("begin");
		for (let index = 0; index < 3; index += 1) {
			const observation = registration.noteGeometryChanged();
			if (observation) await registration.commitOrdinary(observation);
		}

		expect(commit).not.toHaveBeenCalled();
		mocks.liveResizeListener?.("end");
		await waitFor(() => expect(commit).toHaveBeenCalledOnce());
		expect(terminalDocumentResizePhase(document)).toBe("idle");
		registration.dispose();
	});

	it("commits the first attached large-view geometry once", async () => {
		mocks.autoObserveGeometry = false;
		const commit = vi.fn();
		const registration = registerTerminalDocumentResizeSurface(document, {
			surfaceKey: "session-1",
			sessionKey: "session-1",
			canCommit: () => true,
			commit,
		});

		render(<AgentSessionWindowRoot agentId="agent-1" />);
		await waitFor(() => expect(mocks.geometryObserved).toBeTypeOf("function"));
		expect(terminalDocumentResizePhase(document)).toBe("dragging");
		expect(registration.noteGeometryChanged()).toBeUndefined();
		expect(commit).not.toHaveBeenCalled();

		mocks.geometryObserved?.();
		await waitFor(() => expect(commit).toHaveBeenCalledOnce());
		expect(terminalDocumentResizePhase(document)).toBe("idle");
		registration.dispose();
	});

	it("keeps the source renderer until the large view installs its first frame", async () => {
		mocks.autoObserveGeometry = false;

		render(<AgentSessionWindowRoot agentId="agent-1" />);

		await waitFor(() => expect(mocks.geometryObserved).toBeTypeOf("function"));
		expect(mocks.setAgentSessionSourceOpen).not.toHaveBeenCalledWith(
			"agent-1",
			{ windowLabel: "main", paneOwnerId: undefined },
			true,
		);

		act(() => mocks.geometryObserved?.());

		await waitFor(() =>
			expect(mocks.setAgentSessionSourceOpen).toHaveBeenCalledWith(
				"agent-1",
				{ windowLabel: "main", paneOwnerId: undefined },
				true,
			),
		);
	});

	it("does not open a structured geometry transaction for a remote runtime", () => {
		mocks.autoObserveGeometry = false;
		const remoteAgent: Agent = {
			...target,
			sessionId: "remote-session-1",
			sessionKind: "ssh",
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "ssh",
				hostId: "remote-host-1",
				sessionId: "remote-session-1",
				workspaceId: "workspace-1",
				createIdempotencyKey: "create-1",
				commandBridgeNonce: "bridge-1",
			},
		};

		render(
			<AgentSessionWindowRoot
				agentId={remoteAgent.id}
				agentOverride={remoteAgent}
			/>,
		);

		expect(terminalDocumentResizePhase(document)).toBe("idle");
	});

	it("holds native maximize geometry until the exact action completes", async () => {
		let completeMaximize!: () => void;
		mocks.toggleWindowMaximizeAtomic.mockImplementation(
			() =>
				new Promise<void>((resolve) => {
					completeMaximize = resolve;
				}),
		);
		const commit = vi.fn();
		const registration = registerTerminalDocumentResizeSurface(document, {
			surfaceKey: "session-1",
			sessionKey: "session-1",
			canCommit: () => true,
			commit,
		});
		render(<AgentSessionWindowRoot agentId="agent-1" />);
		await waitFor(() =>
			expect(terminalDocumentResizePhase(document)).toBe("idle"),
		);
		commit.mockClear();

		fireEvent.mouseDown(screen.getByRole("banner"), {
			button: 0,
			detail: 2,
		});
		expect(terminalDocumentResizePhase(document)).toBe("dragging");
		const observation = registration.noteGeometryChanged();
		if (observation) await registration.commitOrdinary(observation);
		expect(commit).not.toHaveBeenCalled();

		completeMaximize();
		await waitFor(() => expect(commit).toHaveBeenCalledOnce());
		expect(terminalDocumentResizePhase(document)).toBe("idle");
		registration.dispose();
	});

	it("keeps presses on the keep-on-top toggle out of the window drag", () => {
		render(<AgentSessionWindowRoot agentId="agent-1" />);

		const keepOnTop = within(screen.getByRole("banner")).getByRole("button", {
			name: "keep-on-top",
		});
		fireEvent.mouseDown(keepOnTop, { button: 0, detail: 1 });
		fireEvent.mouseDown(keepOnTop, { button: 0, detail: 2 });

		expect(mocks.startDragging).not.toHaveBeenCalled();
		expect(mocks.toggleWindowMaximizeAtomic).not.toHaveBeenCalled();
	});

	it("renders the persisted Hmux session without creating a pane", () => {
		const rendered = render(<AgentSessionWindowRoot agentId="agent-1" />);

		expect(screen.getByTestId("terminal-view").dataset.sessionId).toBe(
			"session-1",
		);
		expect(screen.getByTestId("terminal-view").dataset.providerHint).toBe(
			target.provider,
		);
		expect(rendered.container.firstElementChild?.className).toContain(
			"shadow-shell",
		);
		expect(mocks.setAgentSessionSourceOpen).toHaveBeenCalledWith(
			"agent-1",
			{ windowLabel: "main", paneOwnerId: undefined },
			true,
		);
		// The pane header's title authority: a person's rename wins over
		// the directory.
		expect(within(screen.getByRole("banner")).getByText("UI polish")).toBeTruthy();
		expect(
			within(screen.getByRole("banner")).getByRole("button", {
				name: "keep-on-top",
			}),
		).toBeTruthy();
		expect(mocks.startWebviewKeyboardFocus).toHaveBeenCalledOnce();
		expect(mocks.startWindowSync).toHaveBeenCalledOnce();
		expect(mocks.setTitle).toHaveBeenCalledWith("Dure — UI polish");
	});

	it("renames the agent from its title, in place and out of the window drag", () => {
		render(<AgentSessionWindowRoot agentId="agent-1" />);
		const banner = screen.getByRole("banner");
		const title = within(banner).getByRole("button", { name: "UI polish" });
		// A press on the title edits it; it neither drags nor maximizes.
		fireEvent.mouseDown(title, { button: 0, detail: 1 });
		fireEvent.mouseDown(title, { button: 0, detail: 2 });
		expect(mocks.startDragging).not.toHaveBeenCalled();
		expect(mocks.toggleWindowMaximizeAtomic).not.toHaveBeenCalled();
		fireEvent.click(title);
		const field = within(banner).getByRole("textbox", {
			name: t("common.agentRename.title"),
		}) as HTMLInputElement;
		expect(field.value).toBe("UI polish");
		fireEvent.mouseDown(field, { button: 0, detail: 1 });
		expect(mocks.startDragging).not.toHaveBeenCalled();
		fireEvent.change(field, { target: { value: "Release lead" } });
		fireEvent.keyDown(field, { key: "Enter" });
		// The one owner of display names saved it; the heading and the native
		// title follow it.
		expect(
			useStore.getState().agents.find((each) => each.id === "agent-1")
				?.displayName,
		).toBe("Release lead");
		expect(
			within(banner).getByRole("button", { name: "Release lead" }),
		).toBeTruthy();
		expect(mocks.setTitle).toHaveBeenLastCalledWith("Dure — Release lead");
	});

	it("titles a Run by the name it was given, and a made-up one by its folder", () => {
		const named = {
			...target,
			displayName: undefined,
			name: "lead-auth",
			nameSupplied: true,
		};
		useStore.setState({ agents: [named] });
		const rendered = render(<AgentSessionWindowRoot agentId="agent-1" />);
		expect(within(screen.getByRole("banner")).getByText("lead-auth")).toBeTruthy();
		expect(mocks.setTitle).toHaveBeenCalledWith("Dure — lead-auth");
		rendered.unmount();

		useStore.setState({
			agents: [{ ...named, name: "claude-f02f7327753c", nameSupplied: false }],
		});
		render(<AgentSessionWindowRoot agentId="agent-1" />);
		expect(within(screen.getByRole("banner")).getByText("src")).toBeTruthy();
	});

	it("projects large-view Agent activity back to its source window", async () => {
		render(<AgentSessionWindowRoot agentId="agent-1" />);
		const runtimeState = {
			terminalEpoch: "terminal-1",
			revision: "1",
			observedThroughOutputSeq: "9",
			lifecycle: "running" as const,
			activity: "working" as const,
			attention: "none" as const,
			source: "controller_input" as const,
		};

		act(() =>
			useStore
				.getState()
				.setSessionAgentRuntimeState("session-1", runtimeState),
		);

		await waitFor(() =>
			expect(mocks.publishAgentSessionRuntimeState).toHaveBeenCalledWith(
				"main",
				"session-1",
				runtimeState,
			),
		);
	});

	it("does not require legacy conversation identity for a structured large-view credential action", () => {
		useStore.setState({
			accounts: [
				{
					id: "account-1",
					provider: "codex",
					name: "Work",
					dir: "/credentials/work",
				},
			],
		});

		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		expect(
			(
				screen.getByRole("button", { name: "이 pane에서 쓸 계정" }) as HTMLButtonElement
			).disabled,
		).toBe(false);
	});

	it("shows the credential committed to the large-view runtime instead of the global account", () => {
		useStore.setState({
			agents: [
				{
					...target,
					accountId: undefined,
					credentialId: "account-stale",
					executionProfile: {
						kind: "credential_reference",
						reference_id: "account-runtime",
						credential_generation: "generation-runtime",
					},
				},
			],
			accounts: [
				{
					id: "account-runtime",
					provider: "codex",
					name: "Runtime",
					dir: "/credentials/runtime",
				},
				{
					id: "account-global",
					provider: "codex",
					name: "Global",
					dir: "/credentials/global",
				},
			],
			activeAccounts: { codex: "account-global" },
		});

		render(<AgentSessionWindowRoot agentId="agent-1" />);

		expect(screen.getByText("Runtime")).toBeTruthy();
		expect(screen.queryByText("Global")).toBeNull();
	});

	it("keeps a committed provider default visible over stale credential projections", () => {
		useStore.setState({
			agents: [
				{
					...target,
					accountId: "account-stale",
					credentialId: "account-stale",
					executionProfile: { kind: "provider_default" },
				},
			],
			accounts: [
				{
					id: "account-stale",
					provider: "codex",
					name: "Stale",
					dir: "/credentials/stale",
				},
			],
			activeAccounts: { codex: "account-stale" },
		});

		render(<AgentSessionWindowRoot agentId="agent-1" />);

		expect(screen.getByText(t("common.default"))).toBeTruthy();
		expect(screen.queryByText("Stale")).toBeNull();
	});

	it("routes an account switch to the exact source window instead of resolving a local pane", async () => {
		useStore.setState({
			agents: [
				{
					...target,
					credentialId: "account-1",
					conversationId: "conversation-1",
					conversationIdentity: {
						state: "ready",
						conversationId: "conversation-1",
					},
				},
			],
			accounts: [
				{
					id: "account-1",
					provider: "codex",
					name: "Current",
					dir: "/credentials/current",
				},
				{
					id: "account-2",
					provider: "codex",
					name: "Next",
					dir: "/credentials/next",
				},
			],
		});
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		fireEvent.pointerDown(
			screen.getByRole("button", { name: "이 pane에서 쓸 계정" }),
			{
				button: 0,
			},
		);
		fireEvent.click(await screen.findByText("Next"));

		await waitFor(() =>
			expect(mocks.requestAgentSessionCredentialCommand).toHaveBeenCalledWith(
				expect.objectContaining({
					action: "switch",
					agentId: "agent-1",
					sourceWindowLabel: "win-workspace-2",
					sourcePaneOwnerId: "desktop-2:agent:agent-1",
					targetCredentialId: "account-2",
				}),
			),
		);
		expect(mocks.requestManagedCredentialSwitch).not.toHaveBeenCalled();
	});

	it("renders the controls the toolbar catalog offers on the large window", () => {
		useStore.setState({
			projects: [
				{
					id: target.projectId,
					name: "Project",
					path: "/repo",
					kind: "local",
					isRepo: true,
				},
			],
		});
		const rendered = render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		// Launch controls are in the pill's menu, mounted in the overlay.
		launchRow(t("agents.chat.modelLabel"));
		// The window's own runtime must supply every control the catalog
		// offers here; offering one without routing it fails this check.
		expect(
			[
				...rendered.container.querySelectorAll("[data-agent-toolbar-control]"),
				...screen.getByRole("menu").querySelectorAll("[data-agent-toolbar-control]"),
			]
				.map((node) => node.getAttribute("data-agent-toolbar-control"))
				.sort(),
		).toEqual(
			AGENT_TOOLBAR_CONTROLS.map((control) => control.id)
				.filter((id) => agentToolbarControlOffered(id, "large_window"))
				.sort(),
		);
	});

	it("changes the model from the large window through its source pane", async () => {
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		openLaunchRow(t("agents.chat.modelLabel"));
		fireEvent.click(screen.getByRole("menuitemradio", { name: "GPT-5.5 mini" }));

		await waitFor(() =>
			expect(mocks.requestAgentSessionLaunchSelection).toHaveBeenCalledWith({
				action: "launch_selection",
				step: "run",
				command: { kind: "select", field: "model", value: "gpt-5.5-mini" },
				agentId: "agent-1",
				sourceWindowLabel: "win-workspace-2",
				sourcePaneOwnerId: "desktop-2:agent:agent-1",
			}),
		);
	});

	it("follows the launch selection the source pane commits", async () => {
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);
		const model = launchPill();
		expect(model.textContent).toContain("GPT-5.5");

		act(() => {
			mocks.followLaunchPresentation?.({
				...launchPresentation("gpt-5.5-mini"),
				switching: true,
			});
		});

		expect(model.textContent).toContain("GPT-5.5 mini");
		// A change running in the source pane locks this window's controls too.
		expect(
			screen.getByRole("button", { name: t("agents.runtime.viewLabel") }),
		).toHaveProperty("disabled", true);
	});

	it("shows no launch pills while the source pane publishes none", () => {
		mocks.launchPresentation = null;
		const rendered = render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		expect(
			rendered.container.querySelector(
				'[data-agent-toolbar-control^="launch-"]',
			),
		).toBeNull();
	});

	it("shows the launch pills once: in the Conversation's composer, and over the terminal while its source pane switches (#2718)", () => {
		const binding = managedBindingFixture({
			sessionId: "session-1",
			workspaceId: "workspace-1",
			conversationIdentity: {
				...stopFenceFixture({ terminalEpoch: "epoch-1" }),
				schemaVersion: 1,
				sessionId: "session-1",
				workspaceId: "workspace-1",
				revision: "1",
				observedThroughOutputSeq: "1",
				source: "provider_event",
				providerId: "codex",
				conversationId: "conversation-1",
			},
		});
		useStore.setState({
			agents: [{ ...target, runtimeBinding: binding, nativeView: "conversation" }],
			sessionAgentRuntimeState: {
				"session-1": {
					terminalEpoch: "epoch-1",
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
					lifecycle: "running",
					activity: "waiting",
					attention: "none",
				},
			},
		});
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);
		const models = () =>
			screen.queryAllByRole("button", { name: t("work.new.runSettings") });

		expect(models()).toHaveLength(1);
		expect(models()[0]?.closest("form")).not.toBeNull();

		// A change running in the source pane gives the window its terminal, as
		// the pane does, and the toolbar its pills, locked.
		act(() => {
			mocks.followLaunchPresentation?.({
				...launchPresentation(),
				switching: true,
			});
		});

		expect(models()).toHaveLength(1);
		expect(models()[0]?.closest("form")).toBeNull();
		expect(models()[0]).toHaveProperty("disabled", true);
	});

	describe("Send on a terminal agent whose Host predates input during a turn", () => {
		const offer = { version: "0.3.81", rowText: null, refused: false, refreshing: false };
		const update = { name: t("agents.update.paneAction", { version: offer.version }) };
		const reason = t("agents.nativeChat.reason.hostOutdated");
		const missing = t("workspace.agentWindow.sourcePaneMissing");
		const open = (sourcePaneOwnerId?: string) =>
			render(<AgentSessionWindowRoot agentId={target.id} sourcePaneOwnerId={sourcePaneOwnerId} />);
		const owner = "desktop-2:agent:agent-1";
		beforeEach(() => {
			const runtime = {
				terminalEpoch: "epoch-1", revision: "1", observedThroughOutputSeq: "1",
				source: "provider_event", lifecycle: "running", activity: "working",
				attention: "none", programStatus: { state: "working" },
			} as const;
			useAgentAttention.setState({ displayStates: { [target.id]: "working" } });
			useStore.setState({
				agents: [{
					...target, provider: "claude", nativeView: "conversation",
					runtimeBinding: managedBindingFixture({
						conversationIdentity: {
							...stopFenceFixture({ terminalEpoch: runtime.terminalEpoch }),
							schemaVersion: 1, sessionId: target.sessionId, workspaceId: "workspace-1",
							revision: "1", observedThroughOutputSeq: "1", source: "provider_event",
							providerId: "claude", conversationId: "conversation-1",
						},
					}),
				}],
				sessionAgentRuntimeState: { [target.sessionId]: runtime },
				hmuxSessionMetadata: hmuxSessionMetadataFixture({ terminalEpoch: runtime.terminalEpoch }),
			});
		});
		afterEach(() => {
			cleanup();
			useAgentAttention.setState({ displayStates: {} });
			useStore.setState({ hmuxSessionMetadata: {} });
		});

		it("shows the source offer and sends the press to that pane without starting a local run", async () => {
			open(owner);
			expect(screen.getByText(reason)).toBeTruthy();
			act(() => mocks.followRehost(offer));
			expect(screen.queryByRole("button", update)).toBeTruthy();
			expect(screen.getByText(t("agents.update.betweenTurns"))).toBeTruthy();
			await act(async () => fireEvent.click(screen.getByRole("button", update)));
			expect(mocks.update).toHaveBeenCalledExactlyOnceWith({
				agentId: target.id, sourceWindowLabel: "main", sourcePaneOwnerId: owner, command: "update",
			});
			expect(getAgentUpdateRun().rows).toEqual([]);
		});

		it("keeps the explanation alone for an older source that never answers the watch", () => {
			open(owner);
			expect(screen.getByText(reason)).toBeTruthy();
			expect(screen.queryByRole("button", update)).toBeNull();
			expect(screen.queryByText(missing)).toBeNull();
			expect(screen.queryByText(t("agents.update.refreshNow"))).toBeNull();
			expect(mocks.followRehost.getMockImplementation()).toBeDefined();
		});

		it("shows the source row, then its refusal beside the retry", () => {
			open(owner);
			act(() => mocks.followRehost({ ...offer, version: null, rowText: "Waiting for the turn" }));
			expect(screen.queryByText("Waiting for the turn")).toBeTruthy();
			expect(screen.queryByRole("button", update)).toBeNull();
			act(() => mocks.followRehost({ ...offer, refused: true, rowText: "Offline" }));
			expect(screen.getByText("Offline").closest('[role="alert"]')).toBeTruthy();
			expect(screen.getByRole("button", update)).toBeTruthy();
		});

		it("keeps the quiet reason when there is no pane to watch", () => {
			open();
			expect(screen.getByText(reason)).toBeTruthy();
			expect(screen.queryByText(missing)).toBeNull();
			expect(screen.queryByRole("button", update)).toBeNull();
			expect(screen.queryByText(t("agents.update.refreshNow"))).toBeNull();
		});

		it.each([null, { ...offer, version: null }])("keeps the quiet reason without an offer or row (%j)", (empty) => {
			open(owner);
			act(() => mocks.followRehost(empty));
			expect(screen.getByText(reason)).toBeTruthy();
			expect(screen.queryByText(missing)).toBeNull();
			expect(screen.queryByRole("button", update)).toBeNull();
			expect(screen.queryByText(t("agents.update.refreshNow"))).toBeNull();
		});

		it.each(["before", "after"])("withdraws the offer when the source closes %s a press", async (when) => {
			open(owner);
			act(() => mocks.followRehost(offer));
			if (when === "after") {
				await act(async () => fireEvent.click(screen.getByRole("button", update)));
				act(() => mocks.followRehost({ ...offer, version: null, rowText: "Waiting" }));
			}
			act(() => mocks.followRehost(null));
			expect(screen.getByText(reason)).toBeTruthy();
			expect(screen.queryByText(missing)).toBeNull();
			expect(screen.queryByRole("button", update)).toBeNull();
			expect(screen.queryByText("Waiting")).toBeNull();
			expect(mocks.update).toHaveBeenCalledTimes(when === "after" ? 1 : 0);
		});

		it("allows another press when the source confirms the same offer after a delivery failure", async () => {
			open(owner);
			act(() => mocks.followRehost(offer));
			mocks.update.mockRejectedValueOnce(new Error("transport error"));
			await act(async () => fireEvent.click(screen.getByRole("button", update)));
			expect(screen.getByText(missing)).toBeTruthy();
			expect(screen.queryByRole("button", update)).toBeNull();
			expect(mocks.rewatchRehost).toHaveBeenCalledOnce();
			expect(mocks.update).toHaveBeenCalledOnce();
			act(() => mocks.followRehost(offer));
			expect(screen.queryByText(missing)).toBeNull();
			await act(async () => fireEvent.click(screen.getByRole("button", update)));
			expect(mocks.update).toHaveBeenCalledTimes(2);
		});

		it("replaces an undeliverable offer with the source pane message until a fresh presentation", async () => {
			open(owner);
			act(() => mocks.followRehost(offer));
			mocks.update.mockRejectedValueOnce(new Error("transport error"));
			await act(async () => fireEvent.click(screen.getByRole("button", update)));
			expect(screen.getByText(missing)).toBeTruthy();
			expect(screen.queryByRole("button", update)).toBeNull();
			act(() => mocks.followRehost({ ...offer, refreshing: true }));
			expect(screen.queryByText(missing)).toBeNull();
			expect(screen.getByRole("button", update)).toHaveProperty("disabled", true);
		});
	});

	it("moves the Agent into Chat from the large window through its source pane", async () => {
		mocks.requestAgentSessionViewCommand.mockResolvedValueOnce({
			kind: "chat_handover",
			outcome: "completed",
		});
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		fireEvent.pointerDown(
			screen.getByRole("button", { name: t("agents.runtime.viewLabel") }),
			{ button: 0 },
		);
		fireEvent.click(
			await screen.findByRole("menuitemradio", {
				name: t("agents.runtime.chatTarget"),
			}),
		);

		await waitFor(() =>
			expect(mocks.requestAgentSessionViewCommand).toHaveBeenCalledWith({
				action: "chat_handover",
				step: "request",
				agentId: "agent-1",
				sourceWindowLabel: "win-workspace-2",
				sourcePaneOwnerId: "desktop-2:agent:agent-1",
			}),
		);
	});

	it("moves the Agent to another project from the large window through its source pane", async () => {
		const rendered = render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.title") }),
		);
		const destination = await screen.findByRole("combobox", {
			name: t("agents.projectMove.destination"),
		});
		await waitFor(() =>
			expect((destination as HTMLButtonElement).disabled).toBe(false),
		);
		chooseSelectValue(destination, "project-new");
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.preview") }),
		);
		await screen.findByText("/new/.worktrees/agent-1");
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.confirm") }),
		);

		const route = {
			action: "project_move",
			agentId: "agent-1",
			sourceWindowLabel: "win-workspace-2",
			sourcePaneOwnerId: "desktop-2:agent:agent-1",
		};
		await waitFor(() =>
			expect(
				mocks.requestAgentSessionProjectMove.mock.calls.map(([call]) => call),
			).toEqual([
				{ ...route, step: "prepare" },
				{ ...route, step: "preview", projectId: "project-new" },
				{ ...route, step: "apply", plan: movePlan },
			]),
		);
		await waitFor(() => expect(rendered.queryByRole("dialog")).toBeNull());
	});

	it("cancels a scheduled Chat move in the source pane before showing the terminal", async () => {
		useStore.setState({
			agents: [
				{
					...target,
					atRest: {
						changeId: "change-1",
						askedRevision: 7,
						choice: { interactionProfile: "structured_protocol" },
						askedAtMs: 1,
						deadlineMs: 2,
					},
				},
			],
		});
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		fireEvent.pointerDown(
			screen.getByRole("button", { name: t("agents.runtime.viewLabel") }),
			{ button: 0 },
		);
		fireEvent.click(
			await screen.findByRole("menuitemradio", { name: t("common.terminal") }),
		);

		await waitFor(() =>
			expect(mocks.requestAgentSessionViewCommand).toHaveBeenCalledTimes(2),
		);
		expect(
			mocks.requestAgentSessionViewCommand.mock.calls.map(([call]) => call),
		).toEqual([
			expect.objectContaining({ action: "chat_handover", step: "cancel" }),
			expect.objectContaining({ action: "set_native_view", view: "terminal" }),
		]);
	});

	it("presents a Chat Agent's conversation without an Hmux binding", () => {
		useStore.setState({
			agents: [chatTarget],
			projects: [
				{
					id: "project-1",
					name: "Project",
					path: "/repo",
					kind: "local",
					isRepo: true,
				},
			],
		});

		render(<AgentSessionWindowRoot agentId="agent-1" />);

		const chat = screen.getByTestId("chat-view");
		expect(chat.dataset.agentId).toBe("agent-1");
		expect(chat.dataset.attachments).toBe("this_computer");
		expect(mocks.chatSession).toHaveBeenCalledWith("agent-1", chatProfile);
		expect(screen.queryByTestId("terminal-view")).toBeNull();
		expect(
			screen.queryByText(t("workspace.agentWindow.unavailable")),
		).toBeNull();
	});

	it("hands the source pane over only once the Chat shows its first page", async () => {
		mocks.autoChatReady = false;
		useStore.setState({ agents: [chatTarget] });
		const source = {
			windowLabel: "win-workspace-2",
			paneOwnerId: "desktop-2:agent:agent-1",
		};

		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel={source.windowLabel}
				sourcePaneOwnerId={source.paneOwnerId}
			/>,
		);

		await waitFor(() => expect(mocks.chatReady).toBeTypeOf("function"));
		expect(mocks.setAgentSessionSourceOpen).not.toHaveBeenCalledWith(
			"agent-1",
			source,
			true,
		);
		act(() => mocks.chatReady?.());
		await waitFor(() =>
			expect(mocks.setAgentSessionSourceOpen).toHaveBeenLastCalledWith(
				"agent-1",
				source,
				true,
			),
		);
	});

	it("follows the Agent's View into Chat and back instead of closing", async () => {
		const source = {
			windowLabel: "win-workspace-2",
			paneOwnerId: "desktop-2:agent:agent-1",
		};
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel={source.windowLabel}
				sourcePaneOwnerId={source.paneOwnerId}
			/>,
		);
		expect(screen.getByTestId("terminal-view")).toBeTruthy();
		await waitFor(() =>
			expect(mocks.setAgentSessionSourceOpen).toHaveBeenLastCalledWith(
				"agent-1",
				source,
				true,
			),
		);

		// The terminal's readiness never stands in for the Chat's first page.
		mocks.autoChatReady = false;
		act(() => {
			useStore.setState({ agents: [chatTarget] });
		});

		expect(screen.getByTestId("chat-view")).toBeTruthy();
		expect(screen.queryByTestId("terminal-view")).toBeNull();
		expect(mocks.setAgentSessionSourceOpen).toHaveBeenLastCalledWith(
			"agent-1",
			source,
			false,
		);
		act(() => mocks.chatReady?.());
		expect(mocks.setAgentSessionSourceOpen).toHaveBeenLastCalledWith(
			"agent-1",
			source,
			true,
		);

		act(() => {
			useStore.setState({ agents: [target] });
		});

		expect(screen.getByTestId("terminal-view")).toBeTruthy();
		expect(screen.queryByTestId("chat-view")).toBeNull();
		expect(mocks.close).not.toHaveBeenCalled();
		expect(mocks.restoreWindowAfterSecondaryClose).not.toHaveBeenCalled();
	});

	it("returns a Chat window's source pane on close without a terminal handoff", async () => {
		useStore.setState({ agents: [chatTarget] });
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);
		await vi.waitFor(() => expect(mocks.closeRequested).toBeTypeOf("function"));
		const preventDefault = vi.fn();

		await act(async () => {
			await mocks.closeRequested?.({ preventDefault });
		});

		expect(preventDefault).toHaveBeenCalledOnce();
		expect(mocks.beginLargeViewReturnToWindow).not.toHaveBeenCalled();
		expect(mocks.hide).toHaveBeenCalledOnce();
		expect(mocks.setAgentSessionSourceOpen).toHaveBeenLastCalledWith(
			"agent-1",
			{
				windowLabel: "win-workspace-2",
				paneOwnerId: "desktop-2:agent:agent-1",
			},
			false,
		);
		expect(mocks.chatUnmounted).toHaveBeenCalledOnce();
		expect(mocks.restoreWindowAfterSecondaryClose).toHaveBeenCalledWith(
			"win-workspace-2",
		);
		expect(
			mocks.restoreWindowAfterSecondaryClose.mock.invocationCallOrder[0],
		).toBeLessThan(mocks.settleDurableAppState.mock.invocationCallOrder[0]);
		expect(
			mocks.settleDurableAppState.mock.invocationCallOrder[0],
		).toBeLessThan(mocks.close.mock.invocationCallOrder[0]);
		expect(mocks.close).toHaveBeenCalledOnce();
		expect(screen.queryByTestId("chat-view")).toBeNull();
	});

	it("gives a Chat Agent the pane's toolbar, run in its source pane", async () => {
		useStore.setState({ agents: [chatTarget] });
		const rendered = render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		expect(
			rendered.container.querySelector("[data-agent-panel-toolbar]"),
		).toBeTruthy();
		expect(mocks.chatProps?.disabled).toBe(false);
		const view = screen.getByRole("combobox", {
			name: t("agents.runtime.viewLabel"),
		});
		chooseSelectValue(view, "terminal");

		await waitFor(() =>
			expect(mocks.requestAgentSessionChatPane).toHaveBeenCalledWith({
				action: "chat_pane",
				step: "run",
				command: { kind: "switch_to_terminal", sourceStopPolicy: "preserve" },
				agentId: "agent-1",
				sourceWindowLabel: "win-workspace-2",
				sourcePaneOwnerId: "desktop-2:agent:agent-1",
			}),
		);
	});

	it("offers to replace an active source the Chat pane refused to stop", async () => {
		useStore.setState({ agents: [chatTarget] });
		mocks.requestAgentSessionChatPane.mockResolvedValueOnce({
			kind: "runtime_transition_refused",
			refusal: {
				code: "agent_runtime_source_busy",
				message: "The source is busy.",
				details: {},
				sourceActive: { expectedSourceRevision: 7 },
			},
		});
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		chooseSelectValue(
			screen.getByRole("combobox", { name: t("agents.runtime.viewLabel") }),
			"terminal",
		);
		fireEvent.click(
			await screen.findByRole("button", {
				name: t("agents.runtime.discardSourceAction"),
			}),
		);

		await waitFor(() =>
			expect(mocks.requestAgentSessionChatPane).toHaveBeenLastCalledWith(
				expect.objectContaining({
					command: {
						kind: "switch_to_terminal",
						sourceStopPolicy: "discard",
						expectedSourceRevision: 7,
					},
				}),
			),
		);
	});

	it("runs /clear and the usage-limit recoveries on the source Chat pane", async () => {
		useStore.setState({ agents: [chatTarget] });
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);
		const props = mocks.chatProps as {
			onNewConversation?: () => void;
			recovery?: {
				switchAccount?: { targetName: string; run: () => void };
				signIn?: { label: string; run: () => void };
				answered?: boolean;
			};
		};
		expect(props.recovery?.switchAccount?.targetName).toBe("Work");
		expect(props.recovery?.answered).toBe(true);

		props.onNewConversation?.();
		props.recovery?.switchAccount?.run();
		props.recovery?.signIn?.run();

		const sent = mocks.requestAgentSessionChatPane.mock.calls.map(
			([request]) => (request.command as { kind: string }).kind,
		);
		expect(sent).toEqual([
			"new_conversation",
			"recovery_switch_account",
			"sign_in",
		]);
	});

	it("signs a remote backend's login in again in this window, and tells the source pane once it is", async () => {
		let say: ((state: BackendSignInState) => void) | undefined;
		mocks.runBackendSignIn.mockImplementation((_target, onState) => {
			say = onState;
			return { answer: vi.fn(), cancel: vi.fn() };
		});
		useStore.setState({
			agents: [
				{
					...chatTarget,
					// No project of this window says where it runs.
					projectId: "agent-1",
					interactionProfile: { ...chatProfile, backendProfileId: "build-box" },
					executionProfile: {
						kind: "credential_reference",
						// The pane says which folder this is; this window may not know.
						reference_id: "app-id",
						credential_generation: "generation-work",
					},
				},
			],
		});
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);
		act(() =>
			mocks.followChatPane?.(
				chatPanePresentation({
					recovery: {
						...chatPanePresentation().recovery,
						signInDirectory: "claude-work",
					},
					runtimeRepair: {
						change: "restart",
						cause: "sign_in",
						check: null,
						account: null,
						previousAccount: null,
						steps: ["sign_in", "choose_account"],
						resuming: false,
						resumeFailed: false,
						resumeReason: null,
						details: "",
					},
				}),
			),
		);
		const { runtimeRepair } = mocks.chatProps as {
			runtimeRepair: { run(step: string): void };
		};
		act(() => runtimeRepair.run("sign_in"));
		expect(screen.getByRole("dialog").textContent).toContain("build-box");
		expect(mocks.runBackendSignIn.mock.calls[0]?.[0]).toEqual({
			profileId: "build-box",
			provider: "claude",
			directory: "claude-work",
			again: true,
		});
		const sent = () =>
			mocks.requestAgentSessionChatPane.mock.calls.map(
				([request]) => (request.command as { kind: string }).kind,
			);
		expect(sent()).toEqual([]);
		await act(async () => say?.({ kind: "done", name: "work" }));
		expect(sent()).toEqual(["signed_in"]);
	});

	it("shows a runtime change that did not start the source Chat pane's session, and runs its ways on there", async () => {
		useStore.setState({ agents: [chatTarget] });
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);
		expect(mocks.chatProps?.runtimeRepair).toBeUndefined();
		const parked = {
			change: "restart",
			cause: "sign_in",
			check: null,
			account: null,
			previousAccount: null,
			steps: ["sign_in", "choose_account"],
			resuming: false,
			resumeFailed: false,
			resumeReason: null,
			details: "failure: credential_unavailable",
		};
		act(() =>
			mocks.followChatPane?.(chatPanePresentation({ runtimeRepair: parked })),
		);
		const view = () =>
			(
				mocks.chatProps as {
					runtimeRepair?: typeof parked & { run: (step: string) => void };
				}
			).runtimeRepair;
		expect(view()).toMatchObject(parked);
		view()?.run("sign_in");
		await waitFor(() =>
			expect(mocks.requestAgentSessionChatPane).toHaveBeenLastCalledWith(
				expect.objectContaining({ command: { kind: "sign_in" } }),
			),
		);
		act(() =>
			mocks.followChatPane?.(
				chatPanePresentation({
					runtimeRepair: { ...parked, steps: ["resume", "choose_account"] },
				}),
			),
		);
		view()?.run("resume");
		await waitFor(() =>
			expect(mocks.requestAgentSessionChatPane).toHaveBeenLastCalledWith(
				expect.objectContaining({ command: { kind: "resume_runtime_repair" } }),
			),
		);
	});

	it("gives a Chat Agent's composer the pane's launch pills, run in its source pane (#2718)", async () => {
		useStore.setState({ agents: [chatTarget] });
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);
		const pills = () =>
			(mocks.chatProps as { launchSelection?: AgentLaunchSelectionSurface })
				.launchSelection;
		expect(pills()?.presentation.model).toBe("gpt-5.5");

		act(() =>
			mocks.followLaunchPresentation?.(launchPresentation("gpt-5.5-mini")),
		);
		expect(pills()?.presentation.model).toBe("gpt-5.5-mini");

		await act(() =>
			pills()!.run({ kind: "select", field: "effort", value: "high" }),
		);
		expect(mocks.requestAgentSessionLaunchSelection).toHaveBeenCalledWith({
			action: "launch_selection",
			step: "run",
			command: { kind: "select", field: "effort", value: "high" },
			agentId: "agent-1",
			sourceWindowLabel: "win-workspace-2",
			sourcePaneOwnerId: "desktop-2:agent:agent-1",
		});

		// None while the pane publishes none.
		act(() => mocks.followLaunchPresentation?.(null));
		expect(pills()).toBeUndefined();
	});

	it("follows the Chat pane's locks and offers nothing before it publishes", () => {
		useStore.setState({ agents: [chatTarget] });
		mocks.chatPanePresentation = null;
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		const view = screen.getByRole("combobox", {
			name: t("agents.runtime.viewLabel"),
		});
		expect(view.hasAttribute("disabled")).toBe(true);
		expect(mocks.chatProps).toMatchObject({
			disabled: true,
			onNewConversation: undefined,
			recovery: undefined,
		});

		act(() =>
			mocks.followChatPane?.(chatPanePresentation({ newConversation: false })),
		);
		expect(view.hasAttribute("disabled")).toBe(false);
		expect(mocks.chatProps?.onNewConversation).toBeUndefined();

		act(() =>
			mocks.followChatPane?.(chatPanePresentation({ runtimeSwitchLocked: true })),
		);
		expect(view.hasAttribute("disabled")).toBe(true);
	});

	it("asks the source window to present a fork created from the large view", async () => {
		const rendered = render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		fireEvent.contextMenu(
			rendered.container.querySelector("[data-agent-panel-toolbar]")!,
		);
		fireEvent.click(await screen.findByRole("menuitem", { name: /Codex/ }));

		await waitFor(() =>
			expect(mocks.forkAgent).toHaveBeenCalledWith("agent-1", "codex"),
		);
		expect(mocks.requestAgentSessionForkPresentation).toHaveBeenCalledWith({
			agentId: "agent-1",
			forkedAgentId: "agent-fork",
			sourceWindowLabel: "win-workspace-2",
			sourcePaneOwnerId: "desktop-2:agent:agent-1",
		});
		expect(mocks.rehydrateDurableStore).toHaveBeenCalledOnce();
		expect(mocks.rehydrateDurableStore.mock.invocationCallOrder[0]).toBeLessThan(
			mocks.requestAgentSessionForkPresentation.mock.invocationCallOrder[0],
		);
	});

	it("shows a large-view fork presentation failure in the window where it was requested", async () => {
		mocks.requestAgentSessionForkPresentation.mockRejectedValueOnce(
			new Error("source pane is unavailable"),
		);
		const rendered = render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:agent-1"
			/>,
		);

		fireEvent.contextMenu(
			rendered.container.querySelector("[data-agent-panel-toolbar]")!,
		);
		fireEvent.click(await screen.findByRole("menuitem", { name: /Codex/ }));

		await waitFor(() =>
			expect(mocks.messageDialog).toHaveBeenCalledWith(
				t("workspace.agentWindow.forkPresentationFailed"),
				{ kind: "error" },
			),
		);
	});

	describe("when the Agent's session ended", () => {
		const source = { windowLabel: "main", paneOwnerId: "space-1:pane-1" };
		const on = (id: string, account: string, displayName?: string) =>
			managedAgentFixture({
				id,
				name: id,
				...(displayName ? { displayName } : {}),
				provider: "claude",
				conversationId: "conversation-1",
				sessionId: `session-${id}`,
				credentialId: account,
				runtimeBinding: managedBindingFixture({
					sessionId: `session-${id}`,
					credentialId: account,
				}),
			});
		const lead = on("lead", "account-a", "ai quant lead");
		const resumed = on("claude-1", "account-b");
		const shown = () => screen.getByTestId("terminal-view").dataset.sessionId;
		const open = () =>
			render(
				<AgentSessionWindowRoot
					agentId="lead"
					sourceWindowLabel={source.windowLabel}
					sourcePaneOwnerId={source.paneOwnerId}
				/>,
			);
		const end = async (...next: Agent[]) =>
			act(async () =>
				useStore.setState({
					agents: [lead, ...next],
					agentActivity: {
						lead: "exited",
						...Object.fromEntries(next.map(({ id }) => [id, "waiting"])),
					},
				}),
			);
		const pane = (paneId: string, agentId: string) => ({
			grid: { root: { type: "branch", data: [] } },
			panels: {
				[paneId]: {
					id: paneId,
					contentComponent: "agent",
					params: { agentRef: { agentId } },
				},
			},
		});

		beforeEach(() => {
			mocks.inspectConversation.mockReset().mockResolvedValue({
				sessionId: "session-claude-1",
				workspaceId: "workspace-1",
				providerId: "claude",
				conversationId: "conversation-1",
			});
			mocks.conversationWriter.mockReset().mockResolvedValue(null);
			mocks.agentSessionWindowIsOpen.mockReset().mockReturnValue(false);
			mocks.openAgentSessionWindow.mockClear();
			mocks.resolveMountedWorkspaceWindow
				.mockReset()
				.mockRejectedValue(new Error("no window answered"));
			mocks.followedSessionWindowAgent.mockReset().mockReturnValue(undefined);
			useContinuationProofs.setState({ proofs: {} });
			useContinuedConversations.setState({ continued: {} });
			useContinuedConversationNotes.setState({ agentIds: new Set() });
			useConversationWriterChecks.setState({ checks: {} });
			useStore.setState({
				agents: [lead],
				agentActivity: { lead: "waiting" },
				accounts: [
					{ id: "account-b", name: "Second", provider: "claude" },
				] as AccountProfile[],
				layouts: {},
			});
		});

		it("follows the conversation in place, with its pane, and says the account", async () => {
			// The pane it was opened from follows by itself, before or after.
			useStore.setState({ layouts: { "space-1": pane("pane-1", "claude-1") } });
			open();
			expect(shown()).toBe("session-lead");
			await end(resumed);

			expect(shown()).toBe("session-claude-1");
			expect(
				screen.getByText(t("sessions.continued.onAccount", { account: "Second" })),
			).toBeTruthy();
			// The pane stays this window's proxy, under the Agent both show now.
			expect(mocks.setAgentSessionSourceOpen).toHaveBeenCalledWith("lead", source, false);
			expect(mocks.setAgentSessionSourceOpen).toHaveBeenLastCalledWith(
				"claude-1",
				source,
				true,
			);
			expect(mocks.followSessionWindow).toHaveBeenLastCalledWith(
				mocks.windowLabel,
				"claude-1",
			);
			expect(mocks.close).not.toHaveBeenCalled();
		});

		it("still shows whom it followed to after its page was loaded again", async () => {
			useStore.setState({
				agents: [lead, resumed],
				agentActivity: { lead: "exited", "claude-1": "waiting" },
			});
			mocks.followedSessionWindowAgent.mockReturnValue("claude-1");
			open();
			await act(async () => {});
			expect(shown()).toBe("session-claude-1");
		});

		it("shows its first Agent again when that one is asked for", async () => {
			open();
			await end(resumed);
			useContinuedConversations.setState({
				continued: { lead: { nextAgentId: "claude-1" } },
			});
			const asked = mocks.subscribeAgentSessionSource.mock.calls
				.filter(([agentId]) => agentId === "lead")
				.pop()?.[1];
			await act(async () => asked?.(source));
			expect(shown()).toBe("session-lead");
			expect(mocks.forgetFollowed).toHaveBeenCalled();
		});

		it.each([
			["a pane", () => useStore.setState({
				spaces: [{ id: "space-2", name: "Other" }] as never,
				layouts: { "space-2": pane("pane-9", "claude-1") },
			})],
			["a large window", () => mocks.agentSessionWindowIsOpen.mockReturnValue(true)],
		])("names the Agent instead when %s shows it already", async (where, arrange) => {
			arrange();
			open();
			await end(resumed);
			expect(shown()).toBe("session-lead");
			const name = agentTitle(resumed, useStore.getState());
			fireEvent.click(
				screen.getByRole("button", {
					name: t("terminal.recovery.showAgent", { name }),
				}),
			);
			await waitFor(() =>
				expect(mocks.openAgentSessionWindow).toHaveBeenCalledWith(
					"claude-1",
					expect.any(String),
					// An open large window keeps the source it was opened from.
					where === "a pane" ? "space-2:pane-9" : source.paneOwnerId,
					"main",
				),
			);
		});

		it("opens that Agent from the window that shows its pane", async () => {
			mocks.resolveMountedWorkspaceWindow.mockResolvedValue({
				windowLabel: "win-1-1",
			});
			useStore.setState({
				spaces: [{ id: "space-2", name: "Other" }] as never,
				layouts: { "space-2": pane("pane-9", "claude-1") },
			});
			open();
			await end(resumed);
			const name = agentTitle(resumed, useStore.getState());
			fireEvent.click(
				screen.getByRole("button", {
					name: t("terminal.recovery.showAgent", { name }),
				}),
			);
			await waitFor(() =>
				expect(mocks.openAgentSessionWindow).toHaveBeenCalledWith(
					"claude-1",
					expect.any(String),
					"space-2:pane-9",
					"win-1-1",
				),
			);
			expect(mocks.resolveMountedWorkspaceWindow).toHaveBeenCalledWith("space-2");
		});

		it("has the pane's end bar: Resume when nobody holds the conversation", async () => {
			open();
			await end();
			expect(
				screen.getByRole("button", { name: t("terminal.recovery.resume") }),
			).toBeTruthy();
		});

		it("offers a held restart in the large window only after 30 seconds and only once", async () => {
			open();
			vi.useFakeTimers();
			try {
				act(() => useStore.setState({ agentRuntimeLaunchPresentation: applyingRestartFixture(lead) }));
				expect(screen.queryByText(t("agents.restart.restarting"))).toBeNull();
				await end();
				const button = { name: t("agents.restart.finish") };
				expect(screen.getByText(t("agents.restart.restarting"))).toBeTruthy();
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
				act(() => useStore.setState({ agentRuntimeLaunchPresentation: {} }));
			}
		});

		it("closes the window when a session the app cannot list holds it", async () => {
			mocks.conversationWriter.mockResolvedValue({
				sessionId: "session-elsewhere",
				workspaceId: "workspace-1",
			});
			open();
			await end();
			expect(
				screen.queryByRole("button", { name: t("terminal.recovery.resume") }),
			).toBeNull();
			expect(
				screen.getByText(t("terminal.recovery.heldElsewhere")),
			).toBeTruthy();
			fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
			expect(mocks.close).toHaveBeenCalledOnce();
		});
	});

	it("detaches the presentation safely when the Agent is deleted", () => {
		render(<AgentSessionWindowRoot agentId="agent-1" />);
		expect(screen.getByTestId("terminal-view")).toBeTruthy();

		act(() => {
			useStore.setState({ agents: [] });
		});

		expect(screen.queryByTestId("terminal-view")).toBeNull();
		expect(screen.getAllByText("삭제된 에이전트입니다")).toHaveLength(2);
	});

	it("retires the structured surface before returning focus and closing", async () => {
		mocks.markLargeSurfaceRetired.mockImplementation(async () => {
			expect(mocks.terminalUnmounted).toHaveBeenCalledOnce();
		});
		mocks.restoreWindowAfterSecondaryClose.mockImplementation(async () => {
			expect(mocks.markLargeSurfaceRetired).toHaveBeenCalledOnce();
		});
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:1"
			/>,
		);
		await vi.waitFor(() => expect(mocks.closeRequested).toBeTypeOf("function"));
		const preventDefault = vi.fn();

		await act(async () => {
			await mocks.closeRequested?.({ preventDefault });
		});

		expect(preventDefault).toHaveBeenCalledOnce();
		expect(mocks.beginLargeViewReturnToWindow).toHaveBeenCalledWith(
			{
				workspaceId: "workspace-1",
				sessionId: "session-1",
				sourcePaneOwnerId: "desktop-2:agent:1",
			},
			"win-session-agent-1",
			"win-workspace-2",
		);
		expect(mocks.setAgentSessionSourceOpen).toHaveBeenCalledWith(
			"agent-1",
			{
				windowLabel: "win-workspace-2",
				paneOwnerId: "desktop-2:agent:1",
			},
			false,
		);
		expect(
			mocks.setAgentSessionSourceOpen.mock.invocationCallOrder[
				mocks.setAgentSessionSourceOpen.mock.invocationCallOrder.length - 1
			],
		).toBeLessThan(
			mocks.beginLargeViewReturnToWindow.mock.invocationCallOrder[0],
		);
		expect(mocks.restoreWindowAfterSecondaryClose).toHaveBeenCalledWith(
			"win-workspace-2",
		);
		expect(mocks.settleDurableAppState).toHaveBeenCalledOnce();
		expect(
			mocks.beginLargeViewReturnToWindow.mock.invocationCallOrder[0],
		).toBeLessThan(mocks.terminalUnmounted.mock.invocationCallOrder[0]);
		expect(
			mocks.markLargeSurfaceRetired.mock.invocationCallOrder[0],
		).toBeLessThan(
			mocks.restoreWindowAfterSecondaryClose.mock.invocationCallOrder[0],
		);
		expect(
			mocks.restoreWindowAfterSecondaryClose.mock.invocationCallOrder[0],
		).toBeLessThan(mocks.settleDurableAppState.mock.invocationCallOrder[0]);
		expect(
			mocks.settleDurableAppState.mock.invocationCallOrder[0],
		).toBeLessThan(mocks.close.mock.invocationCallOrder[0]);
		expect(mocks.close).toHaveBeenCalledOnce();
		expect(screen.queryByTestId("terminal-view")).toBeNull();
	});

	it("keeps the native window open until durable app state settles", async () => {
		let releaseDurable!: () => void;
		mocks.settleDurableAppState.mockImplementationOnce(
			() =>
				new Promise<void>((resolve) => {
					releaseDurable = resolve;
				}),
		);
		render(<AgentSessionWindowRoot agentId="agent-1" />);
		await vi.waitFor(() => expect(mocks.closeRequested).toBeTypeOf("function"));

		let closing: Promise<void> | undefined;
		act(() => {
			closing = mocks.closeRequested?.({ preventDefault: vi.fn() });
		});
		await waitFor(() =>
			expect(mocks.restoreWindowAfterSecondaryClose).toHaveBeenCalledOnce(),
		);

		expect(mocks.close).not.toHaveBeenCalled();
		releaseDurable();
		await act(async () => {
			await closing;
		});
		expect(mocks.close).toHaveBeenCalledOnce();
	});

	it("conceals the native window before the source renderer remounts", async () => {
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:1"
			/>,
		);
		await vi.waitFor(() => expect(mocks.closeRequested).toBeTypeOf("function"));

		await act(async () => {
			await mocks.closeRequested?.({ preventDefault: vi.fn() });
		});

		expect(mocks.hide).toHaveBeenCalledOnce();
		const hideOrder = mocks.hide.mock.invocationCallOrder[0];
		const sourceRemountCall =
			mocks.setAgentSessionSourceOpen.mock.calls.findIndex(
				([, , open], index) =>
					open === false &&
					mocks.setAgentSessionSourceOpen.mock.invocationCallOrder[index] >
						hideOrder,
			);
		expect(sourceRemountCall).toBeGreaterThanOrEqual(0);
		expect(hideOrder).toBeLessThan(
			mocks.setAgentSessionSourceOpen.mock.invocationCallOrder[
				sourceRemountCall
			],
		);
		expect(hideOrder).toBeLessThan(
			mocks.beginLargeViewReturnToWindow.mock.invocationCallOrder[0],
		);
	});

	it("remounts before revealing the large window when native close fails", async () => {
		const error = vi.spyOn(console, "error").mockImplementation(() => {});
		mocks.close.mockRejectedValueOnce(new Error("close failed"));
		mocks.show.mockImplementation(async () => {
			expect(screen.getByTestId("terminal-view")).toBeTruthy();
		});
		try {
			render(
				<AgentSessionWindowRoot
					agentId="agent-1"
					sourceWindowLabel="win-workspace-2"
					sourcePaneOwnerId="desktop-2:agent:1"
				/>,
			);
			await vi.waitFor(() =>
				expect(mocks.closeRequested).toBeTypeOf("function"),
			);

			await act(async () => {
				await mocks.closeRequested?.({ preventDefault: vi.fn() });
			});

			expect(mocks.hide).toHaveBeenCalledOnce();
			expect(mocks.show).toHaveBeenCalledOnce();
			expect(mocks.unminimize).toHaveBeenCalledOnce();
			expect(mocks.setFocus).toHaveBeenCalledOnce();
			expect(mocks.show.mock.invocationCallOrder[0]).toBeLessThan(
				mocks.setFocus.mock.invocationCallOrder[0],
			);
			expect(mocks.setAgentSessionSourceOpen).toHaveBeenLastCalledWith(
				"agent-1",
				{
					windowLabel: "win-workspace-2",
					paneOwnerId: "desktop-2:agent:1",
				},
				true,
			);
		} finally {
			error.mockRestore();
		}
	});

	it("reprepares the large-view return before closing after a durability failure", async () => {
		const error = vi.spyOn(console, "error").mockImplementation(() => {});
		mocks.settleDurableAppState.mockRejectedValue(
			new Error("durable write failed"),
		);
		try {
			render(
				<AgentSessionWindowRoot
					agentId="agent-1"
					sourceWindowLabel="win-workspace-2"
					sourcePaneOwnerId="desktop-2:agent:1"
				/>,
			);
			await vi.waitFor(() =>
				expect(mocks.closeRequested).toBeTypeOf("function"),
			);

			await act(async () => {
				await mocks.closeRequested?.({ preventDefault: vi.fn() });
			});
			expect(mocks.close).not.toHaveBeenCalled();
			expect(screen.getByTestId("terminal-view")).toBeTruthy();

			await act(async () => {
				await mocks.closeRequested?.({ preventDefault: vi.fn() });
			});

			expect(mocks.hide).toHaveBeenCalledTimes(2);
			expect(mocks.beginLargeViewReturnToWindow).toHaveBeenCalledTimes(2);
			expect(mocks.settleDurableAppState).toHaveBeenCalledTimes(2);
			expect(mocks.close).toHaveBeenCalledOnce();
			expect(mocks.setAgentSessionSourceOpen).toHaveBeenLastCalledWith(
				"agent-1",
				{
					windowLabel: "win-workspace-2",
					paneOwnerId: "desktop-2:agent:1",
				},
				false,
			);
			expect(screen.queryByTestId("terminal-view")).toBeNull();
		} finally {
			error.mockRestore();
		}
	});

	it("does not signal or focus the source before structured detach completes", async () => {
		let finishRetirement!: () => void;
		mocks.structuredSurfaceRetirement = new Promise<void>((resolve) => {
			finishRetirement = resolve;
		});
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:1"
			/>,
		);
		await vi.waitFor(() => expect(mocks.closeRequested).toBeTypeOf("function"));
		let closing: Promise<void> | undefined;
		act(() => {
			closing = mocks.closeRequested?.({ preventDefault: vi.fn() });
		});
		await waitFor(() => expect(mocks.terminalUnmounted).toHaveBeenCalledOnce());

		expect(mocks.markLargeSurfaceRetired).not.toHaveBeenCalled();
		expect(mocks.restoreWindowAfterSecondaryClose).not.toHaveBeenCalled();

		finishRetirement();
		await act(async () => {
			await closing;
		});

		expect(mocks.markLargeSurfaceRetired).toHaveBeenCalledOnce();
		expect(
			mocks.markLargeSurfaceRetired.mock.invocationCallOrder[0],
		).toBeLessThan(
			mocks.restoreWindowAfterSecondaryClose.mock.invocationCallOrder[0],
		);
		expect(mocks.close).toHaveBeenCalledOnce();
	});

	it("does not claim retirement when structured detach fails", async () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		let failRetirement!: (error: Error) => void;
		mocks.structuredSurfaceRetirement = new Promise<void>(
			(_resolve, reject) => {
				failRetirement = reject;
			},
		);
		try {
			render(
				<AgentSessionWindowRoot
					agentId="agent-1"
					sourceWindowLabel="win-workspace-2"
					sourcePaneOwnerId="desktop-2:agent:1"
				/>,
			);
			await vi.waitFor(() =>
				expect(mocks.closeRequested).toBeTypeOf("function"),
			);

			let closing: Promise<void> | undefined;
			act(() => {
				closing = mocks.closeRequested?.({ preventDefault: vi.fn() });
			});
			await waitFor(() =>
				expect(mocks.terminalUnmounted).toHaveBeenCalledOnce(),
			);
			failRetirement(new Error("detach failed"));
			await act(async () => {
				await closing;
			});

			expect(mocks.markLargeSurfaceRetired).not.toHaveBeenCalled();
			expect(mocks.restoreWindowAfterSecondaryClose).toHaveBeenCalledOnce();
			expect(mocks.close).toHaveBeenCalledOnce();
			expect(warn).toHaveBeenCalledWith(
				"[hmux] failed to retire the large structured surface",
				expect.any(Error),
			);
		} finally {
			warn.mockRestore();
		}
	});

	it("does not forget a failed predecessor retirement after reattach", async () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		try {
			render(
				<AgentSessionWindowRoot
					agentId="agent-1"
					sourceWindowLabel="win-workspace-2"
					sourcePaneOwnerId="desktop-2:agent:1"
				/>,
			);
			await vi.waitFor(() =>
				expect(mocks.structuredSurfaceRetirementReporter).toBeTypeOf(
					"function",
				),
			);

			let rejectPredecessor!: (error: Error) => void;
			const predecessorRetirement = new Promise<void>((_resolve, reject) => {
				rejectPredecessor = reject;
			});
			mocks.structuredSurfaceRetirementReporter?.(predecessorRetirement);
			rejectPredecessor(new Error("predecessor detach failed"));
			await act(async () => {
				await predecessorRetirement.catch(() => {});
			});

			await vi.waitFor(() =>
				expect(mocks.closeRequested).toBeTypeOf("function"),
			);
			await act(async () => {
				await mocks.closeRequested?.({ preventDefault: vi.fn() });
			});

			expect(mocks.markLargeSurfaceRetired).not.toHaveBeenCalled();
			expect(warn).toHaveBeenCalledWith(
				"[hmux] failed to retire the large structured surface",
				expect.any(Error),
			);
		} finally {
			warn.mockRestore();
		}
	});

	it("closes without advancing the return timeout when the exact source acknowledges", async () => {
		const actual = await vi.importActual<
			typeof import("@/lib/workspace/window/largeViewReturnHandoff")
		>("@/lib/workspace/window/largeViewReturnHandoff");
		let readyListener: ((payload: unknown) => void) | undefined;
		let prepareListener: ((payload: unknown) => void) | undefined;
		const requestBackend: LargeViewReturnLifecycleRequestBackend = {
			listenReady: async (listener) => {
				readyListener = listener;
				return () => {};
			},
			emitPrepare: async (_targetWindowLabel, payload) => {
				prepareListener?.(payload);
			},
			emitRetired: vi.fn(async () => {}),
		};
		const sourceBackend: LargeViewReturnLifecycleSourceBackend = {
			listenPrepare: async (listener) => {
				prepareListener = listener;
				return () => {};
			},
			emitReady: vi.fn(async (_windowLabel, payload) => {
				readyListener?.(payload);
			}),
			listenRetired: async () => () => {},
		};
		const visibility = { conceal: vi.fn(), reveal: vi.fn() };
		const transaction = new LargeViewReturnSourceTransaction(visibility);
		// The clock reads Date.now lazily: the close below runs under fake timers.
		const coordinator = new LargeViewReturnSourceCoordinator(() => true, {
			now: () => Date.now(),
			setTimer: (callback, delayMs) => setTimeout(callback, delayMs),
			clearTimer: (timer) => clearTimeout(timer),
		});
		coordinator.register({
			workspaceId: "workspace-1",
			sessionId: "session-1",
			sourcePaneOwnerId: "desktop-2:agent:1",
			legacyEligible: () => false,
			prepare: (generation) => {
				if (!transaction.prepare(generation)) return false;
				return () => transaction.complete(generation);
			},
		});
		const stopSource = actual.subscribeLargeViewReturnLifecycleRequests(
			{
				prepare: (request) => coordinator.prepare(request),
				retired: (request) => coordinator.retired(request),
			},
			sourceBackend,
			() => Date.now(),
		);
		await vi.waitFor(() => expect(prepareListener).toBeTypeOf("function"));
		mocks.beginLargeViewReturnToWindow.mockImplementation(
			(identity, replyWindowLabel, targetWindowLabel) =>
				actual.beginLargeViewReturnToWindow(
					identity,
					replyWindowLabel,
					targetWindowLabel,
					requestBackend,
				),
		);
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:1"
			/>,
		);
		await vi.waitFor(() => expect(mocks.closeRequested).toBeTypeOf("function"));

		vi.useFakeTimers();
		vi.setSystemTime(10_000);
		try {
			await act(async () => {
				await mocks.closeRequested?.({ preventDefault: vi.fn() });
			});

			expect(Date.now()).toBe(10_000);
			expect(sourceBackend.emitReady).toHaveBeenCalledOnce();
			expect(visibility.conceal).toHaveBeenCalledOnce();
			expect(mocks.close).toHaveBeenCalledOnce();
		} finally {
			vi.useRealTimers();
			stopSource();
			coordinator.dispose();
			transaction.dispose();
		}
	});

	it("coalesces repeated native close requests into one return transaction", async () => {
		let acknowledge!: (value: PreparedLargeViewReturn | undefined) => void;
		mocks.beginLargeViewReturnToWindow.mockImplementation(
			() =>
				new Promise((resolve) => {
					acknowledge = resolve;
				}),
		);
		render(
			<AgentSessionWindowRoot
				agentId="agent-1"
				sourceWindowLabel="win-workspace-2"
				sourcePaneOwnerId="desktop-2:agent:1"
			/>,
		);
		await vi.waitFor(() => expect(mocks.closeRequested).toBeTypeOf("function"));
		const firstPreventDefault = vi.fn();
		const secondPreventDefault = vi.fn();

		const first = mocks.closeRequested?.({
			preventDefault: firstPreventDefault,
		});
		await vi.waitFor(() =>
			expect(mocks.beginLargeViewReturnToWindow).toHaveBeenCalledOnce(),
		);
		const second = mocks.closeRequested?.({
			preventDefault: secondPreventDefault,
		});

		expect(mocks.beginLargeViewReturnToWindow).toHaveBeenCalledOnce();
		expect(firstPreventDefault).toHaveBeenCalledOnce();
		expect(secondPreventDefault).toHaveBeenCalledOnce();
		acknowledge({
			generation: "return-coalesced",
			markLargeSurfaceRetired: mocks.markLargeSurfaceRetired,
		});
		await act(async () => {
			await Promise.all([first, second]);
		});
		expect(mocks.markLargeSurfaceRetired).toHaveBeenCalledOnce();
		expect(mocks.restoreWindowAfterSecondaryClose).toHaveBeenCalledOnce();
		expect(mocks.close).toHaveBeenCalledOnce();
	});
});
