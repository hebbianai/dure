// @vitest-environment jsdom
import { readAgentLoad } from "@/lib/ipc/dureAgentLoad";
import { applyingRestartFixture } from "@/test/managedRehostFixtures";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { WorkSide } from "@/components/work/WorkSide";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { currentLang, setLang, t } from "@/lib/i18n";
import {
	DureAgentRuntimeSourceActiveError,
	type DureAgentRuntimeTransitionResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import type { WorkClaimListResultV1 } from "@/lib/ipc/dureWorkClaims";
import type { GitHubIssueSummary } from "@/lib/ipc/github";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { conversationKey } from "@/lib/team/teamModel";
import type { InspectedAgentLaunchSelection } from "@/lib/work/workSideAbout";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { workTeamGithubCache } from "@/lib/work/workTeamGithub";
import { useStore } from "@/store";
import { managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { openSelect } from "@/test/select";
import type {
	Agent,
	AgentRuntimeBindingV1,
	Project,
} from "@/types";
import { chooseFromSideMore, sideMore } from "@/test/workSideMore";

type ManagedSshBinding = Extract<
	AgentRuntimeBindingV1,
	{ runtime: "hmux_managed_v1"; source: "ssh" }
>;

function sshBindingFixture(
	patch: Partial<ManagedSshBinding> = {},
): ManagedSshBinding {
	return {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "ssh",
		hostId: "ssh-dev",
		sessionId: "sess-remote",
		workspaceId: "ws-remote",
		createIdempotencyKey: "create-remote-1",
		commandBridgeNonce: "nonce-remote-1",
		...patch,
	};
}

vi.mock("@/lib/ipc/dureAgentLoad", () => ({ readAgentLoad: vi.fn(async () => undefined) }));

const mocks = vi.hoisted(() => ({
	revealAgent: vi.fn(),
	openAgentSessionWindow: vi.fn(),
	transitionAgentRuntime: vi.fn<
		(request: unknown) => Promise<DureAgentRuntimeTransitionResultV1>
	>(),
	transitionAgentRuntimeAtRest: vi.fn<(request: unknown) => Promise<unknown>>(),
	openAgentUpdate: vi.fn(),
	olderAgents: [] as { agentId: string }[],
	accountSwitcher: vi.fn(),
	conversationProps: vi.fn(),
	readWorkClaims: vi.fn<() => Promise<WorkClaimListResultV1>>(),
	ghIssueSummaries: vi.fn<
		(
			repo: string,
			numbers: readonly number[],
		) => Promise<ReadonlyMap<number, GitHubIssueSummary> | null>
	>(),
	inspectLaunch: vi.fn<
		(
			agentId: string,
			profileId: string,
		) => Promise<InspectedAgentLaunchSelection | undefined>
	>(),
	updateLaunch: vi.fn<
		(
			agentId: string,
			field: "model" | "effort",
			value: string | null,
			options?: unknown,
		) => Promise<{ error?: string }>
	>(),
	stopAndKeepAgent: vi.fn<
		(
			agent: Agent,
			createClient?: unknown,
			options?: { backendProfileId?: string },
		) => Promise<{ alreadyStopped: boolean }>
	>(),
	resumeAgent: vi.fn<() => Promise<void>>(),
}));

vi.mock("@/lib/agents/nextUpNavigation", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@/lib/agents/nextUpNavigation")>();
	return {
		...actual,
		revealAgent: (agentId: string) => mocks.revealAgent(agentId),
	};
});

vi.mock("@/lib/workspace/window/windows", async (importOriginal) => {
	const actual =
		await importOriginal<typeof import("@/lib/workspace/window/windows")>();
	return {
		...actual,
		openAgentSessionWindow: (...args: unknown[]) =>
			mocks.openAgentSessionWindow(...args),
	};
});

vi.mock("@/lib/agents/agentRuntimeTransitionAction", async (importOriginal) => {
	const actual =
		await importOriginal<
			typeof import("@/lib/agents/agentRuntimeTransitionAction")
		>();
	return {
		...actual,
		transitionAgentRuntime: (request: unknown) =>
			mocks.transitionAgentRuntime(request),
		transitionAgentRuntimeAtRest: (request: unknown) =>
			mocks.transitionAgentRuntimeAtRest(request),
	};
});

vi.mock("@/lib/agents/agentUpdateRun", () => ({
	openAgentUpdate: () => mocks.openAgentUpdate(),
}));

vi.mock("@/components/agents/useAgentUpdate", () => ({
	useOlderAgents: () => mocks.olderAgents,
	useAgentRestart: () => ({}),
}));

vi.mock("@/components/agents/useAgentAccountSwitch", () => ({
	useAgentAccountSwitch: ({ agent }: { agent: Agent }) => {
		mocks.accountSwitcher(agent.id);
		return {
			switcher: {
				agentId: agent.id,
				provider: agent.provider,
				accounts: [],
				followsGlobal: false,
				accountBusy: false,
				disabled: false,
				disabledTitle: "Account",
				onSwitch: vi.fn(),
				onApplyNow: vi.fn(),
				onCancel: vi.fn(),
			},
			mustShow: false,
			dialog: null,
		};
	},
}));

vi.mock("@/components/agents/AgentCredentialSwitcher", () => ({
	AgentCredentialSwitcher: ({
		agentId,
		variant,
	}: {
		agentId?: string;
		variant?: string;
	}) => (
		<button type="button" data-testid="account-switcher" data-variant={variant}>
			{`account:${agentId}`}
		</button>
	),
}));

vi.mock("@/components/work/WorkBackgroundWork", () => ({
	WorkBackgroundWork: () => null,
}));

vi.mock("@/components/work/WorkConversation", () => ({
	WorkConversation: (props: {
		agent: Agent;
		composerPlaceholder?: string;
		composerHint?: string;
		forceTerminal?: boolean;
		hideRequestCards?: boolean;
		focusTerminalToken?: number;
		onShowTerminal?: () => void;
	}) => {
		mocks.conversationProps(props);
		return (
			<div
				data-testid="work-session"
				data-placeholder={props.composerPlaceholder ?? ""}
				data-hint={props.composerHint ?? ""}
				data-force-terminal={String(!!props.forceTerminal)}
				data-hide-request-cards={String(!!props.hideRequestCards)}
				data-focus-terminal-token={String(props.focusTerminalToken ?? "")}
			>
				{`session:${props.agent.id}`}
				{props.onShowTerminal && (
					<button
						type="button"
						data-testid="continue-in-terminal"
						onClick={props.onShowTerminal}
					>
						Continue in terminal
					</button>
				)}
			</div>
		);
	},
}));

vi.mock("@/lib/ipc/dureWorkClaims", async (importOriginal) => {
	const actual =
		await importOriginal<typeof import("@/lib/ipc/dureWorkClaims")>();
	return {
		...actual,
		readWorkClaims: () => mocks.readWorkClaims(),
	};
});

vi.mock("@/lib/ipc/github", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@/lib/ipc/github")>();
	return {
		...actual,
		ghIssueSummaries: (repo: string, numbers: readonly number[]) =>
			mocks.ghIssueSummaries(repo, numbers),
	};
});

vi.mock("@/lib/work/workSideAbout", async (importOriginal) => {
	const actual =
		await importOriginal<typeof import("@/lib/work/workSideAbout")>();
	return {
		...actual,
		inspectAgentLaunchSelection: (agentId: string, profileId: string) =>
			mocks.inspectLaunch(agentId, profileId),
		updateAgentLaunchSelection: (
			agentId: string,
			field: "model" | "effort",
			value: string | null,
			options?: unknown,
		) => mocks.updateLaunch(agentId, field, value, options),
		stopAndKeepAgent: (
			agent: Agent,
			createClient?: unknown,
			options?: { backendProfileId?: string },
		) => mocks.stopAndKeepAgent(agent, createClient, options),
	};
});

vi.mock("@/components/sessions/useEndedSessionRecovery", () => ({
	useEndedSessionRecovery: () => ({
		recovery: { resume: () => mocks.resumeAgent() },
		signInRequired: false,
	}),
	resumeEndedAgent: () => mocks.resumeAgent(),
}));

const project: Project = {
	id: "proj-1",
	name: "dure",
	kind: "local",
	path: "/tmp/dure",
	isRepo: true,
};

const agentA: Agent = {
	id: "agent-a",
	name: "login-fix",
	provider: "claude",
	projectId: project.id,
	sessionId: "session-a",
	sessionKind: "pty",
	worktreePath: "/tmp/dure/.worktrees/login-fix",
	branch: "agent/login-fix",
};

const agentB: Agent = {
	id: "agent-b",
	name: "release-notes",
	provider: "codex",
	projectId: project.id,
	sessionId: "session-b",
	sessionKind: "pty",
	worktreePath: "/tmp/dure/.worktrees/release-notes",
	branch: "agent/release-notes",
};

function directRow(agent: Agent): WorkRow {
	return {
		key: `local\n${agent.id}`,
		waits: false,
		agent: {
			id: agent.id,
			profile: "local",
			managed: false,
			leads: false,
			needsPerson: false,
			session: "live",
			app: agent,
		},
		direct: {
			key: `local\nc-${agent.id}`,
			conversation: `c-${agent.id}`,
			kind: "dm",
			with: [{ principal: `p-${agent.id}`, kind: "agent", agentId: agent.id, name: agent.name }],
			newest: { seq: 1, atMs: 1000, author: `p-${agent.id}`, text: "Ready", files: 0 },
			unread: 0,
			lastReadSeq: 1,
			source: { profile: "local" },
			notSent: false,
		},
	};
}

function renderConversation(row: WorkRow) {
	return render(
		<TooltipProvider>
			<WorkDirectConversation row={row} />
		</TooltipProvider>,
	);
}

describe("WorkSide right panel", () => {
	beforeEach(() => {
		workTeamGithubCache.clear();
		mocks.revealAgent.mockReset();
		mocks.openAgentSessionWindow.mockReset();
		mocks.transitionAgentRuntime.mockReset();
	mocks.transitionAgentRuntimeAtRest.mockReset();
		mocks.openAgentUpdate.mockReset();
		mocks.olderAgents = [];
		mocks.accountSwitcher.mockReset();
		mocks.conversationProps.mockReset();
		mocks.readWorkClaims.mockReset();
		mocks.readWorkClaims.mockResolvedValue({ claims: [], complete: true });
		mocks.ghIssueSummaries.mockReset();
		mocks.ghIssueSummaries.mockResolvedValue(new Map());
		mocks.inspectLaunch.mockReset();
		mocks.inspectLaunch.mockResolvedValue(undefined);
		mocks.updateLaunch.mockReset();
		mocks.updateLaunch.mockResolvedValue({});
		mocks.stopAndKeepAgent.mockReset();
		mocks.stopAndKeepAgent.mockResolvedValue({ alreadyStopped: false });
		mocks.resumeAgent.mockReset();
		mocks.resumeAgent.mockResolvedValue(undefined);
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		useAgentAttention.setState({ displayStates: {} });
		useStore.setState({
			projects: [project],
			agents: [agentA, agentB],
			agentRuntimeLaunchPresentation: {},
			sessionAgentRuntimeState: {},
		});
	});

	afterEach(() => {
		cleanup();
		workTeamGithubCache.clear();
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
	});

	it("opens at Work with the session composer placeholder, header controls, and one close button while hiding the header trigger", () => {
		const managedA: Agent = {
			...agentA,
			conversationId: "conv-a",
			runtimeBinding: managedBindingFixture({
				sessionId: agentA.sessionId,
				workspaceId: "ws-1",
				conversationIdentity: {
					...stopFenceFixture({ terminalEpoch: "epoch-a" }),
					schemaVersion: 1,
					sessionId: agentA.sessionId,
					workspaceId: "ws-1",
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
					providerId: "claude",
					conversationId: "conv-a",
				},
			}),
		};
		const runningA: HmuxAgentRuntimeState = {
			terminalEpoch: "epoch-a",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			lifecycle: "running",
			activity: "working",
			attention: "none",
		};
		useStore.setState({
			agents: [managedA, agentB],
			sessionAgentRuntimeState: { [managedA.sessionId]: runningA },
		});
		useAgentAttention.setState({ displayStates: { [managedA.id]: "working" } });
		renderConversation(directRow(managedA));

		const showWork = screen.getByRole("button", { name: t("work.conversation.showWork") });
		fireEvent.click(showWork);

		expect(screen.queryByRole("button", { name: t("work.conversation.showWork") })).toBeNull();
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		const tabs = within(aside).getAllByRole("tab");
		expect(tabs.map((tab) => tab.textContent)).toEqual([
			t("work.side.tab.work"),
			t("work.side.tab.files"),
			t("work.side.tab.about"),
		]);
		expect(tabs[0].getAttribute("aria-selected")).toBe("true");

		const session = within(aside).getByTestId("work-session");
		expect(session.getAttribute("data-placeholder")).toBe(
			t("work.side.work.composerPlaceholder"),
		);
		expect(session.getAttribute("data-hint")).toBe(
			t("work.side.work.composerHint"),
		);
		expect(session.getAttribute("data-force-terminal")).toBe("false");
		expect(session.textContent).toContain("session:agent-a");
		expect(aside.querySelector('[data-slot="work-agent-card"]')).toBeNull();

		// Work tab header shows the view switch, and the menu with Open in a large
		// window beside Close.
		const header = aside.querySelector("header") as HTMLElement;
		const viewControl = within(header).getByRole("button", {
			name: t("agents.runtime.viewLabel"),
		});
		const moreButton = sideMore(header);
		const closeButton = within(header).getByRole("button", {
			name: t("common.close"),
		});
		expect(
			viewControl.compareDocumentPosition(moreButton) &
				Node.DOCUMENT_POSITION_FOLLOWING,
		).toBeTruthy();
		expect(
			moreButton.compareDocumentPosition(closeButton) &
				Node.DOCUMENT_POSITION_FOLLOWING,
		).toBeTruthy();

		chooseFromSideMore(header, t("terminal.largeView.open"));
		expect(mocks.openAgentSessionWindow).toHaveBeenCalledWith(
			managedA.id,
			managedA.name,
			undefined,
		);

		// Switching to Files hides the Work-tab header controls.
		fireEvent.click(within(aside).getByRole("tab", { name: t("work.side.tab.files") }));
		expect(
			within(header).queryByRole("button", { name: t("agents.runtime.viewLabel") }),
		).toBeNull();

		// One close button closes the side and restores "Show its work" in the head.
		fireEvent.click(within(aside).getByRole("button", { name: t("common.close") }));
		expect(screen.queryByRole("complementary", { name: t("work.side.label") })).toBeNull();
		expect(screen.getByRole("button", { name: t("work.conversation.showWork") })).toBeTruthy();
	});

	it("switches a local managed native agent between Conversation and Terminal in place from the Work tab header", async () => {
		const managedA: Agent = {
			...agentA,
			conversationId: "conv-a",
			runtimeBinding: managedBindingFixture({
				sessionId: agentA.sessionId,
				workspaceId: "ws-1",
				conversationIdentity: {
					...stopFenceFixture({ terminalEpoch: "epoch-a" }),
					schemaVersion: 1,
					sessionId: agentA.sessionId,
					workspaceId: "ws-1",
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
					providerId: "claude",
					conversationId: "conv-a",
				},
			}),
		};
		const runningA: HmuxAgentRuntimeState = {
			terminalEpoch: "epoch-a",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			lifecycle: "running",
			activity: "waiting",
			attention: "none",
		};
		useStore.setState({
			agents: [managedA, agentB],
			sessionAgentRuntimeState: { [managedA.sessionId]: runningA },
		});
		useAgentAttention.setState({ displayStates: { [managedA.id]: "waiting" } });
		useWorkSideStore.getState().openTab(directRow(managedA).key, "work");
		const { rerender } = renderConversation(directRow(managedA));

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(within(aside).getByTestId("work-session").getAttribute("data-force-terminal")).toBe("false");

		const viewButton = within(aside).getByRole("button", {
			name: t("agents.runtime.viewLabel"),
		});
		fireEvent.keyDown(viewButton, { key: "Enter" });
		fireEvent.click(
			await screen.findByRole("menuitemradio", { name: t("common.terminal") }),
		);
		await waitFor(() => {
			expect(
				within(aside).getByTestId("work-session").getAttribute("data-force-terminal"),
			).toBe("true");
		});
		expect(
			useStore.getState().agents.find((a) => a.id === managedA.id)?.nativeView,
		).toBe("terminal");

		// Visiting another conversation and returning keeps the Terminal choice
		// instead of reverting to Conversation.
		rerender(
			<TooltipProvider>
				<WorkDirectConversation row={directRow(agentB)} />
			</TooltipProvider>,
		);
		const updatedManagedA = useStore
			.getState()
			.agents.find((a) => a.id === managedA.id)!;
		rerender(
			<TooltipProvider>
				<WorkDirectConversation row={directRow(updatedManagedA)} />
			</TooltipProvider>,
		);
		const returnedAside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		expect(
			within(returnedAside)
				.getByTestId("work-session")
				.getAttribute("data-force-terminal"),
		).toBe("true");

		// Switching back to Conversation restores the transcript in place.
		const returnedViewButton = within(returnedAside).getByRole("button", {
			name: t("agents.runtime.viewLabel"),
		});
		fireEvent.keyDown(returnedViewButton, { key: "Enter" });
		fireEvent.click(
			await screen.findByRole("menuitemradio", {
				name: t("agents.nativeChat.conversation"),
			}),
		);
		await waitFor(() => {
			expect(
				within(returnedAside)
					.getByTestId("work-session")
					.getAttribute("data-force-terminal"),
			).toBe("false");
		});

		// One press on the switch goes where its name says, and back.
		const shown = () => within(returnedAside).getByTestId("work-session").getAttribute("data-force-terminal");
		const goTo = (name: string) => fireEvent.click(within(returnedAside).getByRole("button", { name }));
		goTo(t("agents.runtime.showTerminal"));
		await waitFor(() => expect(shown()).toBe("true"));
		expect(within(returnedAside).queryByRole("button", { name: t("agents.runtime.showTerminal") })).toBeNull();
		goTo(t("agents.runtime.showConversation"));
		await waitFor(() => expect(shown()).toBe("false"));
		expect(within(returnedAside).queryByRole("button", { name: t("agents.runtime.showConversation") })).toBeNull();

		// So does the button above the conversation, pressed while it shows. It
		// hears what the side shows one effect after the side shows it.
		const own = screen.getByRole("button", { name: t("work.conversation.openTerminal") });
		await waitFor(() => expect(own.getAttribute("aria-pressed")).toBe("false"));
		fireEvent.click(own);
		expect([shown(), own.getAttribute("aria-pressed")]).toEqual(["true", "true"]);
		fireEvent.click(own);
		expect([shown(), own.getAttribute("aria-pressed")]).toEqual(["false", "false"]);

		// In-conversation "Continue in terminal" also switches in place.
		fireEvent.click(within(returnedAside).getByTestId("continue-in-terminal"));
		expect(
			within(returnedAside)
				.getByTestId("work-session")
				.getAttribute("data-force-terminal"),
		).toBe("true");

		// With nothing to read the terminal shows by itself: no switch offers it
		// again, and the button that says so closes the side.
		const reads = (readable: boolean) =>
			act(() => mocks.conversationProps.mock.lastCall?.[0].onTranscriptReadable(readable));
		fireEvent.click(own);
		expect([shown(), own.getAttribute("aria-pressed")]).toEqual(["false", "false"]);
		reads(false);
		expect(own.getAttribute("aria-pressed")).toBe("true");
		expect(within(returnedAside).queryByRole("button", { name: t("agents.runtime.showTerminal") })).toBeNull();
		fireEvent.click(own);
		expect(screen.queryByRole("complementary", { name: t("work.side.label") })).toBeNull();
	});

	it("reuses AgentRuntimeProfileSwitch for structured Chat agents, handling busy confirmation and staying in Terminal in place", async () => {
		const chatAgent: Agent = {
			...agentA,
			runtimeBinding: undefined,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-a",
			},
		};
		useStore.setState({ agents: [chatAgent, agentB] });
		useWorkSideStore.getState().openTab(directRow(chatAgent).key, "work");

		mocks.transitionAgentRuntime
			.mockRejectedValueOnce(
				new DureAgentRuntimeSourceActiveError(
					new DureBackendRequestError("agent_runtime_source_busy", "busy", {
						kind: "operation",
						disposition: "terminal",
					}),
					4,
				),
			)
			.mockResolvedValueOnce({} as DureAgentRuntimeTransitionResultV1);

		const { rerender } = renderConversation(directRow(chatAgent));
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		const header = aside.querySelector("header") as HTMLElement;
		const switcher = within(header).getByRole("combobox", {
			name: t("agents.runtime.viewLabel"),
		});
		chooseFromSideMore(header, t("terminal.largeView.open"));
		expect(mocks.openAgentSessionWindow.mock.lastCall?.[0]).toBe(chatAgent.id);

		openSelect(switcher);
		fireEvent.click(
			await screen.findByRole("option", { name: t("common.terminal") }),
		);

		await waitFor(() => {
			expect(mocks.transitionAgentRuntime).toHaveBeenCalledWith({
				agentId: chatAgent.id,
				backendProfileId: "local",
				targetInteractionProfile: "native_cli",
				sourceStopPolicy: "preserve",
				expectedSourceRevision: undefined,
			});
		});

		// Active turn refusal opens the shared discard-source confirmation dialog.
		const confirmDialog = await screen.findByRole("dialog");
		fireEvent.click(
			within(confirmDialog).getByRole("button", {
				name: t("agents.runtime.discardSourceAction"),
			}),
		);
		await waitFor(() => {
			expect(mocks.transitionAgentRuntime).toHaveBeenCalledWith({
				agentId: chatAgent.id,
				backendProfileId: "local",
				targetInteractionProfile: "native_cli",
				sourceStopPolicy: "discard",
				expectedSourceRevision: 4,
			});
		});

		// Once the agent projects to a native terminal runtime, the Work tab
		// stays on Terminal in place rather than bouncing into Conversation.
		const transitioned: Agent = {
			...agentA,
			interactionProfile: undefined,
			runtimeBinding: managedBindingFixture({
				sessionId: agentA.sessionId,
				workspaceId: "ws-1",
				conversationIdentity: {
					...stopFenceFixture({ terminalEpoch: "epoch-a" }),
					schemaVersion: 1,
					sessionId: agentA.sessionId,
					workspaceId: "ws-1",
					revision: "2",
					observedThroughOutputSeq: "2",
					source: "provider_event",
					providerId: "claude",
					conversationId: "conv-a",
				},
			}),
		};
		useStore.setState({
			agents: [transitioned, agentB],
			sessionAgentRuntimeState: {
				[transitioned.sessionId]: {
					terminalEpoch: "epoch-a",
					revision: "2",
					observedThroughOutputSeq: "2",
					source: "provider_event",
					lifecycle: "running",
					activity: "waiting",
					attention: "none",
				},
			},
		});
		useAgentAttention.setState({
			displayStates: { [transitioned.id]: "waiting" },
		});
		rerender(
			<TooltipProvider>
				<WorkDirectConversation row={directRow(transitioned)} />
			</TooltipProvider>,
		);
		expect(
			within(aside).getByTestId("work-session").getAttribute("data-force-terminal"),
		).toBe("true");
	});

	it("omits the view switch for terminal-only agents while keeping Open in a large window", () => {
		const kimi: Agent = {
			...agentA,
			id: "agent-kimi",
			name: "kimi-worker",
			provider: "kimi",
			sessionId: "sess-kimi",
			runtimeBinding: managedBindingFixture({ sessionId: "sess-kimi" }),
		};
		useStore.setState({ agents: [kimi] });
		useWorkSideStore.getState().openTab(directRow(kimi).key, "work");
		renderConversation(directRow(kimi));

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		const header = aside.querySelector("header") as HTMLElement;
		expect(
			within(header).queryByRole("button", { name: t("agents.runtime.viewLabel") }),
		).toBeNull();
		expect(
			within(header).queryByRole("combobox", { name: t("agents.runtime.viewLabel") }),
		).toBeNull();
		chooseFromSideMore(header, t("terminal.largeView.open"));
		expect(mocks.openAgentSessionWindow).toHaveBeenCalledTimes(1);
	});

	it.each([
		["a scheduled switch", {}, "agents.runtime.switchesWhenIdle"],
		["one that failed", { cause: "x" }, "agents.runtime.scheduledSwitchFailedStatus"],
	])("says %s on a line under the row, never in it", async (_, ended, key) => {
		const managed: Agent = {
			...agentA,
			runtimeBinding: managedBindingFixture({ sessionId: agentA.sessionId }),
			atRest: {
				changeId: "change-1",
				askedRevision: 7,
				choice: { interactionProfile: "structured_protocol" },
				askedAtMs: 1,
				deadlineMs: 2,
				...ended,
			},
		};
		useStore.setState({ agents: [managed, agentB] });
		useWorkSideStore.getState().openTab(directRow(managed).key, "work");
		renderConversation(directRow(managed));
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		const words = await within(aside).findByText(t(key));
		expect(aside.querySelector("header")?.contains(words)).toBe(false);
	});

	it("says a Chat agent's move to its terminal, and why it failed, under the row too", async () => {
		const chatAgent: Agent = {
			...agentA,
			runtimeBinding: undefined,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-a",
			},
		};
		useStore.setState({ agents: [chatAgent, agentB] });
		useWorkSideStore.getState().openTab(directRow(chatAgent).key, "work");
		let fail: (cause: Error) => void = () => {};
		mocks.transitionAgentRuntime.mockReturnValueOnce(
			new Promise((_, reject) => {
				fail = reject;
			}),
		);
		renderConversation(directRow(chatAgent));
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		const header = aside.querySelector("header") as HTMLElement;
		openSelect(within(header).getByRole("combobox", { name: t("agents.runtime.viewLabel") }));
		fireEvent.click(await screen.findByRole("option", { name: t("common.terminal") }));
		const moving = (await within(aside).findAllByText(t("agents.runtime.switchingToTerminal"))).find(
			(words) => !header.contains(words),
		);
		expect(moving?.getAttribute("role")).toBe("status");
		await act(async () => fail(new Error("no")));
		const failed = await within(aside).findByRole("alert");
		expect(failed.textContent).toBe(t("agents.runtime.switchToTerminalFailed"));
		expect(header.contains(failed)).toBe(false);
	});


	it("pins an answerable approval card at the top of the side panel and routes unanswerable approval / sign-in marks straight to the focused in-place terminal", () => {
		const managedA: Agent = {
			...agentA,
			conversationId: "conv-a",
			runtimeBinding: managedBindingFixture({
				sessionId: agentA.sessionId,
				workspaceId: "ws-1",
				conversationIdentity: {
					...stopFenceFixture({ terminalEpoch: "epoch-a" }),
					schemaVersion: 1,
					sessionId: agentA.sessionId,
					workspaceId: "ws-1",
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
					providerId: "claude",
					conversationId: "conv-a",
				},
			}),
		};
		const orgId = "org-test";
		const row = directRow(managedA);
		const convId = row.direct!.conversation;
		const convKey = conversationKey(orgId, convId);
		const channelSource = {
			snapshot: {
				organizations: [
					{
						id: orgId,
						name: "Personal",
						personal: true,
						granted: ["organization.read"],
					},
				],
				organizationMembers: new Map([[orgId, ["prn-me", `p-${managedA.id}`]]]),
				viewer: "prn-me",
				directory: new Map([
					[
						"prn-me",
						{ kind: "person" as const, id: "prn-me", name: "Me", handle: "me" },
					],
					[
						`p-${managedA.id}`,
						{
							kind: "agent" as const,
							id: `p-${managedA.id}`,
							owner: "prn-me",
							name: managedA.name,
							handle: managedA.name,
							agentId: managedA.id,
						},
					],
				]),
				conversations: new Map([
					[
						orgId,
						[
							{
								key: convKey,
								conversation: {
									id: convId,
									kind: "dm" as const,
									visibility: "private" as const,
									name: managedA.name,
									parties: ["prn-me", `p-${managedA.id}`],
									lastSeq: 1,
								},
								granted: ["conversation.read", "message.post"],
								unread: 0,
								mentions: 0,
								lastReadSeq: 1,
							},
						],
					],
				]),
				messages: new Map([
					[
						convKey,
						[
							{
								id: "m-1",
								conversation: convId,
								seq: 1,
								author: `p-${managedA.id}`,
								createdAtMs: 1000,
								body: "Waiting on approval",
								mentions: [],
								clientId: "c-1",
								replies: 0,
								verified: "agent" as const,
								reactions: [],
							},
						],
					],
				]),
				milestones: new Map(),
				members: new Map([[convKey, ["prn-me", `p-${managedA.id}`]]]),
				unsent: new Map(),
				refused: new Map(),
			},
			actions: {
				show: () => () => {},
				markRead: vi.fn(async () => ({ taken: true as const })),
			},
		} as unknown as Parameters<typeof TeamChannelsProvider>[0]["source"];

		// 1) Unreported approval (only terminal can answer): clicking "Approval required"
		// opens the right side directly in Terminal view in place with a focus token.
		useStore.setState({
			agents: [managedA],
			sessionAgentRuntimeState: {
				[managedA.sessionId]: {
					terminalEpoch: "epoch-a",
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
					lifecycle: "running",
					activity: "waiting",
					attention: "approval_required",
					attentionId: "att-raw",
				},
			},
		});
		useAgentAttention.setState({ displayStates: { [managedA.id]: "blocked" } });

		const view = render(
			<TooltipProvider>
				<TeamChannelsProvider source={channelSource}>
					<WorkDirectConversation row={row} />
				</TeamChannelsProvider>
			</TooltipProvider>,
		);
		const approvalButton = screen
			.getByText(t("agents.status.approvalRequired"))
			.closest("button") as HTMLButtonElement;
		expect(approvalButton).toBeTruthy();
		fireEvent.click(approvalButton);

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		const session = within(aside).getByTestId("work-session");
		expect(session.getAttribute("data-force-terminal")).toBe("true");
		expect(session.getAttribute("data-focus-terminal-token")).toBe("1");
		// The terminal shows already: the line offers no way there until it closes.
		const waits = () => screen.getByText(t("agents.status.approvalRequired")).closest("button");
		expect(waits()).toBeNull();
		act(() => useWorkSideStore.getState().close(row.key));
		expect(waits()).not.toBeNull();

		// 2) Answerable approval (#3091 card): pins the interactive card with its
		// buttons at the top of the side panel above WorkConversation, and hides
		// the duplicate card inside WorkConversation.
		view.unmount();
		useWorkSideStore.getState().openTab(row.key, "work");
		useStore.setState({
			agents: [managedA],
			sessionAgentRuntimeState: {
				[managedA.sessionId]: {
					terminalEpoch: "epoch-a",
					revision: "2",
					observedThroughOutputSeq: "2",
					source: "provider_event",
					lifecycle: "running",
					activity: "waiting",
					attention: "approval_required",
					attentionId: "att-card-1",
					approvalRequest: {
						toolName: "Bash",
						summary: "pnpm test",
						choices: ["approve", "deny"],
						dialogName: "approve Bash",
					},
				},
			},
		});
		useAgentAttention.setState({ displayStates: { [managedA.id]: "blocked" } });
		render(
			<TooltipProvider>
				<TeamChannelsProvider source={channelSource}>
					<WorkDirectConversation row={row} />
				</TeamChannelsProvider>
			</TooltipProvider>,
		);
		const asideCard = screen.getByRole("complementary", { name: t("work.side.label") });
		const topCard = asideCard.querySelector(
			'[data-slot="work-side-attention-card"]',
		) as HTMLElement;
		const sessionWithCard = within(asideCard).getByTestId("work-session");
		expect(topCard).toBeTruthy();
		expect(within(topCard).getByRole("button", { name: t("agents.chat.allow") })).toBeTruthy();
		expect(
			topCard.compareDocumentPosition(sessionWithCard) &
				Node.DOCUMENT_POSITION_FOLLOWING,
		).toBeTruthy();
		expect(sessionWithCard.getAttribute("data-hide-request-cards")).toBe("true");

		// 3) Signed-out on a structured Chat agent opens its sign-in beside the
		// conversation (#4173), rather than its pane or a read-only side view.
		cleanup();
		const chatAgent: Agent = {
			...agentA,
			runtimeBinding: undefined,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-a",
			},
		};
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		useStore.setState({ agents: [chatAgent], sessionAgentRuntimeState: {} });
		useAgentAttention.setState({ displayStates: { [chatAgent.id]: "signedOut" } });
		render(
			<TooltipProvider>
				<TeamChannelsProvider source={channelSource}>
					<WorkDirectConversation row={directRow(chatAgent)} />
				</TeamChannelsProvider>
			</TooltipProvider>,
		);
		const signInButton = screen
			.getByText(t("agents.status.signedOut"))
			.closest("button") as HTMLButtonElement;
		expect(signInButton).toBeTruthy();
		fireEvent.click(signInButton);
		expect(document.querySelector("[data-slot=work-sign-in]")).not.toBeNull();
		expect(mocks.revealAgent).not.toHaveBeenCalled();
		expect(
			screen.queryByRole("complementary", { name: t("work.side.label") }),
		).toBeNull();

		// 4) Unbound agent with no answerable surface: "Approval required" stays plain text
		// (not a button), never opening a read-only view.
		cleanup();
		const unboundAgent: Agent = {
			...agentA,
			runtimeBinding: undefined,
			interactionProfile: undefined,
		};
		useStore.setState({ agents: [unboundAgent], sessionAgentRuntimeState: {} });
		useAgentAttention.setState({ displayStates: { [unboundAgent.id]: "blocked" } });
		render(
			<TooltipProvider>
				<TeamChannelsProvider source={channelSource}>
					<WorkDirectConversation row={directRow(unboundAgent)} />
				</TeamChannelsProvider>
			</TooltipProvider>,
		);
		const plainApproval = screen.getByText(t("agents.status.approvalRequired"));
		expect(plainApproval.closest("button")).toBeNull();
	});

	it("keeps the panel and its tab with each agent across switches, including an Escape close", () => {
		const { rerender } = renderConversation(directRow(agentA));
		const show = (agent: Agent) => rerender(
			<TooltipProvider>
				<WorkDirectConversation row={directRow(agent)} />
			</TooltipProvider>,
		);
		fireEvent.click(screen.getByRole("button", { name: t("work.conversation.showWork") }));

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		const workTab = within(aside).getByRole("tab", { name: t("work.side.tab.work") });
		const filesTab = within(aside).getByRole("tab", { name: t("work.side.tab.files") });
		const aboutTab = within(aside).getByRole("tab", { name: t("work.side.tab.about") });

		fireEvent.keyDown(workTab, { key: "ArrowRight" });
		expect(filesTab.getAttribute("aria-selected")).toBe("true");
		expect(document.activeElement).toBe(filesTab);
		// Details (about) is promoted directly into the visible tab strip.
		fireEvent.keyDown(filesTab, { key: "ArrowRight" });
		expect(aboutTab.getAttribute("aria-selected")).toBe("true");
		expect(document.activeElement).toBe(aboutTab);
		expect(within(aside).getByRole("tabpanel", { name: t("work.side.tab.about") })).toBeTruthy();
		expect(within(aside).getByTestId("account-switcher").textContent).toBe("account:agent-a");

		show(agentB);
		expect(screen.queryByRole("complementary", { name: t("work.side.label") })).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("work.conversation.showWork") }));
		expect(screen.getByTestId("work-session").textContent).toBe("session:agent-b");
		show(agentA);
		expect(screen.getByTestId("account-switcher").textContent).toBe("account:agent-a");
		show(agentB);
		expect(screen.getByTestId("work-session").textContent).toBe("session:agent-b");
		const asideB = screen.getByRole("complementary", { name: t("work.side.label") });
		fireEvent.click(within(asideB).getByRole("tab", { name: t("work.side.tab.about") }));
		expect(
			within(asideB).getByRole("tab", { name: t("work.side.tab.about") }).getAttribute("aria-selected"),
		).toBe("true");
		expect(within(asideB).getByTestId("account-switcher").textContent).toBe("account:agent-b");
		expect(within(asideB).getByText("agent/release-notes")).toBeTruthy();

		// Escape closes the right side and restores focus to "Show its work".
		fireEvent.keyDown(asideB, { key: "Escape" });
		expect(screen.queryByRole("complementary", { name: t("work.side.label") })).toBeNull();
		expect(document.activeElement).toBe(
			screen.getByRole("button", { name: t("work.conversation.showWork") }),
		);
		show(agentA);
		expect(screen.getByTestId("account-switcher").textContent).toBe("account:agent-a");
		show(agentB);
		expect(screen.queryByRole("complementary", { name: t("work.side.label") })).toBeNull();
	});

	it("puts the two load facts immediately after Branch with labels and separate values", async ({ onTestFinished }) => {
		const language = currentLang();
		onTestFinished(() => {
			setLang(language);
			vi.mocked(readAgentLoad).mockReset();
		});
		setLang("en");
		const managed = { ...agentA, runtimeBinding: managedBindingFixture({ sessionId: agentA.sessionId }) };
		useStore.setState({ agents: [managed] });
		vi.mocked(readAgentLoad).mockResolvedValue({
			heldUpSeconds: 4320, todayHeldUpSeconds: 5820, todayCompactionCount: 17,
			episode: "one", untilMs: Date.now() + 60_000, messageCount: 52,
			senders: [{ kind: "agent", name: "Billing export", count: 33 }, { kind: "person", count: 19 }],
		});
		useWorkSideStore.getState().openTab(directRow(managed).key, "about");
		renderConversation(directRow(managed));
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		const label = await within(aside).findByText("Compacted today");
		const branch = within(aside).getByText("agent/login-fix").closest("dd");
		expect(label.tagName).toBe("DT");
		expect(branch?.parentElement?.nextElementSibling).toBe(label.parentElement);
		expect(label.parentElement?.querySelector("dd")?.textContent).toBe("17 times · 1\u00a0h\u00a037\u00a0min");
		const messages = label.parentElement?.nextElementSibling;
		expect(messages?.querySelector("dt")?.textContent).toBe("Messages, last 3 hours");
		expect(messages?.querySelector("dd")?.textContent).toBe("52");
		const billing = messages?.nextElementSibling;
		expect(billing?.querySelector("dt")?.textContent).toBe("Billing export");
		expect(billing?.querySelector("dd")?.textContent).toBe("33");
		const person = billing?.nextElementSibling;
		expect(person?.querySelector("dt")?.textContent).toBe("You");
		expect(person?.querySelector("dd")?.textContent).toBe("19");
	});

	it("exposes Agent, Account, Runs on, Branch, Rename, Show in Space, and conditional Update in About", () => {
		mocks.olderAgents = [{ agentId: agentA.id }];
		useWorkSideStore.getState().openTab(directRow(agentA).key, "about");
		renderConversation(directRow(agentA));

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(within(aside).getByText("Claude Code")).toBeTruthy();
		expect(within(aside).getByText(t("common.backend.thisComputer"))).toBeTruthy();
		expect(within(aside).getByText("agent/login-fix")).toBeTruthy();
		expect(within(aside).getByTestId("account-switcher")).toBeTruthy();

		fireEvent.click(within(aside).getByRole("button", { name: t("work.detail.showInSpace") }));
		expect(mocks.revealAgent).toHaveBeenCalledWith(agentA.id);

		fireEvent.click(within(aside).getByRole("button", { name: t("agents.update.open") }));
		expect(mocks.openAgentUpdate).toHaveBeenCalledTimes(1);

		fireEvent.click(within(aside).getByRole("button", { name: t("common.agentRename.tooltip") }));
		expect(screen.getByRole("dialog", { name: t("common.agentRename.title") })).toBeTruthy();
	});

	it("opens the About tab from the agent name menu in the conversation head", () => {
		renderConversation(directRow(agentA));

		fireEvent.keyDown(screen.getByRole("button", { name: agentA.name }), { key: "Enter" });
		fireEvent.click(screen.getByRole("menuitem", { name: t("work.side.tab.about") }));
		expect(screen.queryByRole("menu")).toBeNull();
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(
			within(aside).getByRole("tab", { name: t("work.side.tab.about") }).getAttribute("aria-selected"),
		).toBe("true");
		expect(within(aside).getByTestId("account-switcher").getAttribute("data-variant")).toBe("value");
	});

	it("shows 'N working' in the head when managed agents work and opens Team on click", () => {
		const managedWorker: Agent = {
			...agentB,
			runParent: { agentId: agentA.id },
		};
		useStore.setState({
			projects: [project],
			agents: [agentA, managedWorker],
		});
		useAgentAttention.setState({
			displayStates: {
				[managedWorker.id]: "working",
			},
		});

		renderConversation(directRow(agentA));
		const workingButton = screen.getByRole("button", {
			name: t("agents.row.managedWorking", { n: 1 }),
		});
		fireEvent.click(workingButton);

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(
			within(aside).getByRole("tab", { name: t("work.side.tab.team") }).getAttribute("aria-selected"),
		).toBe("true");
	});

	it("hides Update in About when the agent is already current", () => {
		mocks.olderAgents = [];
		useWorkSideStore.getState().openTab(directRow(agentA).key, "about");
		renderConversation(directRow(agentA));

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(within(aside).queryByRole("button", { name: t("agents.update.open") })).toBeNull();
	});

	it("keeps the About line above Stop and offers Finish restart after Stop at 30 seconds", () => {
		vi.useFakeTimers();
		try {
			useStore.setState({ agentRuntimeLaunchPresentation: applyingRestartFixture(agentA) });
			useWorkSideStore.getState().openTab(directRow(agentA).key, "about");
			renderConversation(directRow(agentA));
			const aside = within(screen.getByRole("complementary", { name: t("work.side.label") }));
			const finish = { name: t("agents.restart.finish") };
			const stop = aside.getByRole("button", { name: t("work.side.about.stop") });
			act(() => { vi.advanceTimersByTime(29_999); });
			expect(aside.getByText(t("agents.restart.restarting"))).toBeTruthy();
			expect(aside.queryByRole("button", finish)).toBeNull();
			act(() => { vi.advanceTimersByTime(1); });
			const line = aside.getByText(t("agents.restart.unfinished"));
			const button = aside.getByRole("button", finish);
			expect(line.compareDocumentPosition(stop) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
			expect(stop.compareDocumentPosition(button) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
		} finally {
			vi.useRealTimers();
		}
	});

	it.each([
		[true, true], [true, false], [false, true], [false, false],
	])("keeps Stop available with applying=%s and ended=%s", async (applying, ended) => {
		const agent = agentA;
		useStore.setState({
			agentRuntimeLaunchPresentation: {
				[agent.id]: {
					ownerKey: agentRuntimePresentationOwnerKey(agent),
					routeAuthority: testDureBackendRouteAuthority("local", "gen-1"),
					selectionRevision: 1,
					launchSelection: { model: null, effort: null, permissionMode: "default" },
					pendingNativeRehost: applying
						? { state: "applying", operationId: "held", startedAtMs: Date.now() - 30_000 }
						: { state: "unavailable" },
				},
			},
		});
		useAgentAttention.setState({ displayStates: { [agent.id]: ended ? "exited" : "waiting" } });
		useWorkSideStore.getState().openTab(directRow(agent).key, "about");
		renderConversation(directRow(agent));
		const aside = within(screen.getByRole("complementary", { name: t("work.side.label") }));
		// About can report a reservation beside Stop without covering a live pane.
		expect(Boolean(aside.queryByText(t("agents.restart.unfinished")))).toBe(applying);
		expect(Boolean(aside.queryByRole("button", { name: t("agents.restart.finish") }))).toBe(applying);
		const resume = aside.queryByRole("button", { name: t("common.resumeContinue") });
		expect(Boolean(resume)).toBe(ended && !applying);
		if (!resume) {
			fireEvent.click(aside.getByRole("button", { name: t("work.side.about.stop") }));
			await waitFor(() => expect(mocks.stopAndKeepAgent).toHaveBeenCalledOnce());
		}
	});

	it("shows the claimed task summary, backend-owned Model and Effort rows without an open pane, immediate Stop when resting, confirm when working, and Resume after Stop", async () => {
		mocks.readWorkClaims.mockResolvedValue({
			complete: true,
			claims: [
				{
					schemaVersion: 1,
					claimedAtMs: 1000,
					updatedAtMs: 2000,
					claim: {
						repository: "/tmp/dure/.git",
						holder: "h-a",
						sessionId: agentA.sessionId,
						issue: "412",
						paths: [],
					},
				},
			],
		});
		mocks.ghIssueSummaries.mockResolvedValue(
			new Map([
				[
					412,
					{
						number: 412,
						title: "Say what went wrong when sign-in fails",
						closed: false,
					},
				],
			]),
		);
		useStore.setState({
			agentRuntimeLaunchPresentation: {
				[agentA.id]: {
					ownerKey: "owner-1",
					routeAuthority: {
						schemaVersion: 1,
						profileId: "local",
						revision: `sha256:${"a".repeat(64)}`,
						backend: { id: "dure-local", generation: "gen-1" },
						target: { source: "local", hostId: "local" },
					},
					selectionRevision: 1,
					launchSelection: {
						model: "claude-opus-4-6",
						effort: "high",
						permissionMode: "default",
					},
				},
			},
		});

		// While working, Stop asks once before stopping.
		useAgentAttention.setState({ displayStates: { [agentA.id]: "working" } });
		useWorkSideStore.getState().openTab(directRow(agentA).key, "about");
		const { rerender } = renderConversation(directRow(agentA));

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(
			await within(aside).findByText("Say what went wrong when sign-in fails"),
		).toBeTruthy();
		expect(within(aside).getByText("Opus 4.6")).toBeTruthy();
		expect(within(aside).getByText("High")).toBeTruthy();

		fireEvent.click(
			within(aside).getByRole("button", { name: t("work.side.about.stop") }),
		);
		expect(mocks.stopAndKeepAgent).not.toHaveBeenCalled();
		const confirmDialog = within(aside).getByRole("alertdialog");
		expect(confirmDialog.textContent).toContain(
			t("work.side.about.stopWorkingQuestion", { name: agentA.name }),
		);
		fireEvent.click(
			within(confirmDialog).getByRole("button", { name: t("common.cancel") }),
		);
		expect(within(aside).queryByRole("alertdialog")).toBeNull();

		// When resting, Stop runs immediately and Resume takes its place.
		useAgentAttention.setState({ displayStates: { [agentA.id]: "waiting" } });
		rerender(
			<TooltipProvider>
				<WorkDirectConversation row={directRow(agentA)} />
			</TooltipProvider>,
		);
		fireEvent.click(
			within(aside).getByRole("button", { name: t("work.side.about.stop") }),
		);
		await waitFor(() => {
			expect(mocks.stopAndKeepAgent).toHaveBeenCalledTimes(1);
		});

		const resumeButton = await within(aside).findByRole("button", {
			name: t("common.resumeContinue"),
		});
		fireEvent.click(resumeButton);
		await waitFor(() => {
			expect(mocks.resumeAgent).toHaveBeenCalledTimes(1);
		});
	});

	it("keeps a working agent's Model change in About: the row shows the kept choice, one line says when it applies, and Cancel drops it (#3902)", async () => {
		const working: Agent = {
			...agentA,
			runtimeBinding: managedBindingFixture({
				backendProfileId: "local",
				sessionId: agentA.sessionId,
			}),
		};
		// What the agent's backend keeps for its rest, as its record shows it.
		const kept: AgentRuntimeAtRestV1 = {
			changeId: "kept-1",
			askedRevision: 1,
			choice: { model: { id: null } },
			askedAtMs: 1,
			deadlineMs: 2,
		};
		const keep = (atRest?: AgentRuntimeAtRestV1) =>
			useStore.setState((state) => ({
				agents: state.agents.map((agent) =>
					agent.id === agentA.id ? { ...agent, atRest } : agent,
				),
			}));
		// Taking the settings out is one request to that backend.
		mocks.transitionAgentRuntimeAtRest.mockImplementation(async () => {
			keep();
			return { kind: "applied", result: {} };
		});
		useStore.setState({
			agents: [working, agentB],
			agentRuntimeLaunchPresentation: {
				[agentA.id]: {
					ownerKey: "owner-1",
					routeAuthority: testDureBackendRouteAuthority("local", "gen-1"),
					selectionRevision: 1,
					launchSelection: {
						model: "claude-opus-4-6",
						effort: "high",
						permissionMode: "default",
					},
				},
			},
		});
		// The shared change answers a working agent with the choice its backend
		// keeps, on the store's agent; nothing is refused.
		mocks.updateLaunch.mockImplementation(async () => {
			keep(kept);
			return {};
		});
		useAgentAttention.setState({ displayStates: { [agentA.id]: "working" } });
		useWorkSideStore.getState().openTab(directRow(working).key, "about");
		renderConversation(directRow(working));
		const aside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		const modelLabel = t("agents.chat.modelLabel");
		const model = () => within(aside).getByRole("combobox", { name: modelLabel });
		expect(model().textContent).toContain("Opus 4.6");
		expect(within(aside).queryByText(t("agents.runtime.settingsPending"))).toBeNull();

		openSelect(model());
		fireEvent.click(
			await screen.findByRole("option", {
				name: t("agents.quickDispatch.autoModel"),
			}),
		);
		await waitFor(() => {
			expect(mocks.updateLaunch).toHaveBeenCalledWith(agentA.id, "model", null, {
				backendProfileId: "local",
			});
		});

		// The kept choice shows on the Model row, as the account row shows a
		// switch that waits; Effort did not change.
		const keptModel = t("agents.account.switchTarget", {
			name: t("agents.quickDispatch.autoModel"),
		});
		await waitFor(() => {
			expect(model().textContent).toContain(keptModel);
		});
		expect(model().getAttribute("title")).toBe(
			t("agents.runtime.settingsPending"),
		);
		expect(model().className).toContain("text-status-warn");
		const effortLabel = t("agents.chat.effortLabel");
		expect(
			within(aside)
				.getByRole("combobox", { name: effortLabel })
				.getAttribute("title"),
		).toBe(`${effortLabel}: High`);
		expect(
			within(aside).getByText(t("agents.runtime.settingsPending")),
		).toBeTruthy();
		// No red line: nothing was refused.
		expect(within(aside).queryByRole("alert")).toBeNull();
		// The row stays open to a newer choice.
		expect((model() as HTMLButtonElement).disabled).toBe(false);

		// One that could not be applied says why under the rows, and offers
		// the pane's two acts for it in the pane's words.
		const endedChange = { ...kept, cause: "deadline_passed" };
		const keptLine = () =>
			aside.querySelector('[data-slot="work-side-about-kept"]') as HTMLElement;
		keep(endedChange);
		expect(
			(await within(aside).findByRole("alert")).textContent,
		).toBe(
			t("agents.runtime.pendingSettingsFailed", {
				error: t("agents.runtime.waitRanOut"),
			}),
		);
		// The row still names the choice, and no longer says that it waits.
		expect(model().textContent).toContain(keptModel);
		expect(model().getAttribute("title")).toBe(`${modelLabel}: ${keptModel}`);
		expect(model().className).not.toContain("text-status-warn");
		expect(
			within(keptLine()).queryByRole("button", {
				name: t("agents.runtime.cancelPendingSettings"),
			}),
		).toBeNull();
		// Applying it now is the request that interrupts: it asks for no wait.
		// The act says what interrupting costs, as the pane's menu does.
		const applyNow = () =>
			within(keptLine()).getByRole("button", {
				name: t("agents.runtime.applySettingsNow"),
			});
		const keepCurrent = () =>
			within(keptLine()).getByRole("button", {
				name: t("agents.runtime.keepCurrentSettings"),
			});
		fireEvent.pointerEnter(applyNow());
		fireEvent.pointerMove(applyNow(), { pointerType: "mouse" });
		expect((await screen.findByRole("tooltip")).textContent).toBe(
			t("agents.runtime.discardSourceDescription"),
		);
		fireEvent.pointerLeave(applyNow());
		let finish = () => {};
		mocks.transitionAgentRuntimeAtRest.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					finish = () => resolve({ kind: "applied", result: {} });
				}),
		);
		fireEvent.click(applyNow());
		await waitFor(() => {
			expect(
				mocks.transitionAgentRuntimeAtRest,
			).toHaveBeenCalledExactlyOnceWith({
				agentId: agentA.id,
				backendProfileId: "local",
				edit: {},
				now: true,
			});
		});
		// While it runs neither act takes another click: nothing is asked twice.
		// The one with a tooltip stays reachable for it and refuses the click.
		expect(applyNow().getAttribute("aria-disabled")).toBe("true");
		expect(keepCurrent().hasAttribute("disabled")).toBe(true);
		fireEvent.click(applyNow());
		fireEvent.click(keepCurrent());
		expect(mocks.transitionAgentRuntimeAtRest).toHaveBeenCalledTimes(1);
		await act(async () => {
			finish();
		});
		await waitFor(() =>
			expect(keepCurrent().hasAttribute("disabled")).toBe(false),
		);
		mocks.transitionAgentRuntimeAtRest.mockClear();
		// Keeping the current settings removes what is left of the change.
		// Only the panel's own lock holds the acts then. A refusal is said
		// under the rows, in place of an older failure of another act.
		keep(endedChange);
		mocks.stopAndKeepAgent.mockRejectedValueOnce(new Error("stop refused"));
		fireEvent.click(
			within(aside).getByRole("button", { name: t("work.side.about.stop") }),
		);
		fireEvent.click(
			within(within(aside).getByRole("alertdialog")).getByRole("button", {
				name: t("work.side.about.stop"),
			}),
		);
		expect(await within(aside).findByText("stop refused")).toBeTruthy();
		let refuse = () => {};
		mocks.transitionAgentRuntimeAtRest.mockImplementationOnce(
			() =>
				new Promise((_, reject) => {
					refuse = () => reject(new Error("backend unreachable"));
				}),
		);
		fireEvent.click(keepCurrent());
		await waitFor(() => {
			expect(
				mocks.transitionAgentRuntimeAtRest,
			).toHaveBeenCalledExactlyOnceWith({
				agentId: agentA.id,
				backendProfileId: "local",
				edit: { settings: "drop" },
			});
		});
		expect(within(aside).queryByText("stop refused")).toBeNull();
		expect(keepCurrent().hasAttribute("disabled")).toBe(true);
		expect(applyNow().getAttribute("aria-disabled")).toBe("true");
		fireEvent.click(keepCurrent());
		expect(mocks.transitionAgentRuntimeAtRest).toHaveBeenCalledTimes(1);
		await act(async () => {
			refuse();
		});
		expect(
			await within(aside).findByText(t("agents.runtime.pickFailed")),
		).toBeTruthy();
		await waitFor(() =>
			expect(keepCurrent().hasAttribute("disabled")).toBe(false),
		);
		mocks.transitionAgentRuntimeAtRest.mockClear();
		// Asked again, it goes through.
		fireEvent.click(keepCurrent());
		await waitFor(() => {
			expect(
				mocks.transitionAgentRuntimeAtRest,
			).toHaveBeenCalledExactlyOnceWith({
				agentId: agentA.id,
				backendProfileId: "local",
				edit: { settings: "drop" },
			});
		});
		mocks.transitionAgentRuntimeAtRest.mockClear();
		// An account switch that waits alone is the account row's to show.
		keep({ ...kept, choice: { account: { id: "account-b" } } });
		await waitFor(() => {
			expect(
				aside.querySelector('[data-slot="work-side-about-kept"]'),
			).toBeNull();
		});
		expect(model().textContent).toContain("Opus 4.6");
		keep(kept);
		await waitFor(() => {
			expect(
				aside.querySelector('[data-slot="work-side-about-kept"]'),
			).not.toBeNull();
		});

		const line = aside.querySelector(
			'[data-slot="work-side-about-kept"]',
		) as HTMLElement;
		fireEvent.click(
			within(line).getByRole("button", {
				name: t("agents.runtime.cancelPendingSettings"),
			}),
		);
		await waitFor(() => {
			expect(
				within(aside).queryByText(t("agents.runtime.settingsPending")),
			).toBeNull();
		});
		expect(mocks.transitionAgentRuntimeAtRest).toHaveBeenCalledExactlyOnceWith({
			agentId: agentA.id,
			backendProfileId: "local",
			edit: { settings: "drop" },
		});
		expect(
			useStore.getState().agents.find((agent) => agent.id === agentA.id)
				?.atRest,
		).toBeUndefined();
		expect(model().textContent).toContain("Opus 4.6");
		expect(model().getAttribute("title")).toBe(`${modelLabel}: Opus 4.6`);
	});

	it("still says the session is active in About when a change could be neither applied nor kept", async () => {
		mocks.updateLaunch.mockResolvedValue({
			error: t("agents.runtime.sourceActive"),
		});
		const working: Agent = {
			...agentA,
			runtimeBinding: managedBindingFixture({
				backendProfileId: "local",
				sessionId: agentA.sessionId,
			}),
		};
		useStore.setState({
			agents: [working, agentB],
			agentRuntimeLaunchPresentation: {
				[agentA.id]: {
					ownerKey: "owner-1",
					routeAuthority: testDureBackendRouteAuthority("local", "gen-1"),
					selectionRevision: 1,
					launchSelection: {
						model: "claude-opus-4-6",
						effort: "high",
						permissionMode: "default",
					},
				},
			},
		});
		useWorkSideStore.getState().openTab(directRow(working).key, "about");
		renderConversation(directRow(working));
		const aside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		openSelect(
			within(aside).getByRole("combobox", { name: t("agents.chat.modelLabel") }),
		);
		fireEvent.click(
			await screen.findByRole("option", {
				name: t("agents.quickDispatch.autoModel"),
			}),
		);
		expect((await within(aside).findByRole("alert")).textContent).toBe(
			t("agents.runtime.sourceActive"),
		);
		expect(
			within(aside).queryByText(t("agents.runtime.settingsPending")),
		).toBeNull();
	});

	it("targets only the remote backend when local and remote hosts share an agent ID, and declines ambiguous stops", async () => {
		const remoteProject: Project = {
			id: "proj-remote",
			name: "dure-remote",
			kind: "ssh",
			sshHostId: "ssh-dev",
			path: "/srv/dure",
			isRepo: true,
		};
		const localShared: Agent = {
			...agentA,
			id: "shared-id",
			sessionId: "sess-local",
			runtimeBinding: managedBindingFixture({
				source: "local",
				hostId: "local",
				backendProfileId: "local",
				sessionId: "sess-local",
			}),
		};
		const remoteShared: Agent = {
			...agentA,
			id: "shared-id",
			projectId: remoteProject.id,
			sessionId: "sess-remote",
			runtimeBinding: sshBindingFixture({
				hostId: "ssh-dev",
				backendProfileId: "ssh-dev",
				sessionId: "sess-remote",
			}),
		};
		const localAuthority = testDureBackendRouteAuthority("local", "gen-local");
		const remoteAuthority = testDureBackendRouteAuthority(
			"ssh-dev",
			"gen-remote",
			"ssh-dev",
		);

		mocks.inspectLaunch.mockResolvedValue({
			routeAuthority: remoteAuthority,
			launchSelection: {
				model: "claude-sonnet-4-6",
				effort: "low",
				permissionMode: "default",
			},
		});
		useStore.setState({
			projects: [project, remoteProject],
			agents: [localShared, remoteShared],
			agentRuntimeLaunchPresentation: {
				"shared-id": {
					ownerKey: "local-owner",
					routeAuthority: localAuthority,
					selectionRevision: 9,
					launchSelection: {
						model: "claude-opus-4-6",
						effort: "high",
						permissionMode: "default",
					},
				},
			},
		});

		const remoteRow: WorkRow = {
			...directRow(remoteShared),
			key: "ssh-dev\nshared-id",
			agent: {
				id: remoteShared.id,
				profile: "ssh-dev",
				managed: false,
				leads: false,
				needsPerson: false,
				session: "live",
				app: remoteShared,
			},
		};
		useWorkSideStore.getState().openTab(remoteRow.key, "about");
		renderConversation(remoteRow);

		const aside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		await waitFor(() => {
			expect(mocks.inspectLaunch).toHaveBeenCalledWith("shared-id", "ssh-dev");
		});
		// Remote's inspected selection renders; local's cached presentation does not leak.
		expect(within(aside).getByTestId("account-switcher")).toBeTruthy();
		expect(await within(aside).findByText("Sonnet 4.6")).toBeTruthy();
		expect(within(aside).queryByText("Opus 4.6")).toBeNull();

		// Changing Model on the remote row passes ssh-dev and the inspected route authority.
		const modelTrigger = within(aside).getByRole("combobox", {
			name: t("agents.chat.modelLabel"),
		});
		openSelect(modelTrigger);
		fireEvent.click(
			await screen.findByRole("option", {
				name: t("agents.quickDispatch.autoModel"),
			}),
		);
		await waitFor(() => {
			expect(mocks.updateLaunch).toHaveBeenCalledWith(
				"shared-id",
				"model",
				null,
				{
					backendProfileId: "ssh-dev",
					expectedRouteAuthority: remoteAuthority,
				},
			);
		});

		// Stop targets only ssh-dev.
		fireEvent.click(
			within(aside).getByRole("button", { name: t("work.side.about.stop") }),
		);
		await waitFor(() => {
			expect(mocks.stopAndKeepAgent).toHaveBeenCalledWith(
				remoteShared,
				undefined,
				{ backendProfileId: "ssh-dev" },
			);
		});

		// If the agent is missing a backend profile while distinct candidate computers exist,
		// Work asks which computer to apply the change to rather than picking first match.
		mocks.inspectLaunch.mockClear();
		mocks.updateLaunch.mockClear();
		mocks.stopAndKeepAgent.mockClear();
		const missingProfileRemote: Agent = {
			...remoteShared,
			runtimeBinding: sshBindingFixture({
				hostId: "ssh-dev",
				sessionId: "sess-missing",
				workspaceId: "ws-remote",
			}),
		};
		useStore.setState({
			projects: [project, remoteProject],
			sshHosts: [
				{
					id: "ssh-dev",
					name: "Dev Box",
					host: "dev.example",
					port: 22,
					user: "dev",
					auth: "auto",
				},
			],
			agents: [localShared, remoteShared, missingProfileRemote],
			agentRuntimeLaunchPresentation: {},
		});
		const missingRow: WorkRow = {
			...remoteRow,
			key: "missing\nshared-id",
			agent: {
				id: missingProfileRemote.id,
				profile: "ssh-dev",
				managed: false,
				leads: false,
				needsPerson: false,
				session: "live",
				app: missingProfileRemote,
			},
		};
		cleanup();
		useWorkSideStore.getState().openTab(missingRow.key, "about");
		renderConversation(missingRow);
		const asideMissing = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		expect(mocks.inspectLaunch).not.toHaveBeenCalled();

		// Opening Model asks for the computer in Work before probing or mutating either host.
		openSelect(
			within(asideMissing).getByRole("combobox", {
				name: t("agents.chat.modelLabel"),
			}),
		);
		expect(mocks.inspectLaunch).not.toHaveBeenCalled();
		expect(mocks.updateLaunch).not.toHaveBeenCalled();
		const chooser = await within(asideMissing).findByRole("alertdialog");
		expect(chooser.textContent).toContain(
			t("work.side.about.chooseComputerQuestion", {
				name: missingProfileRemote.name,
			}),
		);
		expect(
			within(chooser).getByRole("button", {
				name: t("common.backend.thisComputer"),
			}),
		).toBeTruthy();
		fireEvent.click(within(chooser).getByRole("button", { name: "Dev Box" }));
		await waitFor(() => {
			expect(mocks.inspectLaunch).toHaveBeenCalledWith("shared-id", "ssh-dev");
		});
		expect(await within(asideMissing).findByText("Sonnet 4.6")).toBeTruthy();
		openSelect(
			within(asideMissing).getByRole("combobox", {
				name: t("agents.chat.modelLabel"),
			}),
		);
		fireEvent.click(
			await screen.findByRole("option", {
				name: t("agents.quickDispatch.autoModel"),
			}),
		);
		await waitFor(() => {
			expect(mocks.updateLaunch).toHaveBeenCalledWith(
				"shared-id",
				"model",
				null,
				{
					backendProfileId: "ssh-dev",
					expectedRouteAuthority: remoteAuthority,
				},
			);
		});

		// Clicking Stop on a fresh missing-profile entry asks for the computer too.
		cleanup();
		useWorkSideStore.getState().openTab(missingRow.key, "about");
		renderConversation(missingRow);
		const asideMissingStop = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		fireEvent.click(
			within(asideMissingStop).getByRole("button", {
				name: t("work.side.about.stop"),
			}),
		);
		expect(mocks.stopAndKeepAgent).not.toHaveBeenCalled();
		const stopChooser = await within(asideMissingStop).findByRole(
			"alertdialog",
		);
		fireEvent.click(
			within(stopChooser).getByRole("button", { name: "Dev Box" }),
		);
		await waitFor(() => {
			expect(mocks.stopAndKeepAgent).toHaveBeenCalledWith(
				missingProfileRemote,
				undefined,
				{ backendProfileId: "ssh-dev" },
			);
		});

		// For a true duplicate of the same (backendProfileId, agentId) pair, keep both
		// untouched and ask the person to refresh or reselect in Work.
		mocks.inspectLaunch.mockClear();
		mocks.updateLaunch.mockClear();
		mocks.stopAndKeepAgent.mockClear();
		useStore.setState({
			agents: [
				localShared,
				remoteShared,
				{ ...remoteShared, sessionId: "sess-remote-2" },
			],
		});
		cleanup();
		useWorkSideStore.getState().openTab(remoteRow.key, "about");
		renderConversation(remoteRow);
		const asideAmbiguous = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		expect(mocks.inspectLaunch).not.toHaveBeenCalled();
		openSelect(
			within(asideAmbiguous).getByRole("combobox", {
				name: t("agents.chat.modelLabel"),
			}),
		);
		expect(
			await within(asideAmbiguous).findByText(
				t("work.side.about.duplicateTarget"),
			),
		).toBeTruthy();
		fireEvent.click(
			within(asideAmbiguous).getByRole("button", {
				name: t("work.side.about.stop"),
			}),
		);
		expect(
			await within(asideAmbiguous).findByText(
				t("work.side.about.duplicateTarget"),
			),
		).toBeTruthy();
		expect(mocks.stopAndKeepAgent).not.toHaveBeenCalled();
		expect(mocks.updateLaunch).not.toHaveBeenCalled();
		expect(mocks.inspectLaunch).not.toHaveBeenCalled();
	});

	it("omits Changes from the tab bar even when review content is available, while rendering review when opened on demand", () => {
		const onSelectTab = vi.fn();
		const { rerender } = render(
			<TooltipProvider>
				<WorkSide
					agent={agentA}
					tab="work"
					review={<div data-testid="work-review-body">Diff body</div>}
					onSelectTab={onSelectTab}
					onClose={vi.fn()}
				/>
			</TooltipProvider>,
		);
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(within(aside).getAllByRole("tab").map((tab) => tab.textContent)).toEqual([
			t("work.side.tab.work"),
			t("work.side.tab.files"),
			t("work.side.tab.about"),
		]);

		rerender(
			<TooltipProvider>
				<WorkSide
					agent={agentA}
					tab="review"
					review={<div data-testid="work-review-body">Diff body</div>}
					onSelectTab={onSelectTab}
					onClose={vi.fn()}
				/>
			</TooltipProvider>,
		);
		expect(within(aside).getByTestId("work-review-body")).toBeTruthy();
		for (const tab of within(aside).getAllByRole("tab")) {
			expect(tab.getAttribute("aria-selected")).toBe("false");
		}
		fireEvent.click(within(aside).getByRole("tab", { name: t("work.side.tab.work") }));
		expect(onSelectTab).toHaveBeenCalledWith("work");
	});

	it("omits Work and Files tabs when AgentWork already renders the native session in the main pane", () => {
		const leadAgent: Agent = {
			...agentA,
		};
		const child: Agent = {
			...agentB,
			id: "child-1",
			name: "child-1",
			runParent: { agentId: leadAgent.id },
		};
		useStore.setState({
			agents: [leadAgent, child],
			sessionAgentRuntimeState: {
				[leadAgent.sessionId]: {
					terminalEpoch: "epoch-lead",
					revision: "1",
					observedThroughOutputSeq: "1",
					lifecycle: "running",
					activity: "waiting",
					attention: "none",
					source: "provider_event",
				},
			},
		});
		const row: WorkRow = {
			key: `local\n${leadAgent.id}`,
			waits: false,
			agent: {
				id: leadAgent.id,
				profile: "local",
				managed: false,
				leads: true,
				needsPerson: false,
				session: "live",
				app: leadAgent,
			},
		};
		// Even if "work" was remembered in the side store, AgentWork must not
		// render a duplicate Work tab or second WorkConversation beside itself.
		useWorkSideStore.getState().openTab(row.key, "work");
		mocks.conversationProps.mockClear();
		renderConversation(row);
		const aside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		expect(
			within(aside)
				.getAllByRole("tab")
				.map((tab) => tab.textContent),
		).toEqual([
			`${t("work.side.tab.team")}1`,
			t("work.side.tab.about"),
		]);
		expect(
			within(aside).queryByRole("tab", { name: t("work.side.tab.work") }),
		).toBeNull();
		expect(
			within(aside).queryByRole("tab", { name: t("work.side.tab.files") }),
		).toBeNull();
		expect(
			aside.querySelector('[data-slot="work-side-work"]'),
		).toBeNull();
		expect(
			aside.querySelector('[data-slot="work-side-team"]'),
		).toBeTruthy();
		expect(mocks.conversationProps).toHaveBeenCalledTimes(1);
	});

	it("hides the More overflow button when no shell or large-window action applies", () => {
		const unbound: Agent = {
			...agentA,
			runtimeBinding: undefined,
			interactionProfile: undefined,
		};
		render(
			<TooltipProvider>
				<WorkSide
					agent={unbound}
					tab="work"
					onSelectTab={vi.fn()}
					onClose={vi.fn()}
				/>
			</TooltipProvider>,
		);
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(aside.querySelector('[data-slot="work-side-more"]')).toBeNull();
		expect(within(aside).getAllByRole("tab").map((tab) => tab.textContent)).toEqual([
			t("work.side.tab.work"),
			t("work.side.tab.files"),
			t("work.side.tab.about"),
		]);
	});
});
