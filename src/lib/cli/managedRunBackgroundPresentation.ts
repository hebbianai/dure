import { sameAgentCanonicalSpawn } from "@/lib/agents/agentCanonicalSpawn";
import { keptByPlace } from "@/lib/agents/agentHostReferences";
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
	type ManagedRunPresentationBinding,
	type ManagedRunProjectionInput,
	type ManagedRunSpawnProjectionInput,
	projectManagedRunPresentationAgent,
} from "@/lib/cli/managedRunPresentationModel";
import { sameHmuxManagedGeneration } from "@/lib/hmux/identity/hmuxManagedGeneration";
import type { DureNativeAgentRunResultV1 } from "@/lib/ipc/dureAgentRun";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import {
	hmuxManagedBinding,
	remoteHmuxManagedBinding,
} from "@/lib/terminal/terminalBinding";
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

function endedManagedRunBinding(
	request: ManagedRunProjectionInput,
	sshHostId: string | undefined,
): ManagedRunPresentationBinding {
	const createIdempotencyKey = request.launchIdempotencyKey ?? request.sessionId;
	if (request.source === "local") {
		return {
			...hmuxManagedBinding(
				request.sessionId,
				request.workspaceId,
				undefined,
				undefined,
				request.generation,
				request.backendProfileId,
			),
			createIdempotencyKey,
		};
	}
	if (!sshHostId) {
		failCliManagedRunPresentation(
			"client_backend_host_unmapped",
			"backend profile does not map to one registered SSH host",
		);
	}
	return remoteHmuxManagedBinding(
		request.sessionId,
		request.workspaceId,
		sshHostId,
		`bridge_${request.agentId}`,
		createIdempotencyKey,
		request.generation,
		undefined,
		undefined,
		request.backendProfileId,
	);
}

async function presentManagedRunBackground(
	request: ManagedRunProjectionInput,
	dependencies: BackgroundManagedRunPresentationDependencies,
	ended: boolean,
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
	// One kept by its place may have a project by now.
	if (existing && !keptByPlace(existing)) return existing;
	const binding = ended
		? endedManagedRunBinding(request, sshHostId)
		: await dependencies.inspectBinding(request, initial);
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
	if (ended) {
		const { stats: _stats, ...patch } = projected.patch;
		dependencies.setState(() =>
			projected.outcome === "created"
				? {
						...patch,
						agentActivity: {
							...patch.agentActivity,
							[projected.agent.id]: "exited",
						},
					}
				: patch,
		);
	} else {
		dependencies.setState(() => projected.patch);
	}
	return projected.agent;
}

export async function presentManagedRunProjectionInBackground(
	request: ManagedRunProjectionInput,
	dependencies: BackgroundManagedRunPresentationDependencies = backgroundManagedRunPresentationDependencies,
): Promise<Agent> {
	return presentManagedRunBackground(request, dependencies, false);
}

/** Store-projection-only registration of an already-stopped or exited Run so
 * Work can group, identify and resume it without requiring a live Hmux session
 * or opening a pane. */
export async function presentEndedManagedRunProjectionInBackground(
	request: ManagedRunProjectionInput,
	dependencies: BackgroundManagedRunPresentationDependencies = backgroundManagedRunPresentationDependencies,
): Promise<Agent> {
	return presentManagedRunBackground(request, dependencies, true);
}
