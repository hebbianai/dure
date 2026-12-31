import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	profiles: vi.fn(),
	listBranches: vi.fn(),
	run: vi.fn(),
	present: vi.fn(),
	gitExecLocal: vi.fn(),
	copyClaudeSession: vi.fn(),
	copyClaudeSessionCommand: vi.fn(),
	listConversations: vi.fn(),
	provisionAgentWorktree: vi.fn(),
	requireProjectProvider: vi.fn(),
	preflightRemoteAccountLaunch: vi.fn(),
	sshExecOnce: vi.fn(),
	startManagedAgentFirstSession: vi.fn(),
}));

vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<object>()),
	listDureBackendProfilesIfAny: mocks.profiles,
}));
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<object>()),
	resolveSelectedDureBackendRouteAuthority: async () => ({
		profileId: "local",
		target: { source: "local" },
		backend: { id: "local", generation: "one" },
	}),
}));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", async (original) => ({
	...(await original<object>()),
	registerDureProviderCredentialProfile: async ({
		referenceId,
	}: {
		referenceId: string;
	}) => ({
		kind: "credential_reference",
		reference_id: referenceId,
		credential_generation: "generation",
	}),
}));
vi.mock("@/lib/ipc/dureAgentRun", async (original) => ({
	...(await original<object>()),
	createDureAgentRunTransport: () => ({ run: mocks.run }),
}));
vi.mock("@/lib/cli/managedRunBackgroundPresentation", () => ({
	presentManagedRunInBackground: mocks.present,
}));

vi.mock("@/lib/sessions/launch/managedAgentFirstStart", () => ({
	startManagedAgentFirstSession: mocks.startManagedAgentFirstSession,
}));

vi.mock("@/lib/ipc", () => ({
	listBranches: mocks.listBranches,
	scanWorktrees: async () => [],
	gitExecLocal: mocks.gitExecLocal,
	copyClaudeSession: mocks.copyClaudeSession,
	copyClaudeSessionCommand: mocks.copyClaudeSessionCommand,
	hostToOpts: vi.fn(),
	listConversations: mocks.listConversations,
	sshExecOnce: mocks.sshExecOnce,
	sshListConversations: vi.fn(),
}));

vi.mock("@/lib/agents/agentWorktreeProvision", () => ({
	provisionAgentWorktree: mocks.provisionAgentWorktree,
}));

vi.mock("@/lib/agents/providerPreflight", () => ({
	requireProjectProvider: mocks.requireProjectProvider,
}));

vi.mock("@/lib/agents/remoteAccountOverlay", () => ({
	preflightRemoteAccountLaunch: mocks.preflightRemoteAccountLaunch,
}));

import { forkAgent } from "@/lib/agents/fork";
import { DURABLE_APP_STORE_NAME, durableAppStorage, useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { AccountProfile, Agent } from "@/types";

const crispy: AccountProfile = {
	id: "acc-crispy",
	provider: "codex",
	name: "crispy",
	dir: "/Users/test/.dure/accounts/codex-crispy",
};

const source: Agent = agentFixture({
	id: "agent-source",
	name: "codex-source",
	worktreePath: "/repo/.worktrees/source",
	branch: "agent/source",
	sessionId: "agent-source",
	runtimeBinding: managedBindingFixture({
		sessionId: "agent-source",
		workspaceId: "project-1",
		createIdempotencyKey: undefined,
		credentialId: crispy.id,
	}),
	accountId: crispy.id,
	credentialId: crispy.id,
	conversationId: "conversation-source",
});

const capability = "agent_spawn.conversation_fork.v1";
function localBackend(supportsFork: boolean) {
	mocks.profiles.mockResolvedValue([
		{
			id: "local",
			kind: "local",
			protocolSupported: true,
			missingCapabilities: supportsFork ? [] : [capability],
		},
	]);
}

beforeEach(() => {
	mocks.profiles.mockReset();
	mocks.listBranches.mockReset().mockResolvedValue([]);
	localBackend(false);
	mocks.gitExecLocal
		.mockReset()
		.mockResolvedValue({ code: 0, stdout: "a".repeat(40) });
	mocks.run.mockReset().mockImplementation(async (request) => ({
		agentId: "from-run",
		agentName: request.agentName,
		providerId: request.providerId,
		worktree: { ...request.worktree, directoryName: request.agentName },
		interactionProfile: "native_cli",
	}));
	mocks.present.mockReset().mockImplementation(async (run) => {
		const agent = agentFixture({
			id: run.agentId,
			name: run.agentName,
			provider: run.providerId,
			branch: run.worktree.branch,
			worktreePath: `/repo/.worktrees/${run.agentName}`,
			started: true,
		});
		useStore.setState((state) => ({ agents: [...state.agents, agent] }));
		return agent;
	});
	mocks.copyClaudeSession.mockReset().mockResolvedValue(undefined);
	mocks.copyClaudeSessionCommand
		.mockReset()
		.mockResolvedValue("copy claude session");
	mocks.provisionAgentWorktree
		.mockReset()
		.mockImplementation(async ({ project, name }) => ({
			path: `${project.path}/.worktrees/${name}`,
			branch: `agent/${name}`,
		}));
	mocks.listConversations.mockReset().mockResolvedValue([
		{
			id: "conversation-exact",
			provider: "codex",
			title: "exact",
			updatedAt: 1,
		},
	]);
	mocks.requireProjectProvider.mockReset().mockResolvedValue(undefined);
	mocks.preflightRemoteAccountLaunch.mockReset().mockResolvedValue({
		version: "codex-cli 1.0.0",
		overlay: {
			remoteDirectory: ".dure/accounts/codex-crispy",
			credentialPresent: true,
		},
	});
	mocks.startManagedAgentFirstSession.mockReset().mockResolvedValue(true);
	mocks.sshExecOnce.mockReset().mockResolvedValue({
		code: 0,
		stdout: "",
		stderr: "",
	});
	useStore.setState({
		projects: [
			{
				id: "project-1",
				name: "repo",
				path: "/repo",
				kind: "local",
				isRepo: true,
			},
		],
		agents: [source],
		accounts: [crispy],
		activeAccounts: { codex: crispy.id },
		skipPermissions: {},
	});
});

describe("local fork Run", () => {
	it.each(["claude", "codex", "grok", "pi"] as const)(
		"starts %s with the exact history in a new checkout",
		async (provider) => {
			localBackend(true);
			const login = provider === "codex" ? crispy.id : undefined;
			const agent = {
				...source,
				provider,
				credentialId: login,
				accountId: login,
				conversationId: "019a4c2e-7d3b-7f00-9c11-abcdef123456",
				runtimeBinding: managedBindingFixture({ credentialId: login }),
				model: "source-model",
				effort: "high",
			};
			useStore.setState({
				agents: [agent, agentFixture({ name: "codex-source-fork" })],
			});
			const forked = await forkAgent(source.id, provider);
			expect(mocks.gitExecLocal).toHaveBeenCalledWith("/repo", [
				"rev-parse",
				"--verify",
				"agent/source^{commit}",
			]);
			expect(mocks.run).toHaveBeenCalledExactlyOnceWith(
				{
					projectPath: "/repo",
					providerId: provider,
					agentName: "codex-source-fork-2",
					worktree: {
						kind: "dedicated",
						branch: "agent/codex-source-fork-2",
						baseCommitSha: "a".repeat(40),
					},
					providerConversationFork: {
						sourceConversationRef: agent.conversationId,
					},
					executionProfile: login
						? {
								kind: "credential_reference",
								reference_id: login,
								credential_generation: "generation",
							}
						: { kind: "provider_default" },
					interactionPreference: "native_cli",
					idempotencyKey: expect.any(String),
				},
				expect.objectContaining({ profileId: "local" }),
			);
			expect(forked).toBe(
				useStore.getState().agents.find((a) => a.id === "from-run"),
			);
			expect(forked.worktreePath).toBe("/repo/.worktrees/codex-source-fork-2");
			expect(mocks.listConversations).not.toHaveBeenCalled();
			expect(mocks.copyClaudeSession).not.toHaveBeenCalled();
			expect(mocks.provisionAgentWorktree).not.toHaveBeenCalled();
			expect(mocks.startManagedAgentFirstSession).not.toHaveBeenCalled();
		},
	);

	it("uses a legacy source's history without a backend source Agent, and HEAD when detached", async () => {
		localBackend(true);
		useStore.setState({
			agents: [{ ...source, branch: "(detached)", runtimeBinding: undefined }],
		});
		await forkAgent(source.id, "codex");
		expect(mocks.gitExecLocal).toHaveBeenCalledWith("/repo", [
			"rev-parse",
			"--verify",
			"HEAD^{commit}",
		]);
		expect(mocks.run.mock.calls[0][0].providerConversationFork).toEqual({
			sourceConversationRef: "conversation-exact",
		});
	});

	it("starts a different provider fresh without needing fork support", async () => {
		await forkAgent(source.id, "claude");
		expect(mocks.run.mock.calls[0][0]).toMatchObject({
			providerId: "claude",
			executionProfile: { kind: "provider_default" },
		});
		expect(mocks.run.mock.calls[0][0]).not.toHaveProperty(
			"providerConversationFork",
		);
		expect(mocks.profiles).not.toHaveBeenCalled();
	});

	it.each(["gemini", "opencode"] as const)(
		"starts %s fresh on a backend without the capability",
		async (provider) => {
			useStore.setState({
				agents: [
					{
						...source,
						provider,
						accountId: undefined,
						credentialId: undefined,
						runtimeBinding: undefined,
					},
				],
			});
			const forked = await forkAgent(source.id, provider);
			expect(forked.id).toBe("from-run");
			expect(mocks.run.mock.calls[0][0]).not.toHaveProperty(
				"providerConversationFork",
			);
			expect(mocks.profiles).not.toHaveBeenCalled();
		},
	);

	it("preserves a terminal environment through the desktop launch", async () => {
		localBackend(true);
		useStore.setState({
			agents: [{ ...source, terminalEnv: { TERM: "yes" } }],
		});
		expect((await forkAgent(source.id, "codex")).terminalEnv).toEqual({
			TERM: "yes",
		});
		expect(mocks.run).not.toHaveBeenCalled();
	});

	it("skips the name of a removed fork whose branch is still there", async () => {
		localBackend(true);
		mocks.listBranches.mockResolvedValue([
			{ name: "agent/codex-source-fork", isRemote: false, isCurrent: false },
		]);
		await forkAgent(source.id, "codex");
		expect(mocks.run.mock.calls[0][0]).toMatchObject({
			agentName: "codex-source-fork-2",
			worktree: { branch: "agent/codex-source-fork-2" },
		});
	});

	it("surfaces a failed Run without starting a second fork", async () => {
		localBackend(true);
		const failure = Object.assign(new Error("provider missing"), {
			details: { retry: "same_intent", operationId: "op" },
		});
		mocks.run.mockRejectedValue(failure);
		await expect(forkAgent(source.id, "codex")).rejects.toBe(failure);
		expect(mocks.provisionAgentWorktree).not.toHaveBeenCalled();
		expect(mocks.run).toHaveBeenCalledOnce();
	});
});

describe("managed agent fork", () => {
	it("does not publish or acknowledge a fork before the shared durable writer commits", async () => {
		await durableAppStorage.flush();
		let release = () => {};
		let entered = () => {};
		const held = new Promise<void>((resolve) => {
			release = resolve;
		});
		const observed = new Promise<void>((resolve) => {
			entered = resolve;
		});
		const request = navigator.locks.request.bind(navigator.locks);
		const lock = vi
			.spyOn(navigator.locks, "request")
			.mockImplementation((...args: Parameters<typeof request>) => {
				entered();
				return held.then(() => request(...args));
			});
		let acknowledged = false;
		const pending = forkAgent(source.id, "codex").then((value) => {
			acknowledged = true;
			return value;
		});
		try {
			await observed;
			expect(acknowledged).toBe(false);
			expect(useStore.getState().agents.map((agent) => agent.id)).toEqual([
				source.id,
			]);
			expect(
				JSON.parse(localStorage.getItem(DURABLE_APP_STORE_NAME)!).state.agents,
			).toHaveLength(1);
		} finally {
			release();
			lock.mockRestore();
			await pending;
		}
		const fork = await pending;
		expect(
			await durableAppStorage.read(DURABLE_APP_STORE_NAME, (current) =>
				current?.state.agents.map((agent) => agent.id),
			),
		).toEqual([source.id, fork.id]);
	});

	it.each([
		{ label: "its branch", branch: "agent/source", baseRef: "agent/source" },
		{ label: "HEAD when detached", branch: "(detached)", baseRef: undefined },
	])("starts the fork's agent/<name> worktree from $label", async ({ branch, baseRef }) => {
		useStore.setState({ agents: [{ ...source, branch }] });

		const fork = await forkAgent(source.id, "codex");

		expect(mocks.provisionAgentWorktree).toHaveBeenCalledWith({
			project: expect.objectContaining({ id: "project-1", path: "/repo" }),
			name: "codex-source-fork",
			useWorktree: true,
			baseRef,
			sshHosts: useStore.getState().sshHosts,
		});
		expect(fork).toMatchObject({
			worktreePath: "/repo/.worktrees/codex-source-fork",
			branch: "agent/codex-source-fork",
		});
	});

	it("forks Codex history while leaving the generated child identity unseeded", async () => {
		const fork = await forkAgent(source.id, "codex");

		expect(fork).toMatchObject({
			provider: "codex",
			credentialId: crispy.id,
			accountId: crispy.id,
			started: true,
			pendingCmd:
				"codex -c check_for_update_on_startup=false -C . fork conversation-source",
			runtimeBinding: {
				runtime: "hmux_managed_v1",
				credentialId: crispy.id,
			},
		});
		expect(mocks.listConversations).not.toHaveBeenCalled();
		expect(fork.conversationId).toBeUndefined();
	});

	it("forks the backend-projected Structured conversation without rescanning sibling history", async () => {
		useStore.setState({
			agents: [
				{
					...source,
					runtimeBinding: undefined,
					conversationId: "conversation-structured-source",
					interactionProfile: {
						schemaVersion: 1,
						kind: "structured_protocol",
						backendProfileId: "local",
						interactionSessionId: "interaction-source",
					},
				},
			],
		});
		mocks.listConversations.mockResolvedValueOnce([
			{
				id: "conversation-newer-sibling",
				provider: "codex",
				title: "newer sibling",
				updatedAt: 2,
			},
		]);

		const fork = await forkAgent(source.id, "codex");

		expect(mocks.listConversations).not.toHaveBeenCalled();
		expect(fork.pendingCmd).toBe(
			"codex -c check_for_update_on_startup=false -C . fork conversation-structured-source",
		);
	});

	it("does not inherit stale credential fields over a committed provider default", async () => {
		useStore.setState({
			agents: [
				{
					...source,
					executionProfile: { kind: "provider_default" },
					runtimeBinding: managedBindingFixture({ credentialId: crispy.id }),
					accountId: crispy.id,
					credentialId: crispy.id,
				},
			],
		});

		const fork = await forkAgent(source.id, "codex");

		expect(fork.accountId).toBeNull();
		expect(fork.credentialId).toBeUndefined();
		expect(
			fork.runtimeBinding?.runtime === "hmux_managed_v1"
				? fork.runtimeBinding.credentialId
				: undefined,
		).toBeUndefined();
	});

	it("starts the fork's session once it is registered, and returns the started Agent", async () => {
		let atStart: Agent | undefined;
		mocks.startManagedAgentFirstSession.mockImplementation(
			async (agentId: string) => {
				atStart = useStore
					.getState()
					.agents.find((agent) => agent.id === agentId);
				useStore.setState((state) => ({
					agents: state.agents.map((agent) =>
						agent.id === agentId ? { ...agent, pendingCmd: undefined } : agent,
					),
				}));
				return true;
			},
		);

		const fork = await forkAgent(source.id, "codex");

		expect(mocks.startManagedAgentFirstSession).toHaveBeenCalledExactlyOnceWith(
			fork.id,
		);
		expect(atStart?.pendingCmd).toContain("fork conversation-source");
		expect(fork.pendingCmd).toBeUndefined();
	});

	it("keeps a fork whose session could not start, with its first command, for its pane to start", async () => {
		mocks.startManagedAgentFirstSession.mockRejectedValue(
			new Error("codex is not installed"),
		);

		const fork = await forkAgent(source.id, "codex");

		expect(useStore.getState().agents).toContainEqual(fork);
		expect(fork.pendingCmd).toContain("fork conversation-source");
	});

	it("forks an Agent whose login goes by its folder's name, and the fork keeps that name", async () => {
		const login = "codex-crispy";
		useStore.setState({
			agents: [
				{
					...source,
					runtimeBinding: managedBindingFixture({ credentialId: login }),
					accountId: login,
					credentialId: login,
				},
			],
		});

		const fork = await forkAgent(source.id, "codex");

		expect(fork.credentialId).toBe(login);
		expect(fork.runtimeBinding).toMatchObject({ credentialId: login });
	});

	it("inherits the committed credential instead of a stale account projection", async () => {
		const committed: AccountProfile = {
			id: "acc-committed",
			provider: "codex",
			name: "committed",
			dir: "/Users/test/.dure/accounts/codex-committed",
		};
		useStore.setState({
			agents: [
				{
					...source,
					executionProfile: {
						kind: "credential_reference",
						reference_id: committed.id,
						credential_generation: "generation-committed",
					},
					runtimeBinding: managedBindingFixture({ credentialId: crispy.id }),
					accountId: crispy.id,
					credentialId: crispy.id,
				},
			],
			accounts: [crispy, committed],
		});

		const fork = await forkAgent(source.id, "codex");

		expect(fork.accountId).toBe(committed.id);
		expect(fork.credentialId).toBe(committed.id);
		expect(
			fork.runtimeBinding?.runtime === "hmux_managed_v1"
				? fork.runtimeBinding.credentialId
				: undefined,
		).toBe(committed.id);
	});

	it("reads a pre-profile source history from its persisted credential root", async () => {
		useStore.setState({
			agents: [
				{
					...source,
					runtimeBinding: undefined,
					conversationId: undefined,
					executionProfile: undefined,
				},
			],
		});

		await forkAgent(source.id, "codex");

		expect(mocks.listConversations).toHaveBeenCalledWith(
			source.worktreePath,
			"codex",
			{ referenceId: crispy.id, directory: crispy.dir },
		);
	});

	it("forks Claude history without persisting the source identity as the child", async () => {
		useStore.setState({
			agents: [
				{
					...source,
					provider: "claude",
					accountId: undefined,
					credentialId: undefined,
					runtimeBinding: managedBindingFixture({ credentialId: undefined }),
				},
			],
			accounts: [],
			activeAccounts: {},
		});

		const fork = await forkAgent(source.id, "claude");

		expect(mocks.copyClaudeSession).toHaveBeenCalledWith(
			source.worktreePath,
			"/repo/.worktrees/codex-source-fork",
			"conversation-source",
		);
		expect(fork).toMatchObject({
			provider: "claude",
			started: true,
			pendingCmd: "claude --resume conversation-source --fork-session",
		});
		expect(fork.conversationId).toBeUndefined();
	});

	it("refuses an unresolved managed source before creating a worktree", async () => {
		useStore.setState({
			agents: [
				{
					...source,
					conversationId: undefined,
					conversationIdentity: {
						state: "pending",
						code: "conversation_identity_required",
						detail: "provider rollout has not been observed",
					},
				},
			],
		});

		await expect(forkAgent(source.id, "codex")).rejects.toThrow(
			"fork_source_conversation_identity_required",
		);
		expect(mocks.provisionAgentWorktree).not.toHaveBeenCalled();
		expect(mocks.listConversations).not.toHaveBeenCalled();
	});

	it.each(["gemini", "opencode"] as const)(
		"starts %s fresh because exact resume is not a reviewed cross-worktree fork",
		async (provider) => {
			useStore.setState({
				agents: [
					{
						...source,
						provider,
						terminalEnv: { TERM: "value" },
						accountId: undefined,
						credentialId: undefined,
						runtimeBinding: managedBindingFixture({ credentialId: undefined }),
					},
				],
				accounts: [],
				activeAccounts: {},
			});

			const fork = await forkAgent(source.id, provider);

			expect(mocks.listConversations).not.toHaveBeenCalled();
			expect(fork).toMatchObject({
				provider,
				started: false,
			});
			expect(fork.pendingCmd).toBeUndefined();
			expect(fork.conversationId).toBeUndefined();
		},
	);

	it.each([
		[
			"pi",
			(id: string): string =>
				`pi --fork conversation-source --session-id ${id}`,
		],
		[
			"grok",
			(id: string): string =>
				`grok --resume conversation-source --fork-session --session-id ${id}`,
		],
	] as const)(
		"uses %s's native fork without copying Claude records",
		async (provider, pendingCmd) => {
			useStore.setState({
				agents: [
					{
						...source,
						provider,
						accountId: undefined,
						credentialId: undefined,
						runtimeBinding: managedBindingFixture({ credentialId: undefined }),
					},
				],
				accounts: [],
				activeAccounts: {},
			});

			const fork = await forkAgent(source.id, provider);

			expect(fork.conversationId).toMatch(
				/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i,
			);
			expect(fork).toMatchObject({
				provider,
				started: true,
				pendingCmd: pendingCmd(fork.conversationId!),
			});
			expect(mocks.copyClaudeSession).not.toHaveBeenCalled();
			expect(mocks.copyClaudeSessionCommand).not.toHaveBeenCalled();
		},
	);

	it("never forks a Host backend's login as this computer's account of the same folder name", async () => {
		useStore.setState({
			projects: [
				{
					id: "project-1",
					name: "repo",
					path: "/srv/repo",
					kind: "ssh",
					sshHostId: "host-1",
					isRepo: true,
				},
			],
			sshHosts: [
				{
					id: "host-1",
					name: "remote",
					host: "example.test",
					port: 22,
					user: "tester",
					auth: "auto",
				},
			],
			agents: [
				{
					...source,
					sessionKind: "ssh",
					accountId: "codex-crispy",
					credentialId: "codex-crispy",
					runtimeBinding: {
						...managedBindingFixture({ credentialId: "codex-crispy" }),
						source: "ssh",
						hostId: "host-1",
						backendProfileId: "remote-box",
					} as Agent["runtimeBinding"],
				},
			],
		});

		await expect(forkAgent(source.id, "codex")).rejects.toThrow(
			"credential reference is unavailable: codex-crispy",
		);
		expect(mocks.preflightRemoteAccountLaunch).not.toHaveBeenCalled();
		expect(mocks.provisionAgentWorktree).not.toHaveBeenCalled();
	});

	it("fails a remote overlay preflight before creating a remote worktree", async () => {
		useStore.setState({
			projects: [
				{
					id: "project-1",
					name: "repo",
					path: "/srv/repo",
					kind: "ssh",
					sshHostId: "host-1",
					isRepo: true,
				},
			],
			sshHosts: [
				{
					id: "host-1",
					name: "remote",
					host: "example.test",
					port: 22,
					user: "tester",
					auth: "auto",
				},
			],
			agents: [
				{
					...source,
					worktreePath: "/srv/repo/.worktrees/source",
					sessionKind: "ssh",
					runtimeBinding: {
						schemaVersion: 1,
						runtime: "legacy_ssh_session_v1",
						source: "ssh",
						hostId: "host-1",
						sessionId: source.sessionId,
					} as unknown as Agent["runtimeBinding"],
				},
			],
		});

		mocks.preflightRemoteAccountLaunch.mockRejectedValue(
			new Error("remote credential unavailable"),
		);

		await expect(forkAgent(source.id, "codex")).rejects.toThrow(
			"remote credential unavailable",
		);
		expect(mocks.provisionAgentWorktree).not.toHaveBeenCalled();
	});

	it("forks an SSH-project agent onto the remote managed runtime", async () => {
		useStore.setState({
			projects: [
				{
					id: "project-1",
					name: "repo",
					path: "/srv/repo",
					kind: "ssh",
					sshHostId: "host-1",
					isRepo: true,
				},
			],
			sshHosts: [
				{
					id: "host-1",
					name: "remote",
					host: "example.test",
					port: 22,
					user: "tester",
					auth: "auto",
				},
			],
			agents: [
				{
					...source,
					worktreePath: "/srv/repo/.worktrees/source",
					sessionKind: "ssh",
					runtimeBinding: {
						schemaVersion: 1,
						runtime: "hmux_managed_v1",
						source: "ssh",
						hostId: "host-1",
						sessionId: source.sessionId,
						workspaceId: "project-1",
						createIdempotencyKey: "create-source",
						commandBridgeNonce: "bridge-source",
					},
				},
			],
		});

		const fork = await forkAgent(source.id, "codex");

		expect(mocks.provisionAgentWorktree).toHaveBeenCalledWith(
			expect.objectContaining({
				project: expect.objectContaining({ kind: "ssh", path: "/srv/repo" }),
				sshHosts: [expect.objectContaining({ id: "host-1" })],
			}),
		);
		expect(fork.worktreePath).toBe("/srv/repo/.worktrees/codex-source-fork");
		expect(fork.runtimeBinding).toMatchObject({
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: "host-1",
			workspaceId: "project-1",
			createIdempotencyKey: fork.id,
			commandBridgeNonce: `bridge_${fork.id}`,
		});
		expect(fork.pendingCmd).toContain("fork");
		expect(fork.forkedFromConversationId).toBe("conversation-source");
	});
});
