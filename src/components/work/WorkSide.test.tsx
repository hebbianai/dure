// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import type { WorkClaimListResultV1 } from "@/lib/ipc/dureWorkClaims";
import type { GitHubIssueSummary } from "@/lib/ipc/github";
import type { InspectedAgentLaunchSelection } from "@/lib/work/workSideAbout";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { workTeamGithubCache } from "@/lib/work/workTeamGithub";
import { useStore } from "@/store";
import { managedBindingFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { openSelect } from "@/test/select";
import type { Agent, AgentRuntimeBindingV1, Project } from "@/types";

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

const mocks = vi.hoisted(() => ({
	revealAgent: vi.fn(),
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

vi.mock("@/lib/agents/agentUpdateRun", () => ({
	openAgentUpdate: () => mocks.openAgentUpdate(),
}));

vi.mock("@/components/agents/useAgentUpdate", () => ({
	useOlderAgents: () => mocks.olderAgents,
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
	WorkConversation: (props: { agent: Agent; readOnly?: boolean }) => {
		mocks.conversationProps(props);
		return (
			<div data-testid="work-session" data-readonly={String(!!props.readOnly)}>
				{`session:${props.agent.id}`}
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

	it("opens at Work in read-only mode with one close button and hides the header trigger", () => {
		renderConversation(directRow(agentA));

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
		expect(session.getAttribute("data-readonly")).toBe("true");
		expect(session.textContent).toBe("session:agent-a");
		// No second card header or message composer inside the right side.
		expect(within(aside).queryByRole("textbox")).toBeNull();
		expect(aside.querySelector('[data-slot="work-agent-card"]')).toBeNull();

		// One close button closes the side and restores "Show its work" in the head.
		fireEvent.click(within(aside).getByRole("button", { name: t("common.close") }));
		expect(screen.queryByRole("complementary", { name: t("work.side.label") })).toBeNull();
		expect(screen.getByRole("button", { name: t("work.conversation.showWork") })).toBeTruthy();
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
		fireEvent.keyDown(filesTab, { key: "ArrowRight" });
		expect(aboutTab.getAttribute("aria-selected")).toBe("true");
		expect(document.activeElement).toBe(aboutTab);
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
});
