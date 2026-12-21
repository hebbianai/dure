// @vitest-environment jsdom

//
// 이 화면에서 조용히 무동작이 되기 쉬운 배선만 잡는다: 워크트리 토글, 고급의
// 워크트리 위치, 생성 후 setup 실행, 그리고 호출부가 지정한 프로젝트 선택.
// 전부 예전에 실제로 끊겨 있던 자리다.

import { chooseSelectValue, openSelect } from "@/test/select";
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,

} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type AgentRunPresentationWorktree, projectAgentRunWorkspace } from "@/lib/agents/agentRunWorkspacePresentation";
import { t } from "@/lib/i18n";
import { providerInstallCommand, providerInstallExecutionCommand } from "@/lib/agents/providerInstallCommand";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { createAgentRunBackendFixture } from "@/test/dureAgentRunFixtures";
import {
	testDureBackendProfile,
	testDureBackendRouteAuthority,
} from "@/test/dureBackendRouteFixtures";
import type { Agent, Project, SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	gitAvailability: vi.fn(),
	repositoryStatus: vi.fn(),
	invoke: vi.fn(),
	openAgentPanelOnDesktop: vi.fn(),
	openCommandTerminalOn: vi.fn(),
	openCommandTerminalPanel: vi.fn(),
	withDesktopDockview: vi.fn(),
	openTerminal: vi.fn(),
	requireProjectProvider: vi.fn(),
	listBranches: vi.fn(),
	scanWorktrees: vi.fn(),
	listExistingWorktrees: vi.fn(),
	inspectExistingWorktree: vi.fn(),
	recoverExistingWorktreeOwnership: vi.fn(),
	listDir: vi.fn(),
	listRemoteDir: vi.fn(),
	createSaga: vi.fn(),
	sagaReceipt: vi.fn(),
	runSpawnSaga: vi.fn(),
	presentManagedRun: vi.fn(),
	presentManagedRunInBackground: vi.fn(),
	ensureProjectForPath: vi.fn(),
	beginManagedRuntimeEnsure: vi.fn(),
	prepareRemoteAccountLogin: vi.fn(),
	preflightRemoteAccountLaunch: vi.fn(),
	registeredAccountSync: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/webviewWindow", async (original) => ({
	...(await original<typeof import("@tauri-apps/api/webviewWindow")>()),
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/ipc/git", async (original) => ({
	...(await original<object>()),
	gitAvailability: mocks.gitAvailability,
	localRepositoryStatus: mocks.repositoryStatus,
}));
vi.mock("@/lib/agents/agentRegistration", () => ({
	addAgent: (...args: unknown[]) => addAgent(...args),
}));
vi.mock("@/lib/workspace/dock", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/dock")>()),
	openAgentPanelOnDesktop: mocks.openAgentPanelOnDesktop,
	withDesktopDockview: mocks.withDesktopDockview,
}));
vi.mock("@/lib/workspace/dock/terminalOpen", () => ({
	openTerminal: mocks.openTerminal,
}));
vi.mock("@/lib/workspace/dock/openCommandTerminal", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/dock/openCommandTerminal")>()),
	openCommandTerminalOn: mocks.openCommandTerminalOn,
	openCommandTerminalPanel: mocks.openCommandTerminalPanel,
}));
vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	listBranches: mocks.listBranches,
	scanWorktrees: mocks.scanWorktrees,
	listExistingWorktrees: mocks.listExistingWorktrees,
	inspectExistingWorktree: mocks.inspectExistingWorktree,
	recoverExistingWorktreeOwnership: mocks.recoverExistingWorktreeOwnership,
	listDir: mocks.listDir,
	listRemoteDir: mocks.listRemoteDir,
	spawnJournal: {
		createSaga: mocks.createSaga,
		receipt: mocks.sagaReceipt,
	},
}));
vi.mock("@/lib/sessions/launch/spawnSaga", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/sessions/launch/spawnSaga")>()),
	runSpawnSagaFromCli: mocks.runSpawnSaga,
}));
vi.mock("@/lib/cli/cliManagedRunPresentation", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/cli/cliManagedRunPresentation")
	>()),
	presentManagedRun: mocks.presentManagedRun,
}));
vi.mock(
	"@/lib/cli/managedRunBackgroundPresentation",
	async (importOriginal) => ({
		...(await importOriginal<
			typeof import("@/lib/cli/managedRunBackgroundPresentation")
		>()),
		presentManagedRunInBackground: mocks.presentManagedRunInBackground,
	}),
);
vi.mock("@/lib/agents/providerPreflight", () => ({
	requireProjectProvider: mocks.requireProjectProvider,
}));
vi.mock("@/lib/sessions/launch/managedRuntimeEnsure", () => ({
	beginManagedRuntimeEnsure: mocks.beginManagedRuntimeEnsure,
}));
vi.mock("@/lib/agents/remoteAccountOverlay", async (original) => ({
	...(await original<object>()),
	prepareRemoteAccountLogin: mocks.prepareRemoteAccountLogin,
	preflightRemoteAccountLaunch: mocks.preflightRemoteAccountLaunch,
}));
vi.mock("@/lib/agents/agentInstalls", async (original) => ({
	...(await original<typeof import("@/lib/agents/agentInstalls")>()),
	useAvailableProviders: () => ["claude", "codex"],
}));
// The registry read is its own module's subject; these tests count requests.
vi.mock("@/lib/agents/registeredAccountSync", () => ({
	useRegisteredAccountSync: mocks.registeredAccountSync,
}));

import { AddAgentBody } from "@/components/agents/addAgent/AddAgentBody";
import { resetBackendLoginsForTest } from "@/lib/agents/backendLoginRegistry";
import { useStore } from "@/store";

const repo: Project = {
	id: "project-repo",
	name: "repo",
	path: "/repo",
	kind: "local",
	isRepo: true,
};

const other: Project = {
	id: "project-other",
	name: "other",
	path: "/other",
	kind: "local",
	isRepo: true,
};

const homeLocation: Project = {
	id: "location-home",
	name: "jwan",
	path: "/Users/jwan",
	kind: "local",
	isRepo: false,
};

const createdAgent: Agent = {
	id: "agent-created",
	name: "claude-1",
	provider: "claude",
	projectId: repo.id,
	worktreePath: "/repo/.worktrees/feature",
	branch: "feature",
	sessionId: "agent-created",
	sessionKind: "pty",
};

const claudePersonal = {
	id: "account-claude-personal",
	provider: "claude" as const,
	name: "Personal",
	dir: "/credentials/claude-personal",
};

const claudeWork = {
	id: "account-claude-work",
	provider: "claude" as const,
	name: "Work",
	dir: "/credentials/claude-work",
};

const codexWork = {
	id: "account-codex-work",
	provider: "codex" as const,
	name: "Codex Work",
	dir: "/credentials/codex-work",
};

const ready = {
	ready: true,
	commandPath: "claude",
	resolvedPath: "/opt/homebrew/bin/claude",
	version: "claude 1.0.0",
	suggestedRecovery: [],
};

const existingWorktreeRef = {
	canonicalPath: "/repo/.worktrees/existing",
	gitCommonDir: "/repo/.git",
	gitDir: "/repo/.git/worktrees/existing",
	branch: "agent/existing",
	head: "0123456789abcdef0123456789abcdef01234567",
};

function deferred<T>() {
	let resolve!: (value: T) => void;
	let reject!: (cause: unknown) => void;
	const promise = new Promise<T>((resolvePromise, rejectPromise) => {
		resolve = resolvePromise;
		reject = rejectPromise;
	});
	return { promise, resolve, reject };
}

/** existingWorktreeRef 하나짜리 목록 응답 — ownership 상태만 시나리오별로 다르다. */
function worktreeListing(ownershipState: "unowned" | "ambiguous" = "unowned") {
	return {
		repository: { canonicalPath: "/repo", gitCommonDir: "/repo/.git" },
		worktrees: [
			{
				reference: existingWorktreeRef,
				isMain: false,
				ownership: { state: ownershipState },
			},
		],
		limit: 128,
		truncated: false,
	};
}

/** 공통 saga receipt 껍데기 — 시나리오는 state와 steps만 바꾼다. */
function sagaReceipt(
	state: "succeeded" | "failed",
	steps: Array<Record<string, unknown>>,
) {
	return {
		v: 1,
		receiptId: "sp_test",
		request: null,
		state,
		updatedAt: 0,
		steps,
	};
}

/** hostProjects[0]가 repo가 되도록 순서를 고정한다. */
const renderBody = (props: Partial<Parameters<typeof AddAgentBody>[0]> = {}) =>
	render(
		<AddAgentBody
			desktopId="desktop-1"
			initialHostId={null}
			onClose={vi.fn()}
			onBrowse={vi.fn()}
			onAddHost={vi.fn()}
			{...props}
		/>,
	);

/** Matches the paragraph that says exactly `text`, with a Host's name in an
 * element of its own (`KeepWhole`). */
const sentence = (text: string) => (_: string, element: Element | null) =>
	element?.tagName === "P" && element.textContent === text;
const submitButton = () =>
	screen.getByRole("button", {
		name: new RegExp(`${t("agents.add.submit")}|${t("common.retry")}`),
	}) as HTMLButtonElement;

/** 이 저장소는 jest-dom 매처를 쓰지 않는다 — DOM 속성을 그대로 본다. */
const waitForSubmitEnabled = () =>
	waitFor(() => expect(submitButton().disabled).toBe(false));

const makeAddAgent = () => vi.fn().mockResolvedValue(createdAgent);
let addAgent: ReturnType<typeof makeAddAgent>;
let defaultBackend: ReturnType<typeof createAgentRunBackendFixture>;
const invokeMock = mocks.invoke;

function backendRequestBody(operation: string): Record<string, unknown> {
	const call = invokeMock.mock.calls.find(
		([command, arguments_]) =>
			command === "dure_backend_request" &&
			(arguments_ as { operation?: string }).operation === operation,
	);
	if (!call) throw new Error(`Expected a ${operation} backend request`);
	return (call[1] as { body: Record<string, unknown> }).body;
}

const commandDockApi = (addPanel = vi.fn()) => ({
	addPanel,
	panels: [{ id: "agent:existing" }],
	groups: [],
	activeGroup: undefined,
});

beforeEach(() => {
	// The existing-worktree/advanced flows are pro surfaces; basic (the
	// fresh store default) folds them.
	useStore.setState((state) => ({
		uiPrefs: { ...state.uiPrefs, interfaceMode: "pro" as const, defaultAgentPane: "terminal" },
	}));
	vi.clearAllMocks();
	mocks.gitAvailability.mockReset().mockResolvedValue({ status: "available" });
	mocks.repositoryStatus.mockReset().mockImplementation(async (path: string) => ({
		status: path === homeLocation.path ? "not_repository" : "repository",
	}));
	invokeMock.mockReset();
	defaultBackend = createAgentRunBackendFixture({ projectId: repo.id });
	invokeMock.mockImplementation(async (command, arguments_) => {
		const request = (arguments_ ?? {}) as {
			operation?: string;
			body?: Record<string, unknown>;
		};
		if (command === "git_exec") {
			return { stdout: `${"d".repeat(40)}\n`, stderr: "", code: 0 };
		}
		// No SSH Host has a backend unless a test gives one.
		if (command === "dure_backend_profiles") {
			return { schemaVersion: 1, profiles: [] };
		}
		if (command === "dure_backend_route_assert") {
			return defaultBackend.invokeCommand(
				command,
				(arguments_ ?? {}) as Record<string, unknown>,
			);
		}
		if (
			command === "dure_backend_request" &&
			request.operation === "provider_launch_defaults.get"
		) {
			return {
				schemaVersion: 1,
				backendId: "dure-local",
				backendGeneration: "generation-1",
				routeAuthority: testDureBackendRouteAuthority(
					"dure-local",
					"generation-1",
				),
				result: {
					schemaVersion: 1,
					document: {
						schemaVersion: 1,
						revision: 1,
						defaults: {},
						fingerprint: `sha256:${"d".repeat(64)}`,
					},
				},
			};
		}
		if (
			command === "dure_backend_request" &&
			request.operation === "provider_credential_profile.register"
		) {
			return {
				schemaVersion: 1,
				backendId: "dure-local",
				backendGeneration: "generation-1",
				routeAuthority: testDureBackendRouteAuthority(
					"dure-local",
					"generation-1",
				),
				result: {
					schemaVersion: 1,
					profile: {
						schemaVersion: 1,
						providerId: request.body?.providerId,
						referenceId: request.body?.referenceId,
						credentialGeneration: "credential-v1-fixture",
					},
				},
			};
		}
		if (
			command === "dure_backend_request" &&
			(request.operation === "agent_spawn.preview" ||
				request.operation === "agent_spawn.apply")
		) {
			return defaultBackend.invokeCommand(
				command,
				(arguments_ ?? {}) as Record<string, unknown>,
			);
		}
		throw new Error(`${command}:${request.operation ?? "unknown"}`);
	});
	mocks.requireProjectProvider.mockResolvedValue(ready);
	mocks.listBranches.mockResolvedValue([]);
	mocks.scanWorktrees.mockResolvedValue([]);
	mocks.listExistingWorktrees.mockResolvedValue(worktreeListing());
	mocks.inspectExistingWorktree.mockResolvedValue({
		reference: existingWorktreeRef,
		isMain: false,
		ownership: { state: "unowned" },
	});
	mocks.recoverExistingWorktreeOwnership.mockResolvedValue({
		state: "recovered",
		outcome: "owners_released",
	});
	// 최상위에 pnpm-lock.yaml이 있는 저장소 — setup 명령이 정해진다.
	mocks.listDir.mockResolvedValue([{ name: "pnpm-lock.yaml", isDir: false }]);
	mocks.listRemoteDir.mockResolvedValue([]);
	mocks.beginManagedRuntimeEnsure.mockReset().mockReturnValue(undefined);
	// 실제로는 데스크탑 마운트를 기다리지만, 테스트에서는 즉시 실행한다.
	mocks.withDesktopDockview.mockImplementation(
		(_desktopId: string, action: (api: unknown) => void) => action(commandDockApi()),
	);
	addAgent = makeAddAgent();
	mocks.createSaga.mockResolvedValue({ receiptId: "sp_test" });
	mocks.runSpawnSaga.mockResolvedValue(undefined);
	mocks.presentManagedRun.mockImplementation(async (raw) => {
		const request = raw as {
			agentId: string;
			agentName: string;
			providerId: Agent["provider"];
			executionProfile?:
				| { kind: "provider_default" }
				| {
						kind: "credential_reference";
						reference_id: string;
						credential_generation: string | null;
					};
			projectId: string;
			projectPath?: string;
			sessionId: string;
			workspaceId: string;
			worktree: AgentRunPresentationWorktree;
		};
		const credentialId =
			request.executionProfile?.kind === "credential_reference"
				? request.executionProfile.reference_id
				: undefined;
		const projectedProject =
			useStore
				.getState()
				.projects.find((candidate) => candidate.path === request.projectPath) ?? repo;
		const workspace = projectAgentRunWorkspace(request.worktree, projectedProject.path);
		useStore.setState((state) => ({
			agents: [
				...state.agents,
				{
					id: request.agentId,
					name: request.agentName,
					provider: request.providerId,
					projectId: projectedProject.id,
					worktreePath: workspace.path,
					branch: workspace.branch,
					sessionId: request.sessionId,
					sessionKind: "pty" as const,
					runtimeBinding: {
						schemaVersion: 1,
						runtime: "hmux_managed_v1" as const,
						source: "local" as const,
						hostId: "local" as const,
						sessionId: request.sessionId,
						workspaceId: request.workspaceId,
						...(credentialId ? { credentialId } : {}),
					},
					...(request.executionProfile
						? { accountId: credentialId ?? null, credentialId }
						: {}),
				},
			],
		}));
		return {
			ok: true,
			pane: {
				spaceId: "desktop-1",
				panelId: `agent:${request.agentId}`,
				agentId: request.agentId,
				sessionId: request.sessionId,
				workspaceId: request.workspaceId,
				runtime: "hmux_managed_v1",
				outcome: "created",
			},
		};
	});
	mocks.presentManagedRunInBackground.mockImplementation(
		async (run, target) => {
			await mocks.presentManagedRun({
				...(run as Record<string, unknown>),
				projectPath: (target as { projectPath: string }).projectPath,
			});
			const agent = useStore
				.getState()
				.agents.find(
					(candidate) => candidate.id === (run as { agentId: string }).agentId,
				);
			if (!agent) throw new Error("agent_run_projection_missing");
			return agent;
		},
	);
	mocks.sagaReceipt.mockResolvedValue(
		sagaReceipt("succeeded", [
			{
				step: "worktree",
				status: "ok",
				artifacts: [
					{
						kind: "worktree",
						id: createdAgent.worktreePath,
						disposition: "created",
					},
				],
			},
		]),
	);
	mocks.ensureProjectForPath.mockImplementation(async (path: string) =>
		path === other.path ? other : repo,
	);
	useStore.setState({
		projects: [repo, other],
		agents: [],
		accounts: [claudePersonal, claudeWork, codexWork],
		activeAccounts: { claude: claudePersonal.id, codex: codexWork.id },
		sshHosts: [],
		activeSpaceId: "desktop-1",
		spaces: [{ id: "desktop-1", name: "Main" }],
		providerLaunchDefaults: {
			schemaVersion: 1,
			revision: 1,
			defaults: {},
			fingerprint: `sha256:${"d".repeat(64)}`,
		},
		providerLaunchDefaultsBackend: {
			id: "dure-local",
			generation: "generation-1",
		},
		providerLaunchDefaultsProfileId: "local",
		legacySkipPermissions: undefined,
		ensureProjectForPath: mocks.ensureProjectForPath,
	});
});

afterEach(() => {
	cleanup();
	// What a test's backend observed of its logins stays with that test.
	resetBackendLoginsForTest();
});

/** Picks from the existing worktrees once they have loaded: the list is shown
 *  disabled before, and opens nothing. */
async function chooseExistingWorktreePath(path: string) {
	const selector = await screen.findByRole<HTMLButtonElement>("combobox", {
		name: "기존 워크트리",
	});
	await waitFor(() => expect(selector.disabled).toBe(false));
	chooseSelectValue(selector, path);
}

describe("location", () => {
	it("recovers a stale repository flag and displays the worktree controls for the same selected project", async () => {
		useStore.setState({ projects: [{ ...repo, isRepo: false }] });
		renderBody();
		await screen.findByRole("switch", { name: t("agents.worktree.isolateDedicated") });
		expect(useStore.getState().projects[0]).toMatchObject({ id: repo.id, isRepo: true });
		await waitForSubmitEnabled();
		expect(mocks.runSpawnSaga).not.toHaveBeenCalled();
	});
	it("blocks dedicated worktrees without Git but preserves explicit project-folder use", async () => {
		mocks.gitAvailability.mockResolvedValue({ status: "missing" });
		renderBody();
		await screen.findByText(t("panels.git.availability.missing"));
		expect(submitButton().disabled).toBe(true);
		expect(mocks.listBranches).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("switch", { name: t("agents.worktree.isolateDedicated") }));
		await waitForSubmitEnabled();
		expect(mocks.runSpawnSaga).not.toHaveBeenCalled();
	});

	it("retains the requested worktree and branch while Git is installed and rechecked", async () => {
		mocks.gitAvailability.mockResolvedValueOnce({ status: "missing" }).mockResolvedValue({ status: "available" });
		renderBody();
		await screen.findByText(t("panels.git.availability.missing"));
		const query = screen.getByRole("textbox", { name: "" });
		fireEvent.change(query, { target: { value: "feature/kept" } });
		fireEvent.click(screen.getByRole("button", { name: t("panels.git.availability.recheck") }));
		await waitForSubmitEnabled();
		expect((query as HTMLInputElement).value).toBe("feature/kept");
		expect(screen.getByRole("switch", { name: t("agents.worktree.isolateDedicated") }).getAttribute("aria-checked")).toBe("true");
	});

	it("offers no VM choice, so it asks the backend for no environment recipes, even in Beta (#2838)", async () => {
		renderBody();
		await screen.findByRole("switch", { name: t("agents.worktree.isolateDedicated") });
		await waitForSubmitEnabled();
		const environmentRequests = invokeMock.mock.calls.filter(
			([command, arguments_]) =>
				command === "dure_backend_request" &&
				(arguments_ as { operation?: string }).operation === "workspace_environment.invoke",
		);
		expect(environmentRequests).toEqual([]);
	});

	it("routes an empty SSH host location control to that host browser", () => {
		const remote: SshHostConfig = {
			id: "host-remote",
			name: "Remote",
			host: "remote.example.test",
			port: 22,
			user: "dev",
			auth: "auto",
		};
		const onBrowse = vi.fn();
		useStore.setState({ projects: [], sshHosts: [remote] });
		renderBody({ initialHostId: remote.id, onBrowse });

		fireEvent.click(
			screen.getByRole("button", { name: t("common.location") }),
		);

		expect(onBrowse).toHaveBeenCalledWith(remote.id);
	});
});

describe("managed runtime creation", () => {
	it.each([false, true])("waits for SSH creation before presenting and preserves retry (callback: %s)", async (withCallback) => {
		const host: SshHostConfig = {
			id: "host-remote",
			name: "Remote",
			host: "remote.example.test",
			port: 22,
			user: "dev",
			auth: "auto",
		};
		const project: Project = {
			id: "project-remote",
			name: "Remote folder",
			path: "/srv/repo",
			kind: "ssh",
			sshHostId: host.id,
			isRepo: false,
		};
		const agent: Agent = {
			id: "agent-remote",
			name: "claude-1",
			provider: "claude",
			projectId: project.id,
			worktreePath: project.path,
			branch: "",
			sessionId: "agent-remote",
			sessionKind: "ssh",
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "ssh",
				hostId: host.id,
				sessionId: "agent-remote",
				workspaceId: project.id,
				createIdempotencyKey: "create-remote",
				commandBridgeNonce: "bridge-remote",
			},
		};
		const create = deferred<unknown>();
		const remoteAddAgent = vi.fn().mockResolvedValue(agent);
		addAgent = remoteAddAgent;
		mocks.ensureProjectForPath.mockResolvedValue(project);
		mocks.beginManagedRuntimeEnsure.mockReturnValue({
			source: "ssh",
			receipt: create.promise,
		});
		useStore.setState({
			projects: [project],
			sshHosts: [host],
			agents: [],
			ensureProjectForPath: mocks.ensureProjectForPath,
		});
		const onClose = vi.fn();
		const onCreated = withCallback ? vi.fn() : undefined;
		renderBody({ initialHostId: host.id, onClose, onCreated });
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(mocks.beginManagedRuntimeEnsure).toHaveBeenCalledWith(agent, {
				columns: 120,
				rows: 30,
			}),
		);
		expect(onClose).not.toHaveBeenCalled();
		expect(mocks.openAgentPanelOnDesktop).not.toHaveBeenCalled();
		if (onCreated) expect(onCreated).not.toHaveBeenCalled();

		await act(async () => {
			create.reject(new Error("remote create failed"));
		});

		await screen.findByText("remote create failed");
		expect(onClose).not.toHaveBeenCalled();
		expect(mocks.openAgentPanelOnDesktop).not.toHaveBeenCalled();
		if (onCreated) expect(onCreated).not.toHaveBeenCalled();
		const launched = { ...agent, sessionId: "remote-successor" };
		mocks.beginManagedRuntimeEnsure.mockReturnValue({
			source: "ssh",
			receipt: Promise.resolve({ agent: launched }),
		});
		expect(submitButton().textContent).toContain(t("common.retry"));
		expect(screen.queryByRole("button", { name: t("agents.account.loginOnHost") })).toBeNull();
		fireEvent.click(submitButton());
		await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
		expect(remoteAddAgent).toHaveBeenCalledOnce();
		if (onCreated) {
			expect(onCreated).toHaveBeenCalledExactlyOnceWith(launched);
			expect(mocks.openAgentPanelOnDesktop).not.toHaveBeenCalled();
		} else {
			expect(mocks.openAgentPanelOnDesktop).toHaveBeenCalledExactlyOnceWith(
				expect.anything(), launched,
			);
		}
		expect(mocks.beginManagedRuntimeEnsure).toHaveBeenLastCalledWith(agent, {
			columns: 120,
			rows: 30,
		});
	});

	it.each([
		new Error("remote_credential_unavailable: remote profile has no credential"),
		"remote_credential_unavailable: remote profile has no credential",
		{ code: "remote_credential_unavailable" },
	])("offers login in the selected remote profile without creating another Agent (%s)", async (failure) => {
		const host: SshHostConfig = {
			id: "host-login", name: "Remote", host: "remote.example.test",
			port: 22, user: "dev", auth: "auto",
		};
		const project: Project = {
			...repo, id: "remote-login", kind: "ssh", sshHostId: host.id,
			path: "/srv/repo", isRepo: true,
		};
		const agent: Agent = {
			...createdAgent, projectId: project.id, provider: "codex",
			accountId: codexWork.id, worktreePath: "/srv/repo/.worktrees/feature", sessionKind: "ssh",
		};
		const register = vi.fn().mockResolvedValue(agent);
		addAgent = register;
		const create = deferred<unknown>();
		mocks.ensureProjectForPath.mockResolvedValue(project);
		mocks.beginManagedRuntimeEnsure.mockReturnValue({ source: "ssh", receipt: create.promise });
		mocks.prepareRemoteAccountLogin.mockResolvedValue("remote-login-command");
		mocks.listRemoteDir.mockResolvedValue([{ name: "pnpm-lock.yaml", isDir: false }]);
		useStore.setState({ projects: [project], sshHosts: [host], agents: [] });
		const onClose = vi.fn();
		renderBody({ initialHostId: host.id, initialProvider: "codex", onClose });
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());
		await waitFor(() => expect(mocks.beginManagedRuntimeEnsure).toHaveBeenCalledOnce());
		expect(mocks.openTerminal).toHaveBeenCalledOnce();
		expect(mocks.openTerminal).toHaveBeenCalledWith(
			expect.anything(),
			expect.objectContaining({
				kind: "ssh",
				hostId: host.id,
				hostName: host.name,
				cwd: agent.worktreePath,
				commandLine: expect.stringMatching(/pnpm install$/),
			}),
		);
		await act(async () => create.reject(failure));
		fireEvent.click(await screen.findByRole("button", { name: t("agents.account.loginOnHost") }));
		await waitFor(() => expect(mocks.openTerminal).toHaveBeenCalledTimes(2));
		expect(mocks.prepareRemoteAccountLogin).toHaveBeenCalledWith(host, agent.worktreePath, codexWork);
		expect(mocks.openTerminal).toHaveBeenLastCalledWith(
			expect.anything(),
			expect.objectContaining({
				kind: "ssh",
				hostId: host.id,
				hostName: host.name,
				cwd: agent.worktreePath,
				commandLine: "remote-login-command",
			}),
		);
		expect(onClose).toHaveBeenCalledOnce();
		expect(register).toHaveBeenCalledOnce();
		expect(mocks.beginManagedRuntimeEnsure).toHaveBeenCalledOnce();
	});

	it("installs a CLI the SSH Host cannot find on that Host, then Try again starts the same agent", async () => {
		// This computer's platform does not pick the Host's installer.
		setDesktopPlatform("windows");
		const host: SshHostConfig = {
			id: "host-install", name: "build-box", host: "build.example.test",
			port: 22, user: "dev", auth: "auto",
		};
		const project: Project = {
			...repo, id: "remote-install", kind: "ssh", sshHostId: host.id,
			path: "/srv/repo", isRepo: false,
		};
		const agent: Agent = {
			...createdAgent, projectId: project.id, provider: "claude",
			worktreePath: project.path, sessionKind: "ssh",
		};
		const register = vi.fn().mockResolvedValue(agent);
		addAgent = register;
		const create = deferred<unknown>();
		mocks.ensureProjectForPath.mockResolvedValue(project);
		mocks.beginManagedRuntimeEnsure.mockReturnValue({ source: "ssh", receipt: create.promise });
		useStore.setState({ projects: [project], sshHosts: [host], agents: [] });
		const onClose = vi.fn();
		renderBody({ initialHostId: host.id, initialProvider: "claude", onClose });
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());
		await waitFor(() => expect(mocks.beginManagedRuntimeEnsure).toHaveBeenCalledOnce());
		const message = t("agents.remote.cliNotFound", {
			provider: "Claude Code", host: host.name, command: "claude",
		});
		await act(async () => create.reject(Object.assign(new Error(message), {
			code: "remote_provider_preflight_failed",
			reason: "executable_not_found",
			provider: "claude",
			status: 127,
		})));
		await screen.findByText(sentence(message));
		fireEvent.click(screen.getByText(t("agents.add.installationGuide")));
		screen.getByText(t("agents.add.installationGuideHintHost", { host: host.name }));
		const command = providerInstallCommand("claude", "linux")!;
		screen.getByRole("button", { name: t("onboarding.checklist.copyCommand", { command }) });
		expect(submitButton().textContent).toContain(t("common.retry"));
		expect(mocks.openTerminal).not.toHaveBeenCalled();

		fireEvent.click(screen.getByRole("button", { name: `Claude Code ${t("common.install")}` }));

		expect(mocks.openTerminal).toHaveBeenCalledExactlyOnceWith(expect.anything(), {
			kind: "ssh",
			hostId: host.id,
			hostName: host.name,
			commandLine: providerInstallExecutionCommand("claude", command, "linux"),
			title: `Claude Code ${t("common.install")}`,
		});
		expect(mocks.openCommandTerminalPanel).not.toHaveBeenCalled();
		// The agent is already registered: the dialog stays for Try again.
		expect(onClose).not.toHaveBeenCalled();
		expect(submitButton().textContent).toContain(t("common.retry"));

		mocks.beginManagedRuntimeEnsure.mockReturnValue({
			source: "ssh", receipt: Promise.resolve({ agent }),
		});
		fireEvent.click(submitButton());
		await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
		expect(register).toHaveBeenCalledOnce();
		expect(mocks.beginManagedRuntimeEnsure).toHaveBeenCalledTimes(2);
		expect(mocks.beginManagedRuntimeEnsure).toHaveBeenLastCalledWith(agent, { columns: 120, rows: 30 });
		expect(mocks.openAgentPanelOnDesktop).toHaveBeenCalledExactlyOnceWith(expect.anything(), agent);
		expect(mocks.openTerminal).toHaveBeenCalledOnce();
	});

	it("offers no install guide for other SSH start failures", async () => {
		const host: SshHostConfig = {
			id: "host-cwd", name: "build-box", host: "build.example.test",
			port: 22, user: "dev", auth: "auto",
		};
		const project: Project = {
			...repo, id: "remote-cwd", kind: "ssh", sshHostId: host.id,
			path: "/srv/repo", isRepo: false,
		};
		addAgent = vi.fn().mockResolvedValue({
			...createdAgent, projectId: project.id, worktreePath: project.path, sessionKind: "ssh",
		});
		const create = deferred<unknown>();
		mocks.ensureProjectForPath.mockResolvedValue(project);
		mocks.beginManagedRuntimeEnsure.mockReturnValue({ source: "ssh", receipt: create.promise });
		useStore.setState({ projects: [project], sshHosts: [host], agents: [] });
		renderBody({ initialHostId: host.id, initialProvider: "claude" });
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());
		await waitFor(() => expect(mocks.beginManagedRuntimeEnsure).toHaveBeenCalledOnce());
		await act(async () => create.reject(Object.assign(new Error("cd: /srv/repo: No such file or directory"), {
			code: "remote_provider_preflight_failed",
			reason: "cwd_unavailable",
			provider: "claude",
			status: 1,
		})));
		await screen.findByText("cd: /srv/repo: No such file or directory");
		expect(screen.queryByText(t("agents.add.installationGuide"))).toBeNull();
	});
});

describe("an SSH Host with a Dure backend", () => {
	const host: SshHostConfig = {
		id: "host-backend", name: "Build box", host: "backend.example.test",
		port: 22, user: "dure", auth: "auto",
	};
	const project: Project = {
		...repo, id: "remote-repo", kind: "ssh", sshHostId: host.id, path: "/srv/repo",
	};
	let spawn: (operation: string) => unknown;
	let requests: Array<{ operation: string; route: unknown; body: Record<string, unknown> }>;
	/** The logins the Host's backend registered; a throw is a failed read. */
	let registered: () => string[];
	/** The logins it observed signed out, when asked to observe them. */
	let signedOut: string[];
	/** Until it settles, the Host has not said whether a backend runs it. */
	let profilesAnswered: Promise<void>;
	/** A backend of its own for each test: what a window read of one stays. */
	let profileId = "";
	let backends = 0;
	/** No two backends share a generation. */
	const generation = () => `generation-${profileId}`;
	/** The Host backend's own launch defaults, or that it predates them. */
	let hostDefaults: { features: string[] } | "predates";
	let hostDefaultsPuts: Array<Record<string, unknown>>;
	/** A write to the Host's launch defaults waits for this. */
	let hostDefaultsPutGate: Promise<void> | undefined;

	/** The Host backend's answer to a launch defaults request, as a backend
	 * from before launch features answers when `hostDefaults` says so. */
	function hostLaunchDefaults(operation: string, body: Record<string, unknown>) {
		if (hostDefaults === "predates" && body.schemaVersion === 2) {
			throw {
				code: "backend_transport_capability_missing",
				details: { capability: "provider_launch_defaults.features.v1" },
			};
		}
		const put = operation === "provider_launch_defaults.put";
		if (put) {
			hostDefaultsPuts.push(body);
			const written = body.defaults as { claude: { features?: string[] } };
			hostDefaults = { features: written.claude.features ?? [] };
		}
		const features = hostDefaults === "predates" ? [] : hostDefaults.features;
		const revision = 1 + hostDefaultsPuts.length;
		const document = {
			schemaVersion: features.length > 0 ? 2 : 1,
			revision,
			defaults: {
				claude: {
					permissionMode: "require_approvals",
					...(features.length > 0 ? { features } : {}),
				},
			},
			fingerprint: `sha256:${String(revision).repeat(64)}`,
		};
		return {
			schemaVersion: 1, backendId: "dure-local", backendGeneration: generation(),
			routeAuthority: testDureBackendRouteAuthority("dure-local", generation(), profileId),
			result: put
				? {
						schemaVersion: 1,
						receipt: {
							schemaVersion: body.schemaVersion, idempotencyKey: body.idempotencyKey,
							expectedRevision: body.expectedRevision, disposition: "updated",
							document, updatedAtMs: 10,
						},
					}
				: { schemaVersion: 1, document },
		};
	}

	beforeEach(() => {
		requests = [];
		spawn = () => undefined;
		hostDefaults = { features: [] };
		hostDefaultsPuts = [];
		hostDefaultsPutGate = undefined;
		registered = () => [];
		signedOut = [];
		profilesAnswered = Promise.resolve();
		profileId = `build-${++backends}`;
		const hostBackend = createAgentRunBackendFixture({ projectId: repo.id, profileId, backendGeneration: generation() });
		const localInvoke = invokeMock.getMockImplementation()!;
		invokeMock.mockImplementation(async (command, args) => {
			const request = args as { operation?: string; route?: { profileId?: string; authority?: { profileId: string } }; body?: Record<string, unknown> };
			if (command === "dure_backend_profiles") {
				await profilesAnswered;
				return { schemaVersion: 1, profiles: [testDureBackendProfile(profileId, "ssh")] };
			}
			if (command === "ssh_exec_once") {
				return { stdout: `${"e".repeat(40)}\n`, stderr: "", code: 0 };
			}
			const profile = request?.route?.profileId ?? request?.route?.authority?.profileId;
			if (command === "dure_backend_route_assert" && profile === profileId) {
				return hostBackend.invokeCommand(command, args as never);
			}
			if (command === "dure_backend_request" && request.operation?.startsWith("provider_launch_defaults.") && profile === profileId) {
				if (request.operation.endsWith(".put")) await hostDefaultsPutGate;
				return hostLaunchDefaults(request.operation, request.body ?? {});
			}
			if (command === "dure_backend_request" && request.operation?.startsWith("agent_spawn.")) {
				requests.push(request as never);
				const answer = await spawn(request.operation);
				return answer ?? hostBackend.invokeCommand(command, args as never);
			}
			if (command === "dure_backend_request" && request.operation === "provider_recovery.get" && profile === profileId) {
				const routeAuthority = testDureBackendRouteAuthority("dure-local", generation(), profileId);
				const providerId = request.body?.providerId as string;
				return {
					schemaVersion: 1, backendId: "dure-local", backendGeneration: generation(), routeAuthority,
					result: {
						schemaVersion: 1, policy: null,
						profiles: registered().map((referenceId) => ({
							schemaVersion: 1, providerId, referenceId, credentialGeneration: `generation-${referenceId}`,
						})),
						...(request.body?.observeLogins
							? { logins: signedOut.map((referenceId) => ({ credentialGeneration: `generation-${referenceId}`, signedIn: false })) }
							: {}),
					},
				};
			}
			if (request?.operation === "provider_credential_profile.register") {
				const local = await localInvoke(command, args) as object;
				return { ...local, backendGeneration: generation(), routeAuthority: testDureBackendRouteAuthority("dure-local", generation(), profileId) };
			}
			return localInvoke(command, args);
		});
		mocks.ensureProjectForPath.mockResolvedValue(project);
		mocks.listRemoteDir.mockResolvedValue([{ name: "pnpm-lock.yaml", isDir: false }]);
		useStore.setState({ projects: [project], sshHosts: [host], agents: [], activeAccounts: {} });
	});

	it("starts the agent there, with setup off so that Chat stays possible", async () => {
		const onClose = vi.fn();
		renderBody({ initialHostId: host.id, initialProvider: "claude", onClose });
		await waitForSubmitEnabled();
		await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("dure_backend_profiles"));
		await act(async () => { fireEvent.click(submitButton()); });

		await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
		const preview = requests.find(({ operation }) => operation === "agent_spawn.preview")!;
		expect(preview.route).toMatchObject({ kind: "exact", authority: { profileId } });
		expect(preview.body).toMatchObject({ projectPath: project.path });
		expect(preview.body).not.toHaveProperty("setupCommand");
		expect(addAgent).not.toHaveBeenCalled();
		expect(mocks.beginManagedRuntimeEnsure).not.toHaveBeenCalled();
	});

	describe("Code Mode, which a terminal agent started there takes from the Host's backend", () => {
		const line = (key: string) => t(`agents.hostBackend.codeMode.${key}`, { host: host.name });
		/** The dialog's Code Mode line; the Host's name sits in a span of its own. */
		const shownLine = () => document.querySelector("[data-host-code-mode]")?.textContent ?? null;
		const findLine = (key: string) =>
			waitFor(() => expect(shownLine()).toContain(line(key)));
		let previous: ReturnType<typeof useStore.getState>;
		/** The default agent pane and the Code Mode setting on this computer. */
		const chooseHere = (defaultAgentPane: "chat" | "terminal", codeMode: boolean) =>
			act(() => {
				useStore.setState({
					uiPrefs: { ...previous.uiPrefs, defaultAgentPane },
					providerLaunchDefaultsProfileId: "local",
					providerLaunchDefaultsReaderVersion: 2,
					providerLaunchDefaults: {
						defaults: { claude: { features: codeMode ? ["experimental_code_mode"] : [] } },
					} as never,
				});
			});
		beforeEach(() => {
			previous = useStore.getState();
		});
		afterEach(() => {
			act(() => {
				useStore.setState({
					uiPrefs: previous.uiPrefs,
					providerLaunchDefaultsProfileId: previous.providerLaunchDefaultsProfileId,
					providerLaunchDefaultsReaderVersion: previous.providerLaunchDefaultsReaderVersion,
					providerLaunchDefaults: previous.providerLaunchDefaults,
				});
			});
		});

		it("says the Host's setting applies and turns it on there when it is on here", async () => {
			chooseHere("terminal", true);
			renderBody({ initialHostId: host.id, initialProvider: "claude" });
			await findLine("off");

			fireEvent.click(screen.getByRole("button", { name: line("turnOn") }));
			await findLine("on");
			expect(hostDefaultsPuts).toEqual([
				expect.objectContaining({
					schemaVersion: 2,
					defaults: {
						claude: { permissionMode: "require_approvals", features: ["experimental_code_mode"] },
					},
				}),
			]);
			expect(screen.queryByRole("button", { name: line("turnOn") })).toBeNull();
			// This computer's own setting is not what was written.
			expect(useStore.getState().providerLaunchDefaultsProfileId).toBe("local");
		});

		it("holds Add agent while Code Mode is being turned on there", async () => {
			let release = () => {};
			hostDefaultsPutGate = new Promise<void>((resolve) => {
				release = resolve;
			});
			chooseHere("terminal", true);
			renderBody({ initialHostId: host.id, initialProvider: "claude" });
			await waitForSubmitEnabled();
			await findLine("off");

			fireEvent.click(screen.getByRole("button", { name: line("turnOn") }));
			await waitFor(() => expect((submitButton() as HTMLButtonElement).disabled).toBe(true));
			await act(async () => release());
			await findLine("on");
			await waitForSubmitEnabled();
		});

		it("says it is on there even when it is off here", async () => {
			hostDefaults = { features: ["experimental_code_mode"] };
			chooseHere("terminal", false);
			renderBody({ initialHostId: host.id, initialProvider: "claude" });
			await findLine("on");
			expect(screen.queryByRole("button", { name: line("turnOn") })).toBeNull();
		});

		it("says nothing where this app offers no Code Mode, as Settings → General", async () => {
			hostDefaults = { features: ["experimental_code_mode"] };
			chooseHere("terminal", false);
			act(() => {
				useStore.setState({ providerLaunchDefaultsReaderVersion: 1 });
			});
			renderBody({ initialHostId: host.id, initialProvider: "claude" });
			await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("dure_backend_profiles"));
			await waitForSubmitEnabled();
			expect(shownLine()).toBeNull();
			expect(
				invokeMock.mock.calls.some(
					([command, args]) =>
						command === "dure_backend_request" &&
						(args as { operation?: string }).operation === "provider_launch_defaults.get",
				),
			).toBe(false);
		});

		it("says nothing when it is off on both", async () => {
			chooseHere("terminal", false);
			renderBody({ initialHostId: host.id, initialProvider: "claude" });
			await waitFor(() =>
				expect(
					invokeMock.mock.calls.some(
						([command, args]) =>
							command === "dure_backend_request" &&
							(args as { operation?: string }).operation === "provider_launch_defaults.get",
					),
				).toBe(true),
			);
			await act(async () => {});
			expect(shownLine()).toBeNull();
		});

		it("says nothing for an agent that opens as Chat, or one on this computer", async () => {
			chooseHere("chat", true);
			renderBody({ initialHostId: host.id, initialProvider: "claude" });
			await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("dure_backend_profiles"));
			await waitForSubmitEnabled();
			expect(shownLine()).toBeNull();

			chooseHere("terminal", true);
			await findLine("off");
			fireEvent.click(screen.getByRole("button", { name: new RegExp(`^${t("common.local")}`) }));
			expect(shownLine()).toBeNull();
		});

		it("keeps saying the setting doesn't reach a Host's backend that predates it", async () => {
			hostDefaults = "predates";
			chooseHere("terminal", true);
			renderBody({ initialHostId: host.id, initialProvider: "claude" });
			await findLine("unsupported");
			expect(screen.queryByRole("button", { name: line("turnOn") })).toBeNull();
			expect(hostDefaultsPuts).toEqual([]);
		});
	});

	it("says that the Host's backend can't be reached and starts nothing beside it", async () => {
		spawn = () => {
			throw { code: "backend_transport_ssh_failed", message: "ssh: exit 255" };
		};
		const onClose = vi.fn();
		renderBody({ initialHostId: host.id, initialProvider: "claude", onClose });
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());

		await screen.findByText(sentence(t("agents.hostBackend.unreachable", { host: host.name })));
		expect(onClose).not.toHaveBeenCalled();
		expect(addAgent).not.toHaveBeenCalled();
	});

	it("retries a Run whose outcome is unknown where it was sent, with the choices locked until then", async () => {
		let lost = true;
		spawn = (operation) => {
			if (!lost || operation === "agent_spawn.preview") return undefined;
			if (operation === "agent_spawn.status") lost = false;
			throw { code: "backend_transport_timeout", message: "response lost" };
		};
		const onClose = vi.fn();
		renderBody({ initialHostId: host.id, initialProvider: "claude", onClose });
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());

		const retry = await screen.findByRole("button", { name: new RegExp(t("common.retry")) });
		await waitFor(() => expect(retry).toHaveProperty("disabled", false));
		const thisComputer = screen.getByRole("button", { name: new RegExp(`^${t("common.local")}`) });
		expect(thisComputer.closest("fieldset")).toHaveProperty("disabled", true);

		fireEvent.click(retry);
		await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
		for (const { route } of requests)
			expect(route).toMatchObject({ authority: { profileId } });
	});

	it("starts on a login that Host's backend registered, copying nothing to it (#1432)", async () => {
		// The same folder name here and on the Host: the Host's own login wins.
		const shared = { ...claudeWork, id: "claude-work" };
		registered = () => ["claude-work"];
		useStore.setState({ accounts: [shared], activeAccounts: { claude: shared.id } });
		const onClose = vi.fn();
		renderBody({ initialHostId: host.id, initialProvider: "claude", onClose });
		await waitForSubmitEnabled();
		await waitFor(() =>
			expect(invokeMock).toHaveBeenCalledWith("dure_backend_request", expect.objectContaining({ operation: "provider_recovery.get" })),
		);
		await act(async () => { fireEvent.click(submitButton()); });

		await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
		const preview = requests.find(({ operation }) => operation === "agent_spawn.preview")!;
		expect(preview.body).toMatchObject({
			executionProfile: { kind: "credential_reference", reference_id: "claude-work", credential_generation: "generation-claude-work" },
		});
		expect(mocks.preflightRemoteAccountLaunch).not.toHaveBeenCalled();
		expect(invokeMock).not.toHaveBeenCalledWith("dure_backend_request", expect.objectContaining({ operation: "provider_credential_profile.register" }));
	});

	it("waits for the Host to say whether a backend runs it before offering accounts or starting", async () => {
		let answer!: () => void;
		profilesAnswered = new Promise((resolve) => {
			answer = resolve;
		});
		useStore.setState({ activeAccounts: { claude: claudeWork.id } });
		const onClose = vi.fn();
		renderBody({ initialHostId: host.id, initialProvider: "claude", onClose });
		await screen.findByRole("button", { name: t("common.advanced") });
		// Nothing of this computer's is offered meanwhile, and nothing starts.
		expect(submitButton().disabled).toBe(true);
		fireEvent.click(screen.getByRole("button", { name: t("common.advanced") }));
		expect(
			screen.getByRole("combobox", { name: t("agents.account.credential") }).textContent,
		).toBe(t("agents.account.defaultCli"));
		await act(async () => answer());
		await waitForSubmitEnabled();
		await act(async () => { fireEvent.click(submitButton()); });
		await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
		expect(addAgent).not.toHaveBeenCalled();
		expect(mocks.preflightRemoteAccountLaunch).not.toHaveBeenCalled();
		expect(requests.some(({ operation }) => operation === "agent_spawn.preview")).toBe(true);
	});

	it("never preselects a login that backend found signed out", async () => {
		const shared = { ...claudeWork, id: "claude-work" };
		registered = () => ["claude-work"];
		signedOut = ["claude-work"];
		useStore.setState({ accounts: [shared], activeAccounts: { claude: shared.id } });
		const onClose = vi.fn();
		renderBody({ initialHostId: host.id, initialProvider: "claude", onClose });
		// Opening the choice observes the backend's logins.
		fireEvent.click(await screen.findByRole("button", { name: t("common.advanced") }));
		await waitFor(() =>
			expect(screen.getByRole("combobox", { name: t("agents.account.credential") }).textContent)
				.toBe(t("agents.account.defaultCli")),
		);
		await waitForSubmitEnabled();
		await act(async () => { fireEvent.click(submitButton()); });
		await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
		const preview = requests.find(({ operation }) => operation === "agent_spawn.preview")!;
		expect(preview.body).toMatchObject({ executionProfile: { kind: "provider_default" } });
	});

	it("offers none of this computer's accounts there, and names the command that adds a login", async () => {
		useStore.setState({ activeAccounts: { codex: codexWork.id } });
		renderBody({ initialHostId: host.id, initialProvider: "codex" });
		fireEvent.click(await screen.findByRole("button", { name: t("common.advanced") }));
		// The Host's name is kept on one line inside the sentence.
		await waitFor(() =>
			expect(document.body.textContent).toContain(t("agents.account.addHostLogin", { host: host.name })),
		);
		const command = `dure accounts add codex --backend ${profileId}`;
		expect(screen.getByRole("button", { name: t("onboarding.checklist.copyCommand", { command }) })).toBeTruthy();
		expect(screen.queryByText(codexWork.name)).toBeNull();
	});

	it("says when that backend's logins can't be read, and reads them again", async () => {
		let unreadable = true;
		registered = () => {
			if (unreadable) throw { code: "backend_transport_timeout", message: "no answer" };
			return [];
		};
		renderBody({ initialHostId: host.id, initialProvider: "codex" });
		fireEvent.click(await screen.findByRole("button", { name: t("common.advanced") }));
		const shown = (text: string) =>
			waitFor(() => expect(document.body.textContent).toContain(text));
		await shown(t("agents.account.hostLoginsFailed", { host: host.name }));
		unreadable = false;
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		await shown(t("agents.account.addHostLogin", { host: host.name }));
	});

	it("installs a CLI that backend misses on the Host, in a pane the closed dialog leaves usable", async () => {
		setDesktopPlatform("windows");
		spawn = (operation) => {
			if (operation === "agent_spawn.preview") return undefined;
			throw {
				code: "agent_spawn_provider_unavailable",
				message: "Provider executable not found.",
				details: { reasonCode: "provider_executable_not_found", disposition: "terminal" },
			};
		};
		const onClose = vi.fn();
		renderBody({ initialHostId: host.id, initialProvider: "claude", onClose });
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());
		fireEvent.click(await screen.findByText(t("agents.add.installationGuide")));
		screen.getByText(t("agents.add.installationGuideHintHost", { host: host.name }));
		fireEvent.click(screen.getByRole("button", { name: `Claude Code ${t("common.install")}` }));

		expect(mocks.openTerminal).toHaveBeenCalledExactlyOnceWith(
			expect.anything(),
			expect.objectContaining({
				kind: "ssh",
				hostId: host.id,
				commandLine: providerInstallExecutionCommand("claude", providerInstallCommand("claude", "linux")!, "linux"),
			}),
		);
		expect(onClose).toHaveBeenCalledOnce();
	});
});

describe("canonical backend Run", () => {
	it("opens and copies provider setup guidance without losing the original Run", async () => {
		setDesktopPlatform("macos");
		const copy = vi.fn().mockResolvedValue(undefined);
		const clipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
		Object.defineProperty(navigator, "clipboard", {
			configurable: true, value: { writeText: copy },
		});
		const originalInvoke = invokeMock.getMockImplementation()!;
		const applyBodies: unknown[] = [];
		let preview: unknown;
		let unavailable = true;
		invokeMock.mockImplementation(async (command, args) => {
			const request = args as { operation?: string; body?: unknown };
			if (command === "dure_backend_request") {
				if (request.operation === "agent_spawn.status") return preview;
				if (request.operation === "agent_spawn.apply") {
					applyBodies.push(request.body);
					if (unavailable) throw {
						code: "agent_spawn_provider_unavailable",
						message: "Provider executable not found.",
						details: { reasonCode: "provider_executable_not_found", disposition: "retry_same" },
					};
				}
			}
			const result = await originalInvoke(command, args);
			if (request.operation === "agent_spawn.preview") preview = result;
			return result;
		});
		const onClose = vi.fn();
		try {
			renderBody({ initialProvider: "claude", onClose });
			await waitForSubmitEnabled();
			await act(async () => { fireEvent.click(submitButton()); });
			expect(document.body.textContent).toContain(t("ipc.dureRun.providerNotFound"));
			// The error's message reaches people, not its class name.
			expect(document.body.textContent).not.toContain("DureAgentRunError");
			const guide = screen.getByText(t("agents.add.installationGuide"));
			fireEvent.click(guide);
			const command = providerInstallCommand("claude", "macos")!;
			chooseSelectValue(screen.getByRole("combobox", { name: t("common.agent") }), "codex");
			// An edited selection does not relabel the failure or replace its Run.
			fireEvent.click(screen.getByRole("button", {
				name: t("onboarding.checklist.copyCommand", { command }),
			}));
			await waitFor(() => expect(copy).toHaveBeenCalledWith(command));
			fireEvent.click(guide);
			expect(onClose).not.toHaveBeenCalled();
			expect(mocks.openCommandTerminalOn).not.toHaveBeenCalled();
			expect(mocks.openCommandTerminalPanel).not.toHaveBeenCalled();
			expect(mocks.presentManagedRun).not.toHaveBeenCalled();
			expect(applyBodies).toHaveLength(1);
			unavailable = false;
			fireEvent.click(submitButton());
			await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
			expect(applyBodies).toHaveLength(2);
			expect(applyBodies[1]).toEqual(applyBodies[0]);
			expect(mocks.presentManagedRun).toHaveBeenCalledOnce();
		} finally {
			if (clipboard) Object.defineProperty(navigator, "clipboard", clipboard);
			else Reflect.deleteProperty(navigator, "clipboard");
		}
	});

	it("installs the missing CLI in a pane of the target Space, then closes so the pane is usable", async () => {
		setDesktopPlatform("macos");
		const originalInvoke = invokeMock.getMockImplementation()!;
		let preview: unknown;
		invokeMock.mockImplementation(async (command, args) => {
			const request = args as { operation?: string };
			if (command === "dure_backend_request") {
				if (request.operation === "agent_spawn.status") return preview;
				if (request.operation === "agent_spawn.apply") throw {
					code: "agent_spawn_provider_unavailable",
					message: "Provider executable not found.",
					details: { reasonCode: "provider_executable_not_found", disposition: "retry_same" },
				};
			}
			const result = await originalInvoke(command, args);
			if (request.operation === "agent_spawn.preview") preview = result;
			return result;
		});
		const onClose = vi.fn();
		renderBody({ initialProvider: "kimi", onClose });
		await waitForSubmitEnabled();
		await act(async () => { fireEvent.click(submitButton()); });
		fireEvent.click(screen.getByText(t("agents.add.installationGuide")));
		expect(mocks.openCommandTerminalPanel).not.toHaveBeenCalled();

		fireEvent.click(screen.getByRole("button", { name: `Kimi Code ${t("common.install")}` }));

		expect(mocks.openCommandTerminalPanel).toHaveBeenCalledExactlyOnceWith("desktop-1", {
			title: `Kimi Code ${t("common.install")}`,
			command: expect.stringContaining("https://code.kimi.com/kimi-code/install.sh"),
			closeOnSuccess: true,
			onExit: expect.any(Function),
		});
		expect(onClose).toHaveBeenCalledOnce();
		expect(mocks.presentManagedRun).not.toHaveBeenCalled();
	});

	it("launches an existing branch through Run at the selected branch commit", async () => {
		mocks.listBranches.mockResolvedValue([{ name: "feature-existing" }]);
		const backend = createAgentRunBackendFixture({ projectId: repo.id });
		invokeMock.mockImplementation((command, arguments_) => {
			if (command === "git_exec") {
				const { args } = arguments_ as { args: string[] };
				return Promise.resolve({
					stdout: (args[2] === "refs/heads/feature-existing^{commit}"
						? "b"
						: "a"
					).repeat(40),
					stderr: "",
					code: 0,
				});
			}
			return backend.invokeCommand(
				command,
				(arguments_ ?? {}) as Record<string, unknown>,
			);
		});
		useStore.setState({ accounts: [], activeAccounts: {} });
		const onClose = vi.fn();
		renderBody({ onClose });
		fireEvent.change(
			await screen.findByPlaceholderText("이름 · #1234 · 브랜치 · GitHub URL"),
			{ target: { value: "feature-existing" } },
		);
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());

		await waitFor(() => expect(mocks.presentManagedRun).toHaveBeenCalledOnce());
		expect(backend.operations).toEqual([
			"provider_recovery.get",
			"agent_spawn.preview",
			"agent_spawn.apply",
		]);
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			worktree: {
				kind: "dedicated",
				branch: "feature-existing",
				branch_mode: "existing",
				base_commit_sha: "b".repeat(40),
			},
		});
		expect(mocks.createSaga).not.toHaveBeenCalled();
		expect(addAgent).not.toHaveBeenCalled();
		expect(onClose).toHaveBeenCalledOnce();
	});

	it("keeps the completed Run as a background projection when no Space is available", async () => {
		const backend = createAgentRunBackendFixture({ projectId: repo.id });
		invokeMock.mockImplementation((command, arguments_) =>
			backend.invokeCommand(
				command,
				(arguments_ ?? {}) as Record<string, unknown>,
			),
		);
		useStore.setState({
			accounts: [],
			activeAccounts: {},
			spaces: [],
		});
		const onClose = vi.fn();
		renderBody({ onClose });
		fireEvent.click(
			await screen.findByRole("switch", { name: "전용 워크트리에 격리" }),
		);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(backend.operations).toEqual([
				"provider_recovery.get",
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(mocks.presentManagedRunInBackground).toHaveBeenCalledOnce();
		expect(mocks.createSaga).not.toHaveBeenCalled();
		expect(addAgent).not.toHaveBeenCalled();
		expect(onClose).toHaveBeenCalledOnce();
	});

	it("uses agent_spawn as the only writer for a compatible local launch", async () => {
		const backend = createAgentRunBackendFixture({ projectId: repo.id });
		invokeMock.mockImplementation((command, arguments_) =>
			backend.invokeCommand(
				command,
				(arguments_ ?? {}) as Record<string, unknown>,
			),
		);
		useStore.setState({
			accounts: [],
			activeAccounts: {},
			spaces: [{ id: "desktop-1", name: "Main" }],
		});
		const onClose = vi.fn();
		renderBody({ onClose });
		fireEvent.click(
			await screen.findByRole("switch", { name: "전용 워크트리에 격리" }),
		);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(backend.operations).toEqual([
				"provider_recovery.get",
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		// Registration is admission-on-miss only (addAgentCanonicalRun.test.ts):
		// a project the backend already resolves must not pay a registration
		// round-trip, which would conflict with pre-registered roots.
		expect(invokeMock).not.toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({ operation: "projects.register" }),
		);
		await waitFor(() => expect(mocks.presentManagedRun).toHaveBeenCalledOnce());
		expect(mocks.createSaga).not.toHaveBeenCalled();
		expect(onClose).toHaveBeenCalledOnce();
	});

	it("pins a basic-mode Terminal choice to the PTY surface on the wire request", async () => {
		useStore.setState((state) => ({
			uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" as const, defaultAgentPane: "terminal" },
		}));
		renderBody();
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			interactionPreference: "native_cli",
		});
	});

	it.each(["basic", "pro"] as const)("uses the %s interface's Chat preference in the actual new-agent request", async (interfaceMode) => {
		useStore.setState((state) => ({ uiPrefs: { ...state.uiPrefs, interfaceMode, defaultAgentPane: "chat" } }));
		renderBody();
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());
		await waitFor(() => expect(defaultBackend.operations).toContain("agent_spawn.preview"));
		expect(backendRequestBody("agent_spawn.preview")).not.toHaveProperty("interactionPreference");
	});

	it("continues one durable Run to a pane after a recoverable launch failure", async () => {
		const backend = createAgentRunBackendFixture({ projectId: repo.id });
		useStore.setState({ accounts: [], activeAccounts: {} });
		let applyCount = 0;
		invokeMock.mockImplementation(async (command, arguments_) => {
			const response = await backend.invokeCommand(
				command,
				(arguments_ ?? {}) as Record<string, unknown>,
			);
			const operation = (arguments_ as { operation?: string } | undefined)
				?.operation;
			if (operation !== "agent_spawn.apply") return response;
			applyCount += 1;
			if (applyCount !== 1) {
				return response;
			}
			const retry = structuredClone(response) as {
				result: {
					receipt: {
						state: string;
						lastSequence: number;
						completed: unknown[];
						recovery: Record<string, unknown>;
					};
				};
			};
			retry.result.receipt.state = "retry_required";
			retry.result.receipt.lastSequence = 5;
			retry.result.receipt.completed = [];
			retry.result.receipt.recovery = {
				kind: "retry_required",
				stage: "structured_launch",
				failed_attempt: 1,
				error_code: "claude_conversation_host_attach_failed",
				inputs: { stage: "structured_launch" },
			};
			return retry;
		});
		const onClose = vi.fn();
		renderBody({ onClose });
		fireEvent.click(
			await screen.findByRole("switch", { name: "전용 워크트리에 격리" }),
		);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(backend.operations).toEqual([
				"provider_recovery.get",
				"agent_spawn.preview",
				"agent_spawn.apply",
				"agent_spawn.apply",
			]),
		);
		expect(mocks.presentManagedRun).toHaveBeenCalledOnce();
		expect(mocks.createSaga).not.toHaveBeenCalled();
		expect(onClose).toHaveBeenCalledOnce();
	});

	it("reuses the frozen action after apply and status are both unreachable", async () => {
		const backend = createAgentRunBackendFixture({ projectId: repo.id });
		const previewBodies: Record<string, unknown>[] = [];
		let loseFirstOutcome = true;
		invokeMock.mockImplementation(async (command, arguments_) => {
			const call = arguments_ as
				| { operation?: string; body?: Record<string, unknown> }
				| undefined;
			if (call?.operation === "agent_spawn.preview" && call.body) {
				previewBodies.push(structuredClone(call.body));
			}
			if (call?.operation === "agent_spawn.apply" && loseFirstOutcome) {
				await backend.invokeCommand(
					command,
					(arguments_ ?? {}) as Record<string, unknown>,
				);
				throw { code: "backend_transport_timeout", message: "response lost" };
			}
			if (call?.operation === "agent_spawn.status" && loseFirstOutcome) {
				loseFirstOutcome = false;
				throw { code: "backend_transport_unreachable", message: "offline" };
			}
			return backend.invokeCommand(
				command,
				(arguments_ ?? {}) as Record<string, unknown>,
			);
		});
		useStore.setState({
			accounts: [],
			activeAccounts: {},
			spaces: [{ id: "desktop-1", name: "Main" }],
		});
		const onClose = vi.fn();
		renderBody({ onClose });
		fireEvent.click(
			await screen.findByRole("switch", { name: "전용 워크트리에 격리" }),
		);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());
		await waitFor(() => expect(loseFirstOutcome).toBe(false));
		await waitForSubmitEnabled();
		expect(onClose).not.toHaveBeenCalled();

		fireEvent.click(submitButton());
		await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
		expect(previewBodies).toHaveLength(2);
		expect(previewBodies[1]).toEqual(previewBodies[0]);
	});

	it("can always retry a kept Run, whatever the project looks like by then", async () => {
		const answer = invokeMock.getMockImplementation()!;
		let lost = true;
		invokeMock.mockImplementation(async (command, arguments_) => {
			const operation = (arguments_ as { operation?: string } | undefined)?.operation;
			if (lost && (operation === "agent_spawn.apply" || operation === "agent_spawn.status"))
				throw { code: "backend_transport_timeout", message: "response lost" };
			return answer(command, arguments_);
		});
		mocks.listBranches.mockResolvedValue([
			{ name: "main", isHead: true },
			{ name: "agent/claude-2" },
		]);
		mocks.scanWorktrees.mockResolvedValue([
			{ path: "/repo", branch: "main", isMain: true },
			{ path: "/repo/.worktrees/claude-2", branch: "agent/claude-2", isMain: false },
		]);
		useStore.setState({ accounts: [], activeAccounts: {}, agents: [] });
		const onClose = vi.fn();
		renderBody({ initialProvider: "claude", onClose });
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());
		await waitFor(() => expect(submitButton().textContent).toContain(t("common.retry")));
		await waitForSubmitEnabled();

		// Another agent takes this one's number, and the next name is in use.
		lost = false;
		act(() => {
			useStore.setState({ agents: [{ ...createdAgent, id: "other", projectId: repo.id }] });
		});
		expect(submitButton().disabled).toBe(false);
		fireEvent.click(submitButton());
		await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
	});

	it("reuses the completed Run when its projected Agent is still missing", async () => {
		const backend = createAgentRunBackendFixture({ projectId: repo.id });
		const previewBodies: Record<string, unknown>[] = [];
		invokeMock.mockImplementation((command, arguments_) => {
			const call = arguments_ as
				| { operation?: string; body?: Record<string, unknown> }
				| undefined;
			if (call?.operation === "agent_spawn.preview" && call.body) {
				previewBodies.push(structuredClone(call.body));
			}
			return backend.invokeCommand(
				command,
				(arguments_ ?? {}) as Record<string, unknown>,
			);
		});
		mocks.presentManagedRun.mockResolvedValue({
			ok: true,
			pane: { outcome: "created" },
		});
		useStore.setState({
			accounts: [],
			activeAccounts: {},
			spaces: [{ id: "desktop-1", name: "Main" }],
		});
		const onClose = vi.fn();
		renderBody({ onClose });
		fireEvent.click(
			await screen.findByRole("switch", { name: "전용 워크트리에 격리" }),
		);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());
		await waitFor(() => expect(previewBodies).toHaveLength(1));
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());
		await waitFor(() => expect(previewBodies).toHaveLength(2));

		expect(previewBodies[1]).toEqual(previewBodies[0]);
		expect(onClose).not.toHaveBeenCalled();
	});

	it("reprepares after a pre-journal route resolution failure", async () => {
		const backend = createAgentRunBackendFixture({ projectId: repo.id });
		let routeCalls = 0;
		invokeMock.mockImplementation((command, arguments_) => {
			if (command === "dure_backend_route_assert") {
				routeCalls += 1;
				if (routeCalls === 1) {
					return Promise.reject({
						code: "backend_transport_unreachable",
						message: "offline",
					});
				}
			}
			if (command === "git_exec") {
				return Promise.resolve({
					stdout: `${"d".repeat(40)}\n`,
					stderr: "",
					code: 0,
				});
			}
			return backend.invokeCommand(
				command,
				(arguments_ ?? {}) as Record<string, unknown>,
			);
		});
		useStore.setState({
			accounts: [],
			activeAccounts: {},
			spaces: [{ id: "desktop-1", name: "Main" }],
		});
		const onClose = vi.fn();
		renderBody({ onClose });
		fireEvent.click(
			await screen.findByRole("switch", { name: "전용 워크트리에 격리" }),
		);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());
		await waitFor(() => expect(routeCalls).toBe(1));
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());

		await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
		expect(routeCalls).toBe(2);
		expect(backend.operations).toEqual([
			"provider_recovery.get",
			"agent_spawn.preview",
			"agent_spawn.apply",
		]);
	});

	it("keeps a structured-capable default dedicated launch free of setup", async () => {
		const backend = createAgentRunBackendFixture({ projectId: repo.id });
		const baseCommit = "d".repeat(40);
		invokeMock.mockImplementation((command, arguments_) =>
			command === "git_exec"
				? Promise.resolve({ stdout: `${baseCommit}\n`, stderr: "", code: 0 })
				: backend.invokeCommand(
						command,
						(arguments_ ?? {}) as Record<string, unknown>,
					),
		);
		useStore.setState({ accounts: [], activeAccounts: {} });
		renderBody();
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(backend.operations).toEqual([
				"provider_recovery.get",
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		const previewCall = invokeMock.mock.calls.find(
			([, arguments_]) =>
				(arguments_ as { operation?: string }).operation ===
				"agent_spawn.preview",
		);
		if (!previewCall) throw new Error("Expected an agent_spawn.preview call");
		expect(
			(previewCall[1] as { body: Record<string, unknown> }).body,
		).toMatchObject({
			worktree: { kind: "dedicated", base_commit_sha: baseCommit },
		});
		expect(
			(previewCall[1] as { body: Record<string, unknown> }).body,
		).not.toHaveProperty("setupCommand");
		expect(mocks.createSaga).not.toHaveBeenCalled();
		expect(mocks.withDesktopDockview).not.toHaveBeenCalled();
	});
});

describe("워크트리 토글", () => {
	/** Switch가 바깥 button 안에 있으면 클릭이 두 번 반영돼 서로 상쇄된다.
	 *  실제로 그렇게 짜여 있었고 토글이 전혀 먹지 않았다. */
	it("스위치를 직접 눌러도 꺼진다", async () => {
		renderBody();
		const toggle = await screen.findByRole("switch", { name: "전용 워크트리에 격리" });
		expect(toggle.getAttribute("aria-checked")).toBe("true");

		fireEvent.click(toggle);

		await waitFor(() => expect(toggle.getAttribute("aria-checked")).toBe("false"));
	});

	it("설명 줄을 눌러도 꺼진다", async () => {
		renderBody();
		const toggle = await screen.findByRole("switch", { name: "전용 워크트리에 격리" });

		fireEvent.click(screen.getByText("새 워크트리를 만들어 그 안에서 실행"));

		await waitFor(() => expect(toggle.getAttribute("aria-checked")).toBe("false"));
	});

	it("끄면 canonical Run에 project_root를 고정한다", async () => {
		renderBody();
		const toggle = await screen.findByRole("switch", { name: "전용 워크트리에 격리" });
		fireEvent.click(toggle);
		await waitFor(() => expect(toggle.getAttribute("aria-checked")).toBe("false"));
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			worktree: { kind: "project_root" },
		});
		expect(backendRequestBody("agent_spawn.preview")).not.toHaveProperty(
			"setupCommand",
		);
		// Pro pins the PTY surface as well (owner decision 2026-09-01) — the
		// provider default no longer decides where a new agent lands.
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			interactionPreference: "native_cli",
		});
		expect(mocks.createSaga).not.toHaveBeenCalled();
	});
});

describe("기존 linked worktree", () => {
	it("목록 응답이 멈춰도 무한 로딩에 남지 않고 다시 시도할 수 있다", async () => {
		mocks.listExistingWorktrees.mockReturnValueOnce(new Promise(() => {}));
		renderBody();
		const existing = await screen.findByRole("radio", { name: "기존 워크트리" });
		vi.useFakeTimers();
		try {
			fireEvent.click(existing);
			expect(screen.getByText("워크트리 목록 불러오는 중…")).toBeTruthy();

			await act(async () => {
				await vi.advanceTimersByTimeAsync(30_000);
			});

			expect(screen.queryByText("워크트리 목록 불러오는 중…")).toBeNull();
			const retry = screen.getByRole("button", { name: "워크트리 목록 다시 시도" });
			fireEvent.click(retry);
			await act(async () => {
				await Promise.resolve();
			});
			expect(mocks.listExistingWorktrees).toHaveBeenCalledTimes(2);
			openSelect(screen.getByRole("combobox", { name: "기존 워크트리" }));
			expect(
				screen.getByRole("option", { name: /agent\/existing/ }),
			).toBeTruthy();
		} finally {
			vi.useRealTimers();
		}
	});

	it("새 워크트리 계획이 linked checkout과 충돌하면 그 exact ref로 명시 전환한다", async () => {
		mocks.listBranches.mockResolvedValue([
			{ name: existingWorktreeRef.branch, checkedOutAt: existingWorktreeRef.canonicalPath },
		]);
		mocks.scanWorktrees.mockResolvedValue([
			{
				path: existingWorktreeRef.canonicalPath,
				branch: existingWorktreeRef.branch,
				isMain: false,
			},
		]);
		renderBody();
		const branch = await screen.findByPlaceholderText("이름 · #1234 · 브랜치 · GitHub URL");
		fireEvent.change(branch, { target: { value: existingWorktreeRef.branch } });

		const chooseExisting = await screen.findByRole("button", {
			name: "이 기존 워크트리 사용",
		});
		fireEvent.click(chooseExisting);

		const existing = screen.getByRole("radio", { name: "기존 워크트리" });
		expect((existing as HTMLInputElement).checked).toBe(true);
		await waitFor(() =>
			expect(
				screen.getByRole("combobox", { name: "기존 워크트리" }).textContent,
			).toContain(existingWorktreeRef.canonicalPath),
		);
		expect(mocks.listExistingWorktrees).toHaveBeenCalledWith(
			repo.path,
			existingWorktreeRef.canonicalPath,
		);
	});

	it("요청한 exact ref 하나만 검사해 stale 점유의 명시 복구 경로를 연다", async () => {
		mocks.listExistingWorktrees.mockResolvedValueOnce(
			worktreeListing("ambiguous"),
		);
		mocks.inspectExistingWorktree.mockResolvedValueOnce({
			reference: existingWorktreeRef,
			isMain: false,
			ownership: {
				state: "stale_owned",
				claimReceiptId: "sp_stale",
				owners: [],
			},
		});
		renderBody();
		fireEvent.click(await screen.findByRole("radio", { name: "기존 워크트리" }));
		await chooseExistingWorktreePath(existingWorktreeRef.canonicalPath);
		fireEvent.click(screen.getByRole("button", { name: "다시 확인" }));

		await waitFor(() =>
			expect(mocks.inspectExistingWorktree).toHaveBeenCalledWith(
				repo.path,
				existingWorktreeRef,
			),
		);
		expect(
			await screen.findByRole("button", {
				name: "stale 점유 복구 · existing",
			}),
		).toBeTruthy();
	});

	it("종료된 channel의 stale owner를 명시적으로 복구한 뒤 시작을 허용한다", async () => {
		mocks.listExistingWorktrees
			.mockResolvedValueOnce(worktreeListing("ambiguous"))
			.mockResolvedValueOnce(worktreeListing());
		mocks.inspectExistingWorktree.mockResolvedValueOnce({
			reference: existingWorktreeRef,
			isMain: false,
			ownership: {
				state: "stale_owned",
				owners: [
					{
						agentId: "agent-stale",
						provider: "codex",
						channel: "dev-retired",
						runtimeLiveness: "dead",
						paneLiveness: "dead",
					},
				],
			},
		});

		renderBody();
		fireEvent.click(await screen.findByRole("radio", { name: "기존 워크트리" }));
		await chooseExistingWorktreePath(existingWorktreeRef.canonicalPath);
		fireEvent.click(screen.getByRole("button", { name: "다시 확인" }));

		const recover = await screen.findByRole("button", {
			name: "stale 점유 복구 · existing",
		});
		fireEvent.click(recover);

		await waitFor(() =>
			expect(mocks.recoverExistingWorktreeOwnership).toHaveBeenCalledWith(
				repo.path,
				existingWorktreeRef,
				undefined,
			),
		);
		await waitForSubmitEnabled();
	});

	it("keeps the selected existing checkout on the canonical Run path", async () => {
		renderBody();

		const fresh = await screen.findByRole("radio", { name: "새 워크트리" });
		expect((fresh as HTMLInputElement).checked).toBe(true);
		fireEvent.click(screen.getByRole("radio", { name: "기존 워크트리" }));

		await chooseExistingWorktreePath(existingWorktreeRef.canonicalPath);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			projectPath: repo.path,
			worktree: { kind: "existing_checkout", reference: existingWorktreeRef },
		});
		await waitFor(() => expect(mocks.presentManagedRun).toHaveBeenCalledOnce());
		expect(mocks.presentManagedRun).toHaveBeenCalledWith(
			expect.objectContaining({
				projectPath: repo.path,
				worktree: {
					kind: "existing_checkout",
					rootPath: existingWorktreeRef.canonicalPath,
					branch: existingWorktreeRef.branch,
				},
			}),
		);
		expect(mocks.createSaga).not.toHaveBeenCalled();
		expect(addAgent).not.toHaveBeenCalled();
		expect(useStore.getState().agents.find((agent) => agent.id === "agent-run-1")).toMatchObject({
			projectId: repo.id, worktreePath: existingWorktreeRef.canonicalPath, branch: existingWorktreeRef.branch,
		});
	});

	it("allows an explicitly selected worktree that already has a live agent", async () => {
		mocks.listExistingWorktrees.mockResolvedValueOnce({
			repository: { canonicalPath: repo.path, gitCommonDir: `${repo.path}/.git` },
			worktrees: [
				{
					reference: existingWorktreeRef,
					isMain: false,
					ownership: {
						state: "live_owned",
						owners: [
							{
								agentId: "agent-researcher",
								provider: "codex",
								channel: "dev-researcher",
								runtimeLiveness: "live",
								paneLiveness: "live",
							},
						],
					},
				},
			],
			limit: 128,
			truncated: false,
		});
		renderBody();
		fireEvent.click(await screen.findByRole("radio", { name: "기존 워크트리" }));
		await chooseExistingWorktreePath(existingWorktreeRef.canonicalPath);

		await waitForSubmitEnabled();
		fireEvent.click(submitButton());

		await waitFor(() => expect(mocks.presentManagedRun).toHaveBeenCalledOnce());
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			worktree: { kind: "existing_checkout", reference: existingWorktreeRef },
			providerConversationRef: null,
		});
		expect(mocks.createSaga).not.toHaveBeenCalled();
	});

	it("does not run checkout setup over existing work", async () => {
		renderBody();
		fireEvent.click(await screen.findByRole("radio", { name: "기존 워크트리" }));
		await chooseExistingWorktreePath(existingWorktreeRef.canonicalPath);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() => expect(mocks.presentManagedRun).toHaveBeenCalledOnce());
		expect(backendRequestBody("agent_spawn.preview")).not.toHaveProperty("setupCommand");
		expect(mocks.runSpawnSaga).not.toHaveBeenCalled();
		expect(mocks.withDesktopDockview).not.toHaveBeenCalled();
	});

	it("keeps a rejected checkout selection visible without opening a pane", async () => {
		const invoke = invokeMock.getMockImplementation();
		invokeMock.mockImplementation(async (command, args) => {
			if (command === "dure_backend_request" && (args as { operation?: string })?.operation === "agent_spawn.preview") {
				throw new Error("worktree_identity_changed: selected checkout branch or HEAD changed");
			}
			return invoke?.(command, args);
		});
		renderBody();
		fireEvent.click(await screen.findByRole("radio", { name: "기존 워크트리" }));
		await chooseExistingWorktreePath(existingWorktreeRef.canonicalPath);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		expect(
			await screen.findByText(
				/selected checkout branch or HEAD changed/,
			),
		).toBeTruthy();
		expect(mocks.presentManagedRun).not.toHaveBeenCalled();
		expect(mocks.createSaga).not.toHaveBeenCalled();
	});
});

describe("고급 · 워크트리 위치", () => {
	// The selected root must reach the backend, not fall back to .worktrees/.
	it("고른 위치가 실제 워크트리 경로에 반영된다", async () => {
		defaultBackend = createAgentRunBackendFixture({
			projectId: repo.id,
			checkoutRoot: "/canonical/repo/.claude/worktrees/destination-check",
		});
		const onClose = vi.fn();
		renderBody({ onClose });
		fireEvent.change(
			await screen.findByPlaceholderText("이름 · #1234 · 브랜치 · GitHub URL"),
			{ target: { value: "destination-check" } },
		);
		fireEvent.click(await screen.findByRole("button", { name: /고급/ }));
		chooseSelectValue(screen.getByRole("combobox", { name: "워크트리 위치" }), ".claude/worktrees/");
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			worktree: {
				kind: "dedicated",
				branch: "destination-check",
				checkout_path: "/repo/.claude/worktrees/destination-check",
			},
		});
		await waitFor(() => expect(mocks.presentManagedRun).toHaveBeenCalledOnce());
		expect(mocks.presentManagedRun).toHaveBeenCalledWith(
			expect.objectContaining({
				worktree: {
					kind: "dedicated",
					branch: "destination-check",
					directoryName: "destination-check",
					rootPath: "/canonical/repo/.claude/worktrees/destination-check",
				},
			}),
		);
		expect(mocks.createSaga).not.toHaveBeenCalled();
		expect(addAgent).not.toHaveBeenCalled();
		expect(onClose).toHaveBeenCalledOnce();
	});
});

describe("고급 · 자격 증명", () => {
	it("offers the logins registered from the CLI by reading the registry when it opens", async () => {
		renderBody();
		await screen.findByRole("button", { name: /고급/ });
		expect(mocks.registeredAccountSync).toHaveBeenCalledWith();
	});

	it("고른 계정을 재개 가능한 생성 요청에 고정한다", async () => {
		renderBody();
		fireEvent.click(await screen.findByRole("button", { name: /고급/ }));
		const credential = screen.getByRole("combobox", { name: "자격 증명" });
		expect(credential.textContent).toBe(claudePersonal.name);

		chooseSelectValue(credential, claudeWork.id);
		await waitForSubmitEnabled();
		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		const operations = invokeMock.mock.calls.flatMap(([command, arguments_]) =>
			command === "dure_backend_request"
				? [(arguments_ as { operation: string }).operation]
				: [],
		);
		expect(operations).toEqual([
			"provider_recovery.get",
			"provider_credential_profile.register",
			"agent_spawn.preview",
			"agent_spawn.apply",
		]);
		expect(
			backendRequestBody("provider_credential_profile.register"),
		).toEqual({
			schemaVersion: 1,
			providerId: "claude",
			referenceId: claudeWork.id,
			profileDirectoryName: "claude-work",
		});
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			executionProfile: {
				kind: "credential_reference",
				reference_id: claudeWork.id,
				credential_generation: "credential-v1-fixture",
			},
		});
		await waitFor(() =>
			expect(mocks.presentManagedRun).toHaveBeenCalledWith(
				expect.objectContaining({
					executionProfile: expect.objectContaining({
						reference_id: claudeWork.id,
					}),
				}),
			),
		);
		expect(mocks.createSaga).not.toHaveBeenCalled();
	});

	it("기본 계정 선택은 credential override 없이 canonical Run을 사용한다", async () => {
		const backend = createAgentRunBackendFixture({ projectId: repo.id });
		invokeMock.mockImplementation((command, arguments_) =>
			backend.invokeCommand(
				command,
				(arguments_ ?? {}) as Record<string, unknown>,
			),
		);
		renderBody();
		fireEvent.click(await screen.findByRole("button", { name: /고급/ }));
		chooseSelectValue(screen.getByRole("combobox", { name: "자격 증명" }), "");
		fireEvent.click(
			await screen.findByRole("switch", { name: "전용 워크트리에 격리" }),
		);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(backend.operations).toEqual([
				"provider_recovery.get",
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		const previewCall = invokeMock.mock.calls.find(
			([, arguments_]) =>
				(arguments_ as { operation?: string }).operation ===
				"agent_spawn.preview",
		);
		if (!previewCall) throw new Error("Expected an agent_spawn.preview call");
		expect(
			(previewCall[1] as { body: Record<string, unknown> }).body,
		).not.toHaveProperty("credentialId");
		expect(mocks.createSaga).not.toHaveBeenCalled();
	});

	// #2658: the active login's file is there, but its provider refused it.
	it("shows, in every mode, that it skips an account this computer's backend found signed out", async () => {
		// Basic mode with one Claude account shows no Advanced section otherwise.
		useStore.setState((state) => ({
			uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" as const },
			accounts: [claudePersonal, codexWork],
		}));
		const local = invokeMock.getMockImplementation()!;
		invokeMock.mockImplementation(async (command, arguments_) => {
			const request = (arguments_ ?? {}) as {
				operation?: string;
				route?: { profileId?: string };
				body?: Record<string, unknown>;
			};
			if (
				command !== "dure_backend_request" ||
				request.operation !== "provider_recovery.get"
			)
				return local(command, arguments_);
			expect(request.route?.profileId).toBe("local");
			const providerId = request.body?.providerId as string;
			const ids = providerId === "claude" ? [claudePersonal.id] : [];
			return {
				schemaVersion: 1,
				backendId: "dure-local",
				backendGeneration: "generation-1",
				routeAuthority: testDureBackendRouteAuthority("dure-local", "generation-1"),
				result: {
					schemaVersion: 1,
					policy: null,
					profiles: ids.map((referenceId) => ({
						schemaVersion: 1,
						providerId,
						referenceId,
						credentialGeneration: `generation-${referenceId}`,
					})),
					...(request.body?.observeLogins
						? {
								logins: ids.map((referenceId) => ({
									credentialGeneration: `generation-${referenceId}`,
									signedIn: false,
								})),
							}
						: {}),
				},
			};
		});
		renderBody();
		const credential = await screen.findByRole("combobox", { name: "자격 증명" });
		expect(screen.getByRole("button", { name: /고급/ }).getAttribute("aria-expanded")).toBe("true");
		expect(credential.textContent).toBe(t("agents.account.defaultCli"));
		openSelect(credential);
		expect(
			screen.getByRole("option", { name: new RegExp(claudePersonal.name) }).textContent,
		).toContain(t("agents.status.signedOut"));
		fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });
	});

	it("provider를 바꾸면 이전 provider 계정을 남기지 않는다", async () => {
		renderBody();
		fireEvent.click(await screen.findByRole("button", { name: /고급/ }));
		const credential = screen.getByRole("combobox", { name: "자격 증명" });

		chooseSelectValue(screen.getByRole("combobox", { name: "에이전트" }), "codex");

		await waitFor(() =>
			expect(credential.textContent).toBe(codexWork.name),
		);
		openSelect(credential);
		expect(screen.queryByRole("option", { name: claudeWork.name })).toBeNull();
		fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });
	});

	it("동기 생성 경로에도 같은 계정을 전달한다", async () => {
		const onCreated = vi.fn();
		renderBody({ onCreated });
		fireEvent.click(await screen.findByRole("button", { name: /고급/ }));
		chooseSelectValue(screen.getByRole("combobox", { name: "자격 증명" }), claudeWork.id);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() => expect(onCreated).toHaveBeenCalledOnce());
		expect(addAgent).not.toHaveBeenCalled();
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			executionProfile: {
				kind: "credential_reference",
				reference_id: claudeWork.id,
			},
		});
		expect(onCreated).toHaveBeenCalledWith(
			expect.objectContaining({ credentialId: claudeWork.id }),
		);
	});
});

describe("생성 후 setup 실행", () => {
	it("Codex keeps setup off by default so Chat remains eligible", async () => {
		renderBody({ initialProvider: "codex" });
		fireEvent.click(await screen.findByRole("button", { name: /고급/ }));

		expect(
			screen
				.getByRole("switch", { name: "생성 후 setup 실행" })
				.getAttribute("aria-checked"),
		).toBe("false");
	});

	it("켜져 있으면 backend-owned worktree launch에 setup을 포함한다", async () => {
		renderBody();
		fireEvent.click(await screen.findByRole("button", { name: /고급/ }));
		fireEvent.click(screen.getByRole("switch", { name: "생성 후 setup 실행" }));
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			setupCommand: expect.stringMatching(/\.node-version[\s\S]*pnpm install$/),
		});
		expect(mocks.withDesktopDockview).not.toHaveBeenCalled();
		expect(mocks.openCommandTerminalOn).not.toHaveBeenCalled();
	});

	it("structured-capable provider는 setup을 기본으로 끄고 pane을 열지 않는다", async () => {
		renderBody();
		fireEvent.click(await screen.findByRole("button", { name: /고급/ }));
		expect(
			screen
				.getByRole("switch", { name: "생성 후 setup 실행" })
				.getAttribute("aria-checked"),
		).toBe("false");
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(backendRequestBody("agent_spawn.preview")).not.toHaveProperty(
			"setupCommand",
		);
		expect(mocks.withDesktopDockview).not.toHaveBeenCalled();
	});

	/** 워크트리를 끄면 cwd가 사용자의 본 체크아웃이다 — 요청하지도 않은
	 *  install이 거기서 돌면 안 된다(스위치는 접힌 고급 섹션 안에 있다). */
	it("워크트리를 끄면 본 체크아웃에서 setup을 돌리지 않는다", async () => {
		mocks.sagaReceipt.mockResolvedValue(
			sagaReceipt("succeeded", [{ step: "worktree", status: "skipped" }]),
		);
		renderBody();
		const toggle = await screen.findByRole("switch", { name: "전용 워크트리에 격리" });
		fireEvent.click(toggle);
		await waitFor(() => expect(toggle.getAttribute("aria-checked")).toBe("false"));
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			worktree: { kind: "project_root" },
		});
		expect(backendRequestBody("agent_spawn.preview")).not.toHaveProperty(
			"setupCommand",
		);
		expect(mocks.withDesktopDockview).not.toHaveBeenCalled();
	});

	/** 돌릴 것이 없으면 빈 명령으로 터미널만 띄우지 않는다. */
	it("setup 명령을 못 찾으면 pane을 열지 않는다", async () => {
		mocks.listDir.mockResolvedValue([{ name: "README.md", isDir: false }]);
		renderBody();
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(backendRequestBody("agent_spawn.preview")).not.toHaveProperty(
			"setupCommand",
		);
		expect(mocks.withDesktopDockview).not.toHaveBeenCalled();
	});
});

describe("ordinary folder locations", () => {
	it("keeps Home chosen once starting there has registered it", async () => {
		const registeredHome = { ...homeLocation, id: "project-home" };
		useStore.setState({ projects: [repo] });
		renderBody({ defaultProject: homeLocation });
		await waitForSubmitEnabled();
		const control = () => screen.getByRole("combobox", { name: "위치" }) as HTMLButtonElement;
		const location = () => control().textContent;
		chooseSelectValue(control(), "location-home");
		expect(location()).toBe(`${t("agents.location.home")}~`);

		act(() => { useStore.setState({ projects: [repo, registeredHome] }); });
		expect(location()).toBe(`${t("agents.location.home")}~`);
	});

	it("submits Home as the default location when no project is registered", async () => {
		const registeredHome = { ...homeLocation, id: "project-home" };
		const ensureProjectForPath = vi.fn().mockResolvedValue(registeredHome);
		useStore.setState({
			projects: [],
			ensureProjectForPath,
		});

		renderBody({ defaultProject: homeLocation });
		await waitForSubmitEnabled();

		expect(
			screen.getByRole("combobox", {
				name: "위치",
			}).textContent,
		).toBe(`${t("agents.location.home")}~`);
		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(ensureProjectForPath).toHaveBeenCalledWith(homeLocation.path, undefined),
		);
		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			projectPath: registeredHome.path,
			worktree: { kind: "project_root" },
		});
		expect(mocks.createSaga).not.toHaveBeenCalled();
	});
});

describe("selectProjectId", () => {
	/** 호출부가 확보한 프로젝트를 버리면 목록 첫 항목이 계속 선택돼 있어,
	 *  '이 폴더에 에이전트 추가'가 엉뚱한 프로젝트를 만든다. */
	it("호출부가 지정한 프로젝트를 고른다", async () => {
		renderBody({ selection: { projectId: other.id, seq: 1 } });

		await waitFor(() =>
			expect(
				screen.getByRole("combobox", { name: "위치" }).textContent,
			).toBe(`${other.name}${other.path}`),
		);
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			projectPath: other.path,
		});
		expect(mocks.createSaga).not.toHaveBeenCalled();
	});

	it("지정이 없으면 목록의 첫 프로젝트를 쓴다", async () => {
		renderBody();
		await waitForSubmitEnabled();

		fireEvent.click(submitButton());

		await waitFor(() =>
			expect(defaultBackend.operations).toEqual([
				"agent_spawn.preview",
				"agent_spawn.apply",
			]),
		);
		expect(backendRequestBody("agent_spawn.preview")).toMatchObject({
			projectPath: repo.path,
		});
		expect(mocks.createSaga).not.toHaveBeenCalled();
	});

	it("pre-selects the stored default agent in the provider control", () => {
		useStore.setState((state) => ({
			uiPrefs: { ...state.uiPrefs, defaultProvider: "codex" as const },
		}));
		renderBody();
		const control = screen.getByRole("combobox", {
			name: t("common.agent"),
		}) as HTMLButtonElement;
		expect(control.textContent).toBe("Codex");
		useStore.setState((state) => ({
			uiPrefs: { ...state.uiPrefs, defaultProvider: undefined },
		}));
	});
});

it("resolves an explicit Pro-only initial provider before offering a Basic launch", () => {
	useStore.setState({
		uiPrefs: {
			...useStore.getState().uiPrefs,
			interfaceMode: "basic",
			defaultProvider: "codex",
		},
	});
	renderBody({ initialProvider: "gemini" });
	expect(
		screen.getByRole("combobox", { name: t("common.agent") }).textContent,
	).toBe("Codex");
});
