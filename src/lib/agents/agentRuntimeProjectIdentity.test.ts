import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	inspect: vi.fn(),
	transition: vi.fn(),
	register: vi.fn(),
}));

vi.mock("@/lib/ipc/dureAgentRuntime", async (original) => ({
	...(await original<object>()),
	createDureAgentRuntimeClient: () => ({
		inspect: mocks.inspect,
		inspectExact: mocks.inspect,
		transition: mocks.transition,
	}),
}));
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<object>()),
	assertDureBackendRouteAuthority: async () => undefined,
}));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", () => ({
	registerDureProviderCredentialProfile: mocks.register,
}));
vi.mock("@/lib/sessions/managed/managedAgentRehostConvergence", () => ({
	convergeManagedAgentRehost: async () => null,
}));

import { agentChatDraftKey } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import { requestAgentCredentialTransition } from "@/lib/agents/agentCredentialTransition";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { mergeRecoveryWaits } from "@/lib/agents/agentRecoveryWaitRuntime";
import { reconciledAgentBackendProfile } from "@/lib/agents/agentRuntimeProjectionReconciliationRuntime";
import {
	projectRuntimeTransition,
	resolveAgentRuntimeProjectionProject,
} from "@/lib/agents/agentRuntimeProfileSwitch";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import { transitionAgentRuntime } from "@/lib/agents/agentRuntimeTransitionAction";
import { useStore } from "@/store";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const project = {
	id: "ide-project",
	name: "Repo",
	path: "/repo",
	kind: "local" as const,
	isRepo: true,
};
const agent = agentFixture({
	projectId: project.id,
	runtimeBinding: managedBindingFixture({
		backendProfileId: "local",
		stopFence: stopFenceFixture(),
	}),
	executionProfile: { kind: "provider_default" },
	conversationId: "conversation-1",
});
const projectionContext = {
	schemaVersion: 1 as const,
	identity: { kind: "registered" as const },
	agent: {
		agentId: agent.id,
		providerId: agent.provider,
		workspaceId: "workspace-1",
	},
	workspace: {
		workspaceId: "workspace-1",
		projectId: "backend-project",
		rootPath: agent.worktreePath,
	},
	project: { projectId: "backend-project", rootPath: project.path },
};
const source = {
	state: "stable" as const,
	agentId: agent.id,
	providerId: agent.provider,
	interactionProfile: "native_cli" as const,
	backend: { id: "dure-local", generation: "generation-1" },
	backendProfileId: "local",
	routeAuthority: testDureBackendRouteAuthority("dure-local", "generation-1"),
	selectionRevision: 12,
	executionProfile: { kind: "provider_default" as const },
	launchSelection: {
		model: null,
		effort: null,
		permissionMode: "default" as const,
	},
	providerConversationRef: "conversation-1",
	sessionId: "session-1",
	workspaceId: "workspace-1",
	launchIdempotencyKey: "create-1",
	stopFence: stopFenceFixture(),
	projectionContext,
};
const targetProfile = {
	kind: "credential_reference" as const,
	reference_id: "account-b",
	credential_generation: "credential-b-1",
};
const target = {
	...source,
	selectionRevision: 13,
	sessionId: "session-2",
	launchIdempotencyKey: "create-2",
	stopFence: stopFenceFixture({
		terminalEpoch: "terminal-2",
		hostInstanceId: "host-2",
	}),
	executionProfile: targetProfile,
};

beforeEach(() => {
	vi.resetAllMocks();
	useStore.setState({
		agents: [agent],
		projects: [project],
		accounts: [
			{
				id: "account-b",
				provider: "codex",
				name: "B",
				dir: "/profiles/codex-b",
			},
		],
		sshHosts: [],
		agentRuntimeLaunchPresentation: {},
	});
	mocks.inspect.mockResolvedValue(source);
	mocks.transition.mockResolvedValue(target);
	mocks.register.mockResolvedValue(targetProfile);
});

const switchAccount = () =>
	requestAgentCredentialTransition({
		agentId: agent.id,
		targetCredentialId: "account-b",
		sourcePanelId: `agent:${agent.id}`,
	});

describe("runtime actions with separate IDE and backend project identities", () => {
	it.each([
		["codex", "bootstrap-workspace", agent.worktreePath],
		["codex", "workspace-1", agent.worktreePath],
		["claude", "bootstrap-workspace", agent.worktreePath],
		["claude", "workspace-1", agent.worktreePath],
		["codex", "bootstrap-workspace", "/repo/.worktrees/first-adopted-agent"],
		["codex", "workspace-1", "/repo/.worktrees/first-adopted-agent"],
		["claude", "bootstrap-workspace", "/repo/.worktrees/first-adopted-agent"],
		["claude", "workspace-1", "/repo/.worktrees/first-adopted-agent"],
	] as const)(
		"switches %s credentials from %s with bootstrap project root %s",
		async (provider, sourceWorkspaceId, bootstrapProjectRoot) => {
			const bootstrapContext = {
				...projectionContext,
				identity: {
					kind: "checkpoint_bootstrap" as const,
					runtimeWorkspaceId: "bootstrap-workspace",
				},
				agent: { ...projectionContext.agent, providerId: provider },
				project: {
					...projectionContext.project,
					rootPath: bootstrapProjectRoot,
				},
			};
			useStore.setState({
				agents: [
					{
						...agent,
						provider,
						runtimeBinding: managedBindingFixture({
							backendProfileId: "local",
							workspaceId: sourceWorkspaceId,
							stopFence: source.stopFence,
						}),
					},
				],
				accounts: [
					{
						id: "account-b",
						provider,
						name: "B",
						dir: `/profiles/${provider}-b`,
					},
				],
			});
			mocks.inspect.mockResolvedValue({
				...source,
				providerId: provider,
				workspaceId: sourceWorkspaceId,
				projectionContext: bootstrapContext,
			});
			const providerTarget = { ...target, providerId: provider, projectionContext: {
        ...target.projectionContext, agent: { ...target.projectionContext.agent, providerId: provider },
      } };
      mocks.transition.mockResolvedValue(providerTarget);

			await expect(switchAccount()).resolves.toEqual({
				kind: "completed",
				conversationId: "conversation-1",
				runtime: providerTarget,
			});
			expect(mocks.transition).toHaveBeenCalledExactlyOnceWith(
				expect.objectContaining({
					agentId: agent.id,
					targetExecutionProfile: targetProfile,
					expectedSourceRevision: source.selectionRevision,
				}),
			);
			expect(useStore.getState().agents[0]).toMatchObject({
				projectId: project.id,
				sessionId: target.sessionId,
				credentialId: "account-b",
				conversationId: "conversation-1",
				runtimeBinding: {
					workspaceId: target.workspaceId,
					stopFence: target.stopFence,
				},
			});
		},
	);

	it("rejects bootstrap provenance for a different Agent worktree before preparing credentials", async () => {
		mocks.inspect.mockResolvedValue({
			...source,
			projectionContext: {
				...projectionContext,
				identity: {
					kind: "checkpoint_bootstrap",
					runtimeWorkspaceId: source.workspaceId,
				},
				project: { ...projectionContext.project, rootPath: agent.worktreePath },
				workspace: {
					...projectionContext.workspace,
					rootPath: "/other/worktree",
				},
			},
		});
		await expect(switchAccount()).rejects.toThrow(
			"client_agent_runtime_transition_conflict",
		);
		expect(mocks.register).not.toHaveBeenCalled();
		expect(mocks.transition).not.toHaveBeenCalled();
	});

	it.each([false, true])(
		"switches credentials and keeps IDE membership when the backend project is also displayed: %s",
		async (backendProjectDisplayed) => {
			const projects = backendProjectDisplayed
				? [project, { ...project, id: projectionContext.project.projectId }]
				: [project];
			useStore.setState({ projects });
			await expect(switchAccount()).resolves.toEqual({
				kind: "completed",
				conversationId: "conversation-1",
				runtime: target,
			});
			expect(mocks.transition).toHaveBeenCalledExactlyOnceWith(
				expect.objectContaining({
					agentId: agent.id,
					targetExecutionProfile: targetProfile,
					expectedSourceRevision: 12,
				}),
			);
			expect(useStore.getState().agents[0]).toMatchObject({
				projectId: project.id,
				sessionId: "session-2",
				credentialId: "account-b",
				conversationId: "conversation-1",
			});
			expect(useStore.getState().projects).toEqual(projects);
		},
	);

	it.each([
		[
			"repository",
			{ project: { ...projectionContext.project, rootPath: "/other" } },
		],
		[
			"agent",
			{ agent: { ...projectionContext.agent, agentId: "other-agent" } },
		],
		[
			"provider",
			{ agent: { ...projectionContext.agent, providerId: "claude" } },
		],
	])(
		"rejects a different %s before preparing credentials",
		async (_name, changed) => {
			mocks.inspect.mockResolvedValue({
				...source,
				projectionContext: { ...projectionContext, ...changed },
			});
			await expect(switchAccount()).rejects.toThrow(
				"client_agent_runtime_transition_conflict",
			);
			expect(mocks.register).not.toHaveBeenCalled();
			expect(mocks.transition).not.toHaveBeenCalled();
			expect(useStore.getState().agents[0]).toEqual(agent);
		},
	);

	it("starts a stopped agent on the provider it went on with, which this window hasn't heard of", async () => {
		const context = { ...projectionContext, agent: { ...projectionContext.agent, providerId: "claude" as const } };
		mocks.inspect.mockResolvedValue({
			state: "closed",
			agentId: agent.id,
			operationId: "close-1",
			stage: "stopped",
			closedBy: "runtime_stop",
			source: {
				selectionRevision: 12,
				interactionProfile: "native_cli",
				launchSelection: source.launchSelection,
			},
			backend: source.backend,
			backendProfileId: "local",
			routeAuthority: source.routeAuthority,
			projectionContext: context,
		});
		mocks.transition.mockResolvedValue({
			...target,
			executionProfile: { kind: "provider_default" },
			providerId: "claude",
			providerConversationRef: "claude-conversation",
			projectionContext: context,
		});
		await transitionAgentRuntime({ agentId: agent.id, targetInteractionProfile: "preserve" });
		expect(useStore.getState().agents[0]).toMatchObject({
			provider: "claude",
			sessionId: "session-2",
			conversationId: "claude-conversation",
		});
	});

	it("rejects a different backend route before preparing credentials", async () => {
		mocks.inspect.mockResolvedValue({
			...source,
			backendProfileId: "other-backend",
			routeAuthority: { ...source.routeAuthority, profileId: "other-backend" },
		});
		await expect(switchAccount()).rejects.toThrow(
			"client_agent_runtime_transition_conflict",
		);
		expect(mocks.register).not.toHaveBeenCalled();
		expect(mocks.transition).not.toHaveBeenCalled();
	});

	it("projects an SSH alias only through the exact registered host", () => {
		const remoteProject = {
			...project,
			kind: "ssh" as const,
			sshHostId: "saved-host",
		};
		const routeAuthority = testDureBackendRouteAuthority(
			"remote",
			"generation-1",
			"remote-profile",
		);
		const host = {
			id: "saved-host",
			name: "Remote",
			host: "backend.example.test",
			port: 22,
			user: "dure",
			auth: "auto" as const,
		};
		const remoteAgent = {
			...agent,
			runtimeBinding: undefined,
			interactionProfile: {
				schemaVersion: 1 as const,
				kind: "structured_protocol" as const,
				backendProfileId: "remote-profile",
				interactionSessionId: "interaction-1",
			},
		};
		const resolved = resolveAgentRuntimeProjectionProject(
			remoteAgent,
			[remoteProject],
			projectionContext,
			routeAuthority,
			[host],
		);
		const receipt = {
			...target,
			interactionProfile: "structured_protocol" as const,
			interactionSessionId: "interaction-2",
		};
		const options = { projectionContext, routeAuthority, sshHosts: [host] };
		expect(
			projectRuntimeTransition(
				remoteAgent,
				receipt,
				"remote-profile",
				resolved,
				options,
			),
		).toMatchObject({
			projectId: project.id,
			credentialId: "account-b",
			interactionProfile: { interactionSessionId: "interaction-2" },
		});
		expect(() =>
			projectRuntimeTransition(
				remoteAgent,
				receipt,
				"remote-profile",
				resolved,
				{
					...options,
					sshHosts: [{ ...host, host: "another.example.test" }],
				},
			),
		).toThrow("client_agent_runtime_transition_conflict");
	});
});

describe("committed project moves through the shared pane projector", () => {
	const destination = {
		...project,
		id: "ide-destination",
		path: "/destination",
	};
	const moved = () => ({
		...target,
		workspaceId: "move-operation-1",
		projectionContext: {
			...projectionContext,
			agent: { ...projectionContext.agent, workspaceId: "move-operation-1" },
			project: { projectId: "backend-destination", rootPath: destination.path },
			workspace: {
				workspaceId: "move-operation-1",
				projectId: "backend-destination",
				rootPath: destination.path,
			},
			workspaceMove: {
				operationId: "operation-1",
				committedSelectionRevision: target.selectionRevision,
				sourceRootPath: agent.worktreePath,
				sourceAuthority: {
					...stopFenceFixture(),
					runtimeWorkspaceId: agent.runtimeBinding!.workspaceId,
					binding: {
						agentId: agent.id,
						sessionId: agent.runtimeBinding!.sessionId,
						providerConversationId: agent.conversationId!,
					},
				},
			},
		},
	});
	it("follows a projectless Run through a move to an unknown project, rest and wake", () => {
		const child = agentFixture({
			...agent, projectId: agent.id, runParent: { agentId: "lead" },
			canonicalSpawn: { schemaVersion: 1, operationId: "spawn", backendProfileId: "local" },
		});
		useStore.setState({ agents: [child], projects: [] });
		const move = moved();
		expect(() => projectAgentRuntimeTransition(agent.id, { ...move, selectionRevision: 1 }))
			.toThrow("client_agent_runtime_transition_conflict");
		projectAgentRuntimeTransition(agent.id, move);
		const snapshot = useStore.getState();
		expect(snapshot.agents[0]).toMatchObject({
			projectId: agent.id, worktreePath: destination.path, branch: "", sessionId: target.sessionId,
		});
		const lists = { waits: [], signedOutSwitches: [], resting: { since: { [agent.id]: 5 }, afterFailure: {} } };
		const covers = new Map(snapshot.agents.map((a) => [a.id, agentCredentialReferenceId(a)]));
		const reports = new Map([["local", { lists, covers, failures: 0 }]]);
		expect(mergeRecoveryWaits(snapshot, reports).restingSince).toEqual(lists.resting.since);
		expect(reconciledAgentBackendProfile(snapshot, snapshot.agents[0])).toBe("local");
		projectAgentRuntimeTransition(agent.id, {
			...move, selectionRevision: move.selectionRevision + 1, sessionId: "woken",
			stopFence: stopFenceFixture({ terminalEpoch: "woken" }), launchIdempotencyKey: "wake",
		});
		expect(useStore.getState().agents).toMatchObject([{
			projectId: agent.id, worktreePath: destination.path, runtimeBinding: { sessionId: "woken" },
		}]);
		expect(useStore.getState().projects).toEqual([]);
	});

	it("converges the existing pane's project, cwd and generation, and replays idempotently", () => {
		useStore.setState({ projects: [project, destination] });
		const transition = moved();
		projectAgentRuntimeTransition(agent.id, transition);
		expect(useStore.getState().agents[0]).toMatchObject({
			projectId: destination.id,
			worktreePath: destination.path,
			conversationId: agent.conversationId,
			runtimeBinding: {
				sessionId: target.sessionId,
				workspaceId: transition.workspaceId,
			},
		});
		projectAgentRuntimeTransition(agent.id, transition);
		expect(useStore.getState().agents[0].projectId).toBe(destination.id);
	});
	it.each(["proof", "generation", "conversation", "revision", "host"])(
		"refuses a move with mismatched %s without changing the pane",
		(boundary) => {
			useStore.setState({ projects: [project, destination] });
			const transition = moved();
			if (boundary === "proof")
				Reflect.deleteProperty(transition.projectionContext, "workspaceMove");
			if (boundary === "generation")
				transition.projectionContext.workspaceMove.sourceAuthority.terminalEpoch =
					"other";
			if (boundary === "conversation")
				transition.projectionContext.workspaceMove.sourceAuthority.binding.providerConversationId =
					"other";
			if (boundary === "revision") transition.selectionRevision = 1;
			if (boundary === "host")
				transition.routeAuthority = testDureBackendRouteAuthority(
					"other",
					"other",
					"remote",
				);
			expect(() =>
				projectAgentRuntimeTransition(agent.id, transition),
			).toThrow();
			expect(useStore.getState().agents[0]).toEqual(agent);
		},
	);
});

describe("structured project moves preserve the existing composer", () => {
	const destination = {
		...project,
		id: "ide-destination",
		path: "/destination",
	};
	const profile = {
		schemaVersion: 1 as const,
		kind: "structured_protocol" as const,
		backendProfileId: "local",
		interactionSessionId: "interaction-1",
	};
	const chatAgent = {
		...agent,
		runtimeBinding: undefined,
		interactionProfile: profile,
	};
	const moved = () => ({
		...target,
		interactionProfile: "structured_protocol" as const,
		interactionSessionId: profile.interactionSessionId,
		projectionContext: {
			...projectionContext,
			agent: { ...projectionContext.agent, workspaceId: "move-operation-1" },
			project: { projectId: "backend-destination", rootPath: destination.path },
			workspace: {
				workspaceId: "move-operation-1",
				projectId: "backend-destination",
				rootPath: destination.path,
			},
			workspaceMove: {
				operationId: "operation-1",
				committedSelectionRevision: target.selectionRevision,
				sourceRootPath: chatAgent.worktreePath,
				sourceStructuredBinding: {
					agentId: chatAgent.id,
					providerId: chatAgent.provider,
					interactionSessionId: profile.interactionSessionId,
					providerConversationRef: chatAgent.conversationId!,
				},
			},
		},
	});
	it("projects the committed folder without replacing or copying a late text/attachment draft", () => {
		useStore.setState({
			agents: [chatAgent],
			projects: [project, destination],
			chatDrafts: {},
			chatDraftMoves: {},
		});
		const identity = { agentId: chatAgent.id, ...profile };
		const key = agentChatDraftKey(identity);
		const transition = moved();
		// Composition can change after preview. The existing store remains its owner.
		useStore
			.getState()
			.updateChatDraft(identity, () => ({
				text: "unsent after preview",
				attachments: [{ fileName: "note.txt", dataB64: "aGVsbG8=" }],
			}));
		const drafts = useStore.getState().chatDrafts;
		projectAgentRuntimeTransition(chatAgent.id, transition);
		expect(useStore.getState().agents[0]).toMatchObject({
			projectId: destination.id,
			worktreePath: destination.path,
			conversationId: chatAgent.conversationId,
			interactionProfile: profile,
		});
		expect(useStore.getState().chatDrafts).toBe(drafts);
		const projected = useStore.getState().agents[0];
		expect(
			agentChatDraftKey({
				agentId: projected.id,
				...projected.interactionProfile!,
			}),
		).toBe(key);
		expect(drafts[chatAgent.id][key]).toMatchObject({
			text: "unsent after preview",
			attachments: [{ fileName: "note.txt" }],
		});
		projectAgentRuntimeTransition(chatAgent.id, transition);
		expect(useStore.getState().chatDrafts).toBe(drafts);
	});
	it("projects the move of a Chat listed before it knew its conversation (#2905)", () => {
		const listed = { ...chatAgent, conversationId: undefined };
		useStore.setState({ agents: [listed], projects: [project, destination] });
		projectAgentRuntimeTransition(listed.id, moved());
		expect(useStore.getState().agents[0]).toMatchObject({
			projectId: destination.id,
			worktreePath: destination.path,
			interactionProfile: profile,
		});
	});
	it.each(["conversation", "binding", "provider", "revision", "host", "target-binding", "target-mode", "target-conversation"])(
		"rejects mismatched %s before changing the pane",
		(boundary) => {
			useStore.setState({
				agents: [chatAgent],
				projects: [project, destination],
			});
			const transition = moved();
			const proof =
				transition.projectionContext.workspaceMove.sourceStructuredBinding;
			if (boundary === "target-binding") transition.interactionSessionId = "other";
			if (boundary === "target-mode") Reflect.set(transition, "interactionProfile", "native_cli");
			if (boundary === "target-conversation") transition.providerConversationRef = "other";
			if (boundary === "conversation") proof.providerConversationRef = "other";
			if (boundary === "binding") proof.interactionSessionId = "other";
			if (boundary === "provider") proof.providerId = "claude";
			if (boundary === "revision") transition.selectionRevision = 1;
			if (boundary === "host")
				transition.routeAuthority = testDureBackendRouteAuthority(
					"other",
					"other",
					"other",
				);
			expect(() =>
				projectAgentRuntimeTransition(chatAgent.id, transition),
			).toThrow();
			expect(useStore.getState().agents[0]).toEqual(chatAgent);
		},
	);
});
