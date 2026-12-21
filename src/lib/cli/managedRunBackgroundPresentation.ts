import { sameAgentCanonicalSpawn } from "@/lib/agents/agentCanonicalSpawn";
import {
	type AgentRunPresentationWorktree,
	snapshotAgentRunPresentationWorktree,
} from "@/lib/agents/agentRunWorkspacePresentation";
import { ensureRunProject } from "@/lib/agents/runPresentationProject";
import { presentationSshHostId } from "@/lib/cli/backendPresentationTarget";
import { inspectManagedRunPresentationBinding } from "@/lib/cli/cliManagedRunPresentation";
import {
	type CliManagedRunPresentationState,
	failCliManagedRunPresentation,
	type ManagedRunProjectionInput,
	type ManagedRunSpawnProjectionInput,
	projectManagedRunPresentationAgent,
} from "@/lib/cli/managedRunPresentationModel";
import { sameHmuxManagedGeneration } from "@/lib/hmux/identity/hmuxManagedGeneration";
import type { DureNativeAgentRunResultV1 } from "@/lib/ipc/dureAgentRun";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

export interface BackgroundManagedRunPresentationDependencies {
	inspectBinding: typeof inspectManagedRunPresentationBinding;
	ensureProject(path: string, hostId?: string): Promise<Project>;
	readState(): CliManagedRunPresentationState;
	setState(
		producer: (
			state: CliManagedRunPresentationState,
		) => Partial<CliManagedRunPresentationState>,
	): void;
}

export const backgroundManagedRunPresentationDependencies: BackgroundManagedRunPresentationDependencies = {
	inspectBinding: inspectManagedRunPresentationBinding,
	ensureProject: ensureRunProject,
	readState: () => useStore.getState(),
	setState: (producer) => useStore.setState((state) => producer(state)),
};

function exactExistingProjection(
	state: CliManagedRunPresentationState,
	request: ManagedRunProjectionInput,
	sshHostId: string | undefined,
): Agent | undefined {
	if (!request.backendProfileId || !request.operationId) return undefined;
	const agent = state.agents.find(
		(candidate) => candidate.id === request.agentId,
	);
	const binding = agent?.runtimeBinding;
	return agent &&
		sameAgentCanonicalSpawn(agent.canonicalSpawn, {
			schemaVersion: 1,
			backendProfileId: request.backendProfileId,
			operationId: request.operationId,
		}) &&
		agent.sessionId === request.sessionId &&
		binding?.runtime === "hmux_managed_v1" &&
		binding.source === request.source &&
		binding.hostId === (sshHostId ?? "local") &&
		binding.sessionId === request.sessionId &&
		binding.workspaceId === request.workspaceId &&
		binding.createIdempotencyKey === request.launchIdempotencyKey &&
		binding.backendProfileId === request.backendProfileId &&
		sameHmuxManagedGeneration(binding.stopFence, request.generation)
		? agent
		: undefined;
}

/** The backend a Run was started on, and the computer it runs on. */
export type AgentRunRoute = Pick<
	DureBackendRouteAuthorityV1,
	"profileId" | "target"
>;

/** Single authority for the pane-independent request fields projected from a
 * `DureAgentRunResultV1`. `agentRunPresentationRequest` (the foreground,
 * pane-attaching path) spreads this and adds only the window-coupled fields
 * (spaceId/windowLabel/referencePanelId) it needs on top. */
export function projectionInput(
	run: DureNativeAgentRunResultV1,
	projectPath: string,
	route: AgentRunRoute,
): ManagedRunSpawnProjectionInput {
	return {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		...route.target,
		backendProfileId: route.profileId,
		operationId: run.operationId,
		agentId: run.agentId,
		agentName: run.agentName,
		projectId: run.projectId,
		projectPath,
		providerId: run.providerId,
		executionProfile: run.executionProfile,
		preparedSessionId: run.preparedSessionId,
		sessionId: run.sessionId,
		launchIdempotencyKey: run.launchIdempotencyKey,
		workspaceId: run.workspaceId,
		providerConversationRef: run.providerConversationRef,
		worktree: run.worktree,
		generation: run.generation,
		permissionMode: run.permissionMode,
	};
}

/**
 * Store-projection-only presentation: the agent becomes visible in the
 * Spaces navigator (unopened agents) without opening a pane, mounting a
 * space, or waiting for attachment. Pane attachment happens when the user
 * opens the agent.
 */
export async function presentManagedRunInBackground(
	run: DureNativeAgentRunResultV1,
	target: {
		projectPath: string;
		route: AgentRunRoute;
		presentationWorktree?: AgentRunPresentationWorktree;
		/** When the Run's spawn operation started; the Agent keeps it. */
		startedAtMs?: number;
	},
	dependencies: BackgroundManagedRunPresentationDependencies = backgroundManagedRunPresentationDependencies,
): Promise<Agent> {
	return presentManagedRunProjectionInBackground(
		{
			...projectionInput(run, target.projectPath, target.route),
			...(target.presentationWorktree
				? { presentationWorktree: target.presentationWorktree }
				: {}),
			...(target.startedAtMs === undefined
				? {}
				: { startedAtMs: target.startedAtMs }),
		},
		dependencies,
	);
}

export async function presentManagedRunProjectionInBackground(
	request: ManagedRunProjectionInput,
	dependencies: BackgroundManagedRunPresentationDependencies = backgroundManagedRunPresentationDependencies,
): Promise<Agent> {
	if (!request.projectPath)
		throw new Error(
			"Background Run registration requires an exact project path",
		);
	const initial = dependencies.readState();
	const sshHostId = presentationSshHostId(
		request,
		initial.sshHosts,
		failCliManagedRunPresentation,
	);
	const existing = exactExistingProjection(initial, request, sshHostId);
	if (existing) return existing;
	const binding = await dependencies.inspectBinding(request, initial);
	const project = await dependencies.ensureProject(
		request.projectPath,
		sshHostId,
	);
	const presentationWorktree =
		request.presentationWorktree ??
		snapshotAgentRunPresentationWorktree(
			request.worktree,
			initial.agents,
			project,
			request.providerId,
		);
	const projected = projectManagedRunPresentationAgent(
		dependencies.readState(),
		{ ...request, presentationWorktree },
		project,
		binding,
	);
	dependencies.setState(() => projected.patch);
	return projected.agent;
}
