import { describe, expect, it, vi } from "vitest";
import {
	presentEndedManagedRunProjectionInBackground,
	presentManagedRunInBackground,
	projectionInput,
} from "@/lib/cli/managedRunBackgroundPresentation";
import type { DureNativeAgentRunResultV1 } from "@/lib/ipc/dureAgentRun";
import { conversationRegistrationPeers } from "@/lib/sessions/recovery/conversationRegistrationPeers";
import {
	hmuxManagedBinding,
	remoteHmuxManagedBinding,
} from "@/lib/terminal/terminalBinding";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Agent, Project, SshHostConfig } from "@/types";

const localRoute = testDureBackendRouteAuthority("backend-1", "1");
const hostRoute = testDureBackendRouteAuthority("dure-local", "1", "build");

const project: Project = {
	id: "p1",
	name: "P",
	path: "/tmp/p",
	kind: "local",
	isRepo: true,
};

const run: DureNativeAgentRunResultV1 = {
	schemaVersion: 1,
	backend: { id: "backend-1", generation: "1" } as never,
	operationId: "op-1",
	agentId: "agent-1",
	agentName: "fix-x",
	projectId: "p1",
	providerId: "claude",
	executionProfile: { kind: "provider_default" },
	providerConversationRef: null,
	interactionProfile: "native_cli",
	preparedSessionId: "s1",
	sessionId: "s1",
	launchIdempotencyKey: "spawn-runtime:op-1",
	workspaceId: "w1",
	worktree: {
		kind: "dedicated",
		branch: "agent/fix-x",
		directoryName: "fix-x",
	},
	generation: {
		runnerPrincipal: "runner-principal",
		runnerInstance: "runner-instance",
		channelEpoch: "1",
		hostInstanceId: "host-instance",
		terminalEpoch: "terminal-epoch",
	},
	permissionMode: "default",
};

interface FakeState {
	agents: Agent[];
	projects: Project[];
	sshHosts: SshHostConfig[];
	spaces: never[];
	agentActivity: Record<string, string>;
	sessionCwd: Record<string, string>;
	stats: { agentsStarted: number };
}

function makeDeps(initialAgents: Agent[] = []) {
	// A `let` reassigned on every setState — not an object mutated in place —
	// mirrors real Zustand: `useStore.setState(...)` replaces the state
	// object, it does not patch the previous one. That distinction is what
	// makes the "fresh state after ensureProject" test below meaningful: a
	// reference captured before a later setState call stays observably
	// stale, exactly as it would against the real store.
	let state: FakeState = {
		agents: initialAgents,
		projects: [project],
		sshHosts: [],
		spaces: [],
		agentActivity: {},
		sessionCwd: {},
		stats: { agentsStarted: 0 },
	};
	const setState = vi.fn((producer: (s: FakeState) => Partial<FakeState>) => {
		state = { ...state, ...producer(state) };
	});
	return {
		getState: () => state,
		deps: {
			inspectBinding: vi.fn().mockResolvedValue({
				...hmuxManagedBinding(run.sessionId, run.workspaceId),
				createIdempotencyKey: `spawn-runtime:${run.operationId}`,
			}),
			ensureProject: vi.fn().mockResolvedValue(project),
			readState: () => state,
			setState,
		},
	};
}

describe("presentManagedRunInBackground", () => {
	it("projects the agent into the store without any pane step", async () => {
		const { getState, deps } = makeDeps();
		const agent = await presentManagedRunInBackground(
			run,
			{ projectPath: project.path, route: localRoute },
			deps as never,
		);
		expect(agent.id).toBe("agent-1");
		expect(agent.accountId).toBeNull();
		expect(agent.runtimeBinding).not.toHaveProperty("credentialId");
		expect(getState().agents).toHaveLength(1);
		expect(getState().agentActivity["agent-1"]).toBe("connecting");
	});

	it("moves an agent kept by its place into the project it was started in (#3622)", async () => {
		const { getState, deps } = makeDeps();
		const present = (ensured: Project) => {
			deps.ensureProject.mockResolvedValue(ensured);
			return presentManagedRunInBackground(
				run,
				{ projectPath: project.path, route: localRoute },
				deps as never,
			);
		};
		deps.inspectBinding.mockResolvedValue({
			...hmuxManagedBinding(run.sessionId, run.workspaceId, undefined, undefined, run.generation, localRoute.profileId),
			createIdempotencyKey: run.launchIdempotencyKey,
		});
		expect(await present({ ...project, id: run.agentId, name: "" })).toMatchObject({ projectId: run.agentId });
		expect(await present(project)).toMatchObject({ id: run.agentId, projectId: project.id });
		expect(getState().agents).toHaveLength(1);
	});

	it("registers a second Run that reuses a live Agent's name in its own worktree", async () => {
		// A lead dispatched the same brief twice: the backend started both Runs
		// under one name, so the second must still reach dure ls and whoami.
		const first: Agent = {
			id: "agent-first",
			name: run.agentName,
			provider: "claude",
			projectId: project.id,
			worktreePath: "/tmp/p/.worktrees/fix-x",
			branch: "agent/fix-x",
			sessionId: "session-first",
			sessionKind: "pty",
			started: true,
		};
		const { getState, deps } = makeDeps([first]);

		const agent = await presentManagedRunInBackground(
			{
				...run,
				worktree: {
					kind: "dedicated",
					branch: "agent/fix-x-2",
					directoryName: "fix-x-2",
				},
			},
			{ projectPath: project.path, route: localRoute },
			deps as never,
		);

		expect(agent).toMatchObject({
			id: run.agentId,
			name: run.agentName,
			sessionId: run.sessionId,
			worktreePath: "/tmp/p/.worktrees/fix-x-2",
		});
		expect(getState().agents).toEqual([first, agent]);
	});

	it("projects the backend-selected credential into the Agent and native binding", async () => {
		const { getState, deps } = makeDeps();
		const credentialRun: DureNativeAgentRunResultV1 = {
			...run,
			executionProfile: {
				kind: "credential_reference",
				reference_id: "account-work",
				credential_generation: "credential-v2",
			},
		};

		const agent = await presentManagedRunInBackground(
			credentialRun,
			{ projectPath: project.path, route: localRoute },
			deps as never,
		);

		expect(agent).toMatchObject({
			accountId: "account-work",
			credentialId: "account-work",
			runtimeBinding: { credentialId: "account-work" },
		});
		expect(getState().agents[0]).toEqual(agent);
	});

	it("projects an exact resumed native run into the source Agent's workspace", async () => {
		const source: Agent = {
			id: "agent-source",
			name: "source",
			provider: "claude",
			projectId: project.id,
			worktreePath: "/tmp/p/.worktrees/source",
			branch: "agent/source",
			sessionId: "source-session",
			sessionKind: "pty",
			started: true,
		};
		const { getState, deps } = makeDeps([source]);
		deps.inspectBinding.mockResolvedValue({
			...hmuxManagedBinding(run.sessionId, "workspace-source"),
			createIdempotencyKey: `spawn-runtime:${run.operationId}`,
		});
		const agent = await presentManagedRunInBackground(
			{
				...run,
				providerConversationRef: "threads/2026-08-30:turn_1",
				workspaceId: "workspace-source",
				worktree: {
					kind: "existing_workspace",
					sourceAgentId: source.id,
					rootPath: source.worktreePath,
				},
			},
			{ projectPath: project.path, route: localRoute },
			deps as never,
		);

		expect(agent).toMatchObject({
			worktreePath: source.worktreePath,
			branch: source.branch,
			conversationId: "threads/2026-08-30:turn_1",
		});
		expect(getState().agents).toContainEqual(source);
	});

	it("points an exited Agent to the Run that resumed its conversation in the project root", async () => {
		// dure runs resume --conversation started a new Agent on the exited
		// Agent's conversation; its registration names that conversation.
		const exited: Agent = {
			id: "agent-exited",
			name: run.agentName,
			provider: "claude",
			projectId: project.id,
			worktreePath: project.path,
			branch: "main",
			sessionId: "exited-session",
			sessionKind: "pty",
			started: true,
			conversationId: "conversation-1",
			runtimeBinding: {
				...hmuxManagedBinding("exited-session", "w0"),
				backendProfileId: localRoute.profileId,
			},
		};
		const { getState, deps } = makeDeps([exited]);

		const agent = await presentManagedRunInBackground(
			{
				...run,
				providerConversationRef: "conversation-1",
				worktree: { kind: "project_root" },
			},
			{ projectPath: project.path, route: localRoute },
			deps as never,
		);

		expect(agent).toMatchObject({
			name: exited.name,
			worktreePath: project.path,
			conversationId: "conversation-1",
		});
		expect(conversationRegistrationPeers(getState().agents, exited.id)).toEqual(
			[agent],
		);
	});

	it("keeps the resumed workspace snapshot when the source is removed during inspection", async () => {
		const source: Agent = {
			id: "agent-source",
			name: "source",
			provider: "claude",
			projectId: project.id,
			worktreePath: "/tmp/p/.worktrees/source",
			branch: "agent/source",
			sessionId: "source-session",
			sessionKind: "pty",
			started: true,
		};
		const { getState, deps } = makeDeps([source]);
		deps.inspectBinding.mockImplementation(async () => {
			deps.setState(() => ({ agents: [] }));
			return {
				...hmuxManagedBinding(run.sessionId, "workspace-source"),
				createIdempotencyKey: `spawn-runtime:${run.operationId}`,
			};
		});

		const agent = await presentManagedRunInBackground(
			{
				...run,
				workspaceId: "workspace-source",
				worktree: {
					kind: "existing_workspace",
					sourceAgentId: source.id,
					rootPath: source.worktreePath,
				},
			},
			{ projectPath: project.path, route: localRoute },
			deps as never,
		);

		expect(agent).toMatchObject({
			worktreePath: source.worktreePath,
			branch: source.branch,
		});
		expect(getState().agents).toEqual([agent]);
	});

	it("projects a self-contained resumed workspace after the source is already gone", async () => {
		const { getState, deps } = makeDeps();
		const presentationWorktree = {
			kind: "existing_workspace" as const,
			sourceAgentId: "agent-source",
			rootPath: "/tmp/p/.worktrees/source",
			branch: "agent/source",
		};

		const agent = await presentManagedRunInBackground(
			{
				...run,
				workspaceId: "workspace-source",
				worktree: {
					kind: "existing_workspace",
					sourceAgentId: presentationWorktree.sourceAgentId,
					rootPath: presentationWorktree.rootPath,
				},
			},
			{ projectPath: project.path, route: localRoute, presentationWorktree },
			deps as never,
		);

		expect(agent).toMatchObject({
			worktreePath: presentationWorktree.rootPath,
			branch: presentationWorktree.branch,
		});
		expect(getState().agents).toEqual([agent]);
	});

	it("reads fresh state after ensureProject before projecting, not a reference captured before it ran", async () => {
		const { getState, deps } = makeDeps();
		// Stand in for the real ensureProjectForPath, which itself calls the
		// store's setState and so can change state observed elsewhere before
		// it resolves. Bump a field the projection reads straight through
		// `state` (stats.agentsStarted), to a value distinguishable from the
		// initial 0.
		deps.ensureProject.mockImplementation(async () => {
			deps.setState(() => ({ stats: { agentsStarted: 999 } }));
			return project;
		});
		const agent = await presentManagedRunInBackground(
			run,
			{ projectPath: project.path, route: localRoute },
			deps as never,
		);
		// projectManagedRunPresentationAgent's "created" patch spreads the
		// state it was handed and increments agentsStarted by one. An
		// implementation that captured readState() once BEFORE calling
		// ensureProject and reused that stale object for projection would
		// still see 0 here, landing on 1 (0 + 1). Only a readState() call made
		// AFTER ensureProject observes the 999 that ensureProject caused, and
		// lands on 1000 (999 + 1).
		expect(agent.id).toBe("agent-1");
		expect(getState().stats.agentsStarted).toBe(1000);
	});

	it("reuses the exact projection when pane attachment failed and the session has since exited", async () => {
		const binding = {
			...hmuxManagedBinding(
				run.sessionId,
				run.workspaceId,
				undefined,
				undefined,
				run.generation,
				"local",
			),
			createIdempotencyKey: run.launchIdempotencyKey,
		};
		const projected: Agent = {
			id: run.agentId,
			canonicalSpawn: {
				schemaVersion: 1,
				backendProfileId: "local",
				operationId: run.operationId,
			},
			name: run.agentName,
			provider: run.providerId,
			projectId: project.id,
			worktreePath: "/tmp/p/.worktrees/fix-x",
			branch: "agent/fix-x",
			sessionId: run.sessionId,
			sessionKind: "pty",
			runtimeBinding: binding,
			started: true,
		};
		const { deps } = makeDeps([projected]);
		deps.inspectBinding.mockRejectedValue(
			new Error("managed Run session is no longer ready"),
		);

		await expect(
			presentManagedRunInBackground(
				run,
				{ projectPath: project.path, route: localRoute },
				deps as never,
			),
		).resolves.toBe(projected);
		expect(deps.inspectBinding).not.toHaveBeenCalled();
		expect(deps.setState).not.toHaveBeenCalled();
	});

	it("projects a Run of a Host's backend onto that Host, once", async () => {
		const host: SshHostConfig = {
			id: "host-build",
			name: "Build box",
			host: "backend.example.test",
			port: 22,
			user: "dure",
			auth: "auto",
		};
		const remoteProject: Project = {
			...project,
			id: "ssh-project",
			kind: "ssh",
			sshHostId: host.id,
		};
		const { getState, deps } = makeDeps();
		deps.setState(() => ({ sshHosts: [host] }));
		deps.ensureProject.mockResolvedValue(remoteProject);
		const binding = remoteHmuxManagedBinding(
			run.sessionId,
			run.workspaceId,
			host.id,
			"bridge_agent-1",
			run.launchIdempotencyKey,
			run.generation,
			undefined,
			undefined,
			"build",
		);
		deps.inspectBinding.mockResolvedValue(binding);
		const target = { projectPath: remoteProject.path, route: hostRoute };

		const agent = await presentManagedRunInBackground(run, target, deps as never);

		expect(deps.ensureProject).toHaveBeenCalledWith("/tmp/p", host.id);
		expect(deps.inspectBinding).toHaveBeenCalledWith(
			expect.objectContaining({
				...hostRoute.target,
				backendProfileId: "build",
			}),
			expect.anything(),
		);
		expect(agent).toMatchObject({
			projectId: "ssh-project",
			sessionKind: "ssh",
			runtimeBinding: { source: "ssh", hostId: host.id },
			canonicalSpawn: { backendProfileId: "build" },
		});

		// A second presentation of the same Run finds it without asking the Host.
		deps.inspectBinding.mockRejectedValue(new Error("the Host is gone"));
		await expect(
			presentManagedRunInBackground(run, target, deps as never),
		).resolves.toBe(agent);
		expect(getState().agents).toEqual([agent]);
	});
});

describe("presentEndedManagedRunProjectionInBackground", () => {
	it("projects a stopped local Run as exited without inspecting Hmux or incrementing agentsStarted", async () => {
		const { getState, deps } = makeDeps();
		const stoppedRun: DureNativeAgentRunResultV1 = {
			...run,
			providerConversationRef: "conversation-stopped-1",
			executionProfile: {
				kind: "credential_reference",
				reference_id: "account-work",
				credential_generation: "credential-v2",
			},
		};
		const request = {
			...projectionInput(stoppedRun, project.path, localRoute),
			parent: { agentId: "agent-lead" },
			startedAtMs: 1_797_000_000_000,
		};
		const agent = await presentEndedManagedRunProjectionInBackground(
			request,
			deps as never,
		);

		expect(deps.inspectBinding).not.toHaveBeenCalled();
		expect(agent).toMatchObject({
			id: run.agentId,
			name: run.agentName,
			provider: "claude",
			projectId: project.id,
			worktreePath: "/tmp/p/.worktrees/fix-x",
			branch: "agent/fix-x",
			conversationId: "conversation-stopped-1",
			accountId: "account-work",
			credentialId: "account-work",
			runParent: { agentId: "agent-lead" },
			startedAtMs: 1_797_000_000_000,
			runtimeBinding: {
				runtime: "hmux_managed_v1",
				source: "local",
				hostId: "local",
				sessionId: run.sessionId,
				workspaceId: run.workspaceId,
				createIdempotencyKey: run.launchIdempotencyKey,
				stopFence: run.generation,
				backendProfileId: "local",
				credentialId: "account-work",
			},
		});
		expect(getState().agentActivity[run.agentId]).toBe("exited");
		expect(getState().stats.agentsStarted).toBe(0);
	});

	it("projects a stopped SSH Run with a valid remote managed binding without inspecting the remote Host", async () => {
		const host: SshHostConfig = {
			id: "host-build",
			name: "Build box",
			host: "backend.example.test",
			port: 22,
			user: "dure",
			auth: "auto",
		};
		const remoteProject: Project = {
			...project,
			id: "ssh-project",
			kind: "ssh",
			sshHostId: host.id,
		};
		const { getState, deps } = makeDeps();
		deps.setState(() => ({ sshHosts: [host] }));
		deps.ensureProject.mockResolvedValue(remoteProject);

		const agent = await presentEndedManagedRunProjectionInBackground(
			projectionInput(run, remoteProject.path, hostRoute),
			deps as never,
		);

		expect(deps.inspectBinding).not.toHaveBeenCalled();
		expect(agent).toMatchObject({
			projectId: "ssh-project",
			sessionKind: "ssh",
			runtimeBinding: {
				runtime: "hmux_managed_v1",
				source: "ssh",
				hostId: host.id,
				sessionId: run.sessionId,
				workspaceId: run.workspaceId,
				createIdempotencyKey: run.launchIdempotencyKey,
				stopFence: run.generation,
				backendProfileId: "build",
			},
		});
		expect(getState().agentActivity[run.agentId]).toBe("exited");
		expect(getState().stats.agentsStarted).toBe(0);
	});
});
