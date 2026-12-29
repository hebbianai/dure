import { keptByPlace } from "@/lib/agents/agentHostReferences";
import {
	agentManagerBackendProfileId,
	managedBackendProfileId,
} from "@/lib/agents/agentBackendProfile";
import { supportsBackendRuntime } from "@/lib/agents/providers";
import { pathKey } from "@/lib/files/paths";
import {
	exactGenerationConversationIdentity,
	sameHmuxManagedGeneration,
} from "@/lib/hmux/identity/hmuxManagedGeneration";
import type {
	AgentRuntimeTransitionProjectionV1,
	DureAgentRuntimeProjectionContextV1,
	DureAgentRuntimeProjectionInspectResultV1,
	DureAgentRuntimeTransitionResultV1,
	NativeRuntimeTransitionProjectionV1,
	StructuredRuntimeTransitionProjectionV1,
} from "@/lib/ipc/dureAgentRuntime";
import {
	type DureBackendRouteAuthorityV1,
	resolveDureBackendSshHost,
	resolveExactDureBackendSshHost,
	sameDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackendRoute";
import { readinessFromEvidence } from "@/lib/sessions/managed/conversationIdentityReadiness";
import {
	hmuxManagedBinding,
	remoteHmuxManagedBinding,
} from "@/lib/terminal/terminalBinding";
import type { Agent, Project, SshHostConfig } from "@/types";

export interface AgentRuntimeProjectionContextOptionsV1 {
	readonly projectionContext: DureAgentRuntimeProjectionContextV1;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
	readonly sshHosts: readonly SshHostConfig[];
	/** Set by a caller that takes the backend's state into the store: a Chat
	 * agent may then read under the provider the backend moved it to (#2857).
	 * Without it the agent's own provider is required, so nothing starts from
	 * a store that has not yet heard of the move. */
	readonly followsProviderMove?: true;
}

/** Action-local project route parsed from a registered backend projection.
 * It carries only the identity fields runtime projection consumes and is
 * never written into the IDE Project store. */
export interface AgentRuntimeProjectionProjectV1 {
	readonly id: string;
	readonly path: string;
	readonly kind: "local" | "ssh";
	readonly sshHostId?: string;
}

export interface AgentRuntimeTransitionRouteV1 {
	backendProfileId: string;
	/** Changes only when the immutable backend/agent/provider/host route changes.
	 * Runtime and credential snapshots are replaceable facts read through it. */
	key: string;
}

export type AgentRuntimeActionProjectionV1 =
	| DureAgentRuntimeTransitionResultV1
	| (DureAgentRuntimeTransitionResultV1 & {
			readonly projectionContext: DureAgentRuntimeProjectionContextV1;
	  })
	| Extract<DureAgentRuntimeProjectionInspectResultV1, { state: "stable" }>;

export function withAgentRuntimeProjectionContext(
	result: DureAgentRuntimeTransitionResultV1,
	routeAuthority: DureBackendRouteAuthorityV1,
	projectionContext: DureAgentRuntimeProjectionContextV1 | undefined,
): AgentRuntimeActionProjectionV1 {
	if (!sameDureBackendRouteAuthority(result.routeAuthority, routeAuthority)) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	const context = result.projectionContext ?? projectionContext;
	return context
		? { ...result, routeAuthority, projectionContext: context }
		: result;
}

/** An older record can lack its folder; it is then in none of them. */
function isAgentFolder(agent: Agent, path: string): boolean {
	const own: string | undefined = agent.worktreePath;
	return own !== undefined && pathKey(own) === pathKey(path);
}

/** A project change is authorized only by the committed journal's exact source
 * generation. Ordinary mismatched project observations still fail closed. */
function matchesCommittedWorkspaceMove(
	agent: Agent,
	context: DureAgentRuntimeProjectionContextV1,
): boolean {
	const move = context.workspaceMove;
	if (!move || !isAgentFolder(agent, move.sourceRootPath)) return false;
	if (move.sourceStructuredBinding) {
		const profile = agent.interactionProfile;
		const source = move.sourceStructuredBinding;
		return (
			!move.sourceAuthority &&
			!agent.runtimeBinding &&
			profile?.kind === "structured_protocol" &&
			profile.interactionSessionId === source.interactionSessionId &&
			source.agentId === agent.id &&
			source.providerId === agent.provider &&
			(agent.conversationId === undefined ||
				source.providerConversationRef === agent.conversationId)
		);
	}
	const binding = agent.runtimeBinding;
	const source = move.sourceAuthority;
	if (!source || binding?.runtime !== "hmux_managed_v1") return false;
	return (
		source.binding.agentId === agent.id &&
		agent.conversationId === source.binding.providerConversationId &&
		binding.sessionId === source.binding.sessionId &&
		binding.workspaceId === source.runtimeWorkspaceId &&
		sameHmuxManagedGeneration(binding.stopFence, source)
	);
}

/** The action-local project of an agent its backend first learned of by
 * adoption, while this window has no project of it (#4225). The backend made
 * that context's project up from the runtime workspace, and its folder is the
 * first adopted pane's, so neither is taken: the agent keeps its own record's
 * project ID and folder. A Terminal's binding also names its Host, which the
 * context assertion compares with the route's, and its runtime workspace. A
 * Chat records neither; it is on the Host its backend is linked to.
 * Undefined, which refuses, when the record is another backend's, or lacks
 * what it must agree on. */
function recordedBootstrapProject(
	agent: Agent,
	runtimeWorkspaceId: string,
	routeAuthority: DureBackendRouteAuthorityV1,
	sshHosts: readonly SshHostConfig[],
): AgentRuntimeProjectionProjectV1 | undefined {
	const binding = agent.runtimeBinding;
	if (
		!agent.projectId ||
		!agent.worktreePath ||
		agentManagerBackendProfileId(agent) !== routeAuthority.profileId ||
		(binding && binding.workspaceId !== runtimeWorkspaceId)
	) {
		return undefined;
	}
	const project = { id: agent.projectId, path: agent.worktreePath };
	if ((binding ?? routeAuthority.target).source === "local")
		return { ...project, kind: "local" };
	return {
		...project,
		kind: "ssh",
		sshHostId:
			binding?.hostId ??
			resolveDureBackendSshHost(routeAuthority, sshHosts, () => {
				throw new Error("client_agent_runtime_transition_conflict");
			}).id,
	};
}

export function resolveAgentRuntimeProjectionProject(
	agent: Agent,
	projects: readonly Project[],
	context: DureAgentRuntimeProjectionContextV1,
	routeAuthority: DureBackendRouteAuthorityV1,
	sshHosts: readonly SshHostConfig[] = [],
): AgentRuntimeProjectionProjectV1 | undefined {
	if (context.identity.kind === "checkpoint_bootstrap") {
		return (
			projects.find((candidate) => candidate.id === agent.projectId) ??
			recordedBootstrapProject(
				agent,
				context.identity.runtimeWorkspaceId,
				routeAuthority,
				sshHosts,
			)
		);
	}
	// IDE membership and registered backend project IDs are separate namespaces.
	// Keep the pane's existing project; the context assertion binds it to the
	// backend repository path and exact local/SSH route before projection.
	const assigned = projects.find(
		(candidate) => candidate.id === agent.projectId,
	);
	// Work kept the Run's location without adding an IDE project. Preserve
	// that identity across a wake, even when the backend project has another ID.
	const projectless = !assigned && agentRuntimeTransitionRoute(agent, undefined);
	const moving = matchesCommittedWorkspaceMove(agent, context);
	if (projectless && !moving) {
		if (!isAgentFolder(agent, context.workspace.rootPath)) return undefined;
		const path = context.project.rootPath;
		if ((agent.runtimeBinding?.source ?? routeAuthority.target.source) === "local")
			return { id: agent.id, path, kind: "local" };
		const sshHostId = agent.runtimeBinding?.hostId ??
			resolveDureBackendSshHost(routeAuthority, sshHosts, () => {
				throw new Error("client_agent_runtime_transition_conflict");
			}).id;
		return { id: agent.id, path, kind: "ssh", sshHostId };
	}
	if (
		assigned &&
		assigned.id !== context.project.projectId &&
		!moving
	)
		return assigned;
	const current = projects.find(
		(candidate) =>
			candidate.id === context.project.projectId ||
			(moving &&
				pathKey(candidate.path) === pathKey(context.project.rootPath) &&
				(routeAuthority.target.source === "local"
					? candidate.kind === "local"
					: candidate.kind === "ssh" &&
						candidate.sshHostId ===
							resolveDureBackendSshHost(routeAuthority, sshHosts, () => {
								throw new Error("client_agent_runtime_transition_conflict");
							}).id)),
	);
	if (current) return { ...current, path: context.project.rootPath };
	// A move between two unlisted folders changes the path, but neither
	// backend project ID names a project in this window.
	const id = projectless ? agent.id : context.project.projectId;
	return routeAuthority.target.source === "local"
		? {
				id,
				path: context.project.rootPath,
				kind: "local",
			}
		: {
				id,
				path: context.project.rootPath,
				kind: "ssh",
				sshHostId: resolveDureBackendSshHost(routeAuthority, sshHosts, () => {
					throw new Error("client_agent_runtime_transition_conflict");
				}).id,
			};
}

/** Whether `providerId`, the backend's provider of `agent`, may stand for
 * its own: the same one, or the provider a Chat agent went on with, which
 * stays the same agent (#2857). Only the backend moves an agent to another
 * provider, and only a Chat agent; its projection then takes the backend's.
 * A Terminal agent never changes provider. */
function backendProviderOf(agent: Agent, providerId: string): boolean {
	return (
		providerId === agent.provider ||
		agent.interactionProfile?.kind === "structured_protocol"
	);
}

/** Authorizes one backend projection against the pane's Agent and exact
 * action-local project route. The control plane owns whether an identity is
 * registered or a checkpoint bootstrap; the frontend only binds that typed
 * provenance to its current local/SSH route. A bootstrap project describes
 * the first adopted pane, while the Agent workspace and selected runtime
 * receipt own this pane's worktree and current runtime workspace. */
export function assertAgentRuntimeProjectionContext(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1,
	contextOptions: AgentRuntimeProjectionContextOptionsV1,
): void {
	const { projectionContext, routeAuthority, sshHosts, followsProviderMove } =
		contextOptions;
	const worktreePath = agent.worktreePath;
	const providerId = projectionContext.agent.providerId;
	const commonIdentityMatches =
		supportsBackendRuntime(agent.provider) &&
		projectionContext.agent.agentId === agent.id &&
		(followsProviderMove
			? backendProviderOf(agent, providerId)
			: providerId === agent.provider) &&
		(agent.projectId === undefined ||
			agent.projectId === project.id ||
			matchesCommittedWorkspaceMove(agent, projectionContext));
	const projectIdentityMatches =
		projectionContext.identity.kind === "registered"
			? (projectionContext.project.projectId === project.id ||
					agent.projectId === project.id ||
					matchesCommittedWorkspaceMove(agent, projectionContext)) &&
				pathKey(projectionContext.project.rootPath) === pathKey(project.path)
			: agent.projectId === project.id &&
				typeof worktreePath === "string" &&
				worktreePath.length > 0 &&
				pathKey(projectionContext.workspace.rootPath) === pathKey(worktreePath);
	if (!commonIdentityMatches || !projectIdentityMatches) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	if (project.kind === "local") {
		if (routeAuthority.target.source !== "local") {
			throw new Error("client_agent_runtime_transition_conflict");
		}
		return;
	}
	if (!project.sshHostId) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	resolveExactDureBackendSshHost(
		routeAuthority,
		project.sshHostId,
		sshHosts,
		() => {
			throw new Error("client_agent_runtime_transition_conflict");
		},
	);
}

/** Finds the immutable control-plane route without treating a cached
 * credential or runtime snapshot as admission authority. The backend owns all
 * destructive checks; a fenced Stable receipt replaces these local fields. */
export function agentRuntimeTransitionRoute(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1 | undefined,
): AgentRuntimeTransitionRouteV1 | undefined {
	if (!supportsBackendRuntime(agent.provider)) return undefined;
	if (!project) {
		// Work uses the Agent ID for a folder outside the project list.
		// Only the Run and its runtime together can identify that route.
		const backendProfileId = agentManagerBackendProfileId(agent);
		if (
			!keptByPlace(agent) ||
			!backendProfileId ||
			agent.canonicalSpawn?.backendProfileId !== backendProfileId ||
			(agent.interactionProfile && agent.runtimeBinding)
		) return undefined;
		return {
			backendProfileId,
			key: [agent.id, agent.provider, agent.worktreePath, agent.runtimeBinding?.hostId, backendProfileId].join("\u0000"),
		};
	}
	if (project.id !== agent.projectId) return undefined;
	const hostId = project.kind === "local" ? "local" : project.sshHostId;
	if (!hostId) return undefined;
	const profile = agent.interactionProfile;
	let backendProfileId: string | undefined;
	if (profile?.kind === "structured_protocol") {
		if (agent.runtimeBinding !== undefined) return undefined;
		backendProfileId = profile.backendProfileId;
	} else {
		const binding = agent.runtimeBinding;
		if (profile !== undefined || binding?.runtime !== "hmux_managed_v1") {
			return undefined;
		}
		if (project.kind === "local" && binding.source === "local") {
			backendProfileId = binding.backendProfileId ?? "local";
		} else if (
			project.kind === "ssh" &&
			binding.source === "ssh" &&
			binding.hostId === hostId
		) {
			backendProfileId = binding.backendProfileId;
		}
	}
	if (!backendProfileId) return undefined;
	return {
		backendProfileId,
		key: [agent.id, agent.provider, project.id, hostId, backendProfileId].join(
			"\u0000",
		),
	};
}

/** An Agent names its backend even without a project in this window: a Chat
 * in its profile, a Terminal in its managed binding (#4225). Its backend
 * supplies the workspace and host in the projection. Legacy local bindings
 * stay on the built-in `local` profile, and no SSH profile is guessed from a
 * host ID. */
export function agentRuntimeTransitionBackendProfileId(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1 | undefined,
): string | undefined {
	if (!project && supportsBackendRuntime(agent.provider)) {
		if (agent.runtimeBinding === undefined)
			return agent.interactionProfile?.backendProfileId;
		if (agent.interactionProfile === undefined)
			return managedBackendProfileId(agent);
	}
	return agentRuntimeTransitionRoute(agent, project)?.backendProfileId;
}

export function projectStructuredChatTransition(
	agent: Agent,
	transition: StructuredRuntimeTransitionProjectionV1,
	backendProfileId: string,
): Agent {
	const existingProfile = agent.interactionProfile;
	const binding = agent.runtimeBinding;
	const nativeBackendProfileId = managedBackendProfileId(agent);
	if (
		agent.id !== transition.agentId ||
		!backendProviderOf(agent, transition.providerId) ||
		(existingProfile !== undefined && binding !== undefined) ||
		(existingProfile === undefined &&
			nativeBackendProfileId !== backendProfileId) ||
		(existingProfile !== undefined &&
			existingProfile.backendProfileId !== backendProfileId)
	) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	return applyStructuredChatProjection(agent, transition, backendProfileId);
}

function applyStructuredChatProjection(
	agent: Agent,
	transition: StructuredRuntimeTransitionProjectionV1,
	backendProfileId: string,
): Agent {
	const credentialId =
		transition.executionProfile.kind === "credential_reference"
			? transition.executionProfile.reference_id
			: undefined;
	return {
		...agent,
		provider: transition.providerId,
		// The backend has stopped this exact native source. Keeping its Hmux
		// binding would make persistence correctly reject the simultaneous Chat
		// profile and route the next app launch back to a dead Terminal.
		runtimeBinding: undefined,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId,
			interactionSessionId: transition.interactionSessionId,
		},
		executionProfile: transition.executionProfile,
		started: true,
		accountId: credentialId ?? null,
		credentialId,
		conversationId: transition.providerConversationRef ?? undefined,
		conversationIdentity: undefined,
		pendingCredentialSwitch: undefined,
		// The move into Chat is complete; a later Terminal starts on itself.
		nativeView: undefined,
		skipPermissions:
			transition.launchSelection.permissionMode === "skip_permissions",
	};
}

export function projectNativeCliTransition(
	agent: Agent,
	transition: NativeRuntimeTransitionProjectionV1,
	backendProfileId: string,
	project: AgentRuntimeProjectionProjectV1,
): Agent {
	const profile = agent.interactionProfile;
	const nativeBackendProfileId = managedBackendProfileId(agent);
	if (
		agent.id !== transition.agentId ||
		agent.provider !== transition.providerId ||
		project.id !== agent.projectId ||
		(profile !== undefined && agent.runtimeBinding !== undefined) ||
		(profile !== undefined && profile.backendProfileId !== backendProfileId) ||
		(profile === undefined && nativeBackendProfileId !== backendProfileId)
	) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	return applyNativeCliProjection(agent, transition, backendProfileId, project);
}

function applyNativeCliProjection(
	agent: Agent,
	transition: NativeRuntimeTransitionProjectionV1,
	backendProfileId: string,
	project: AgentRuntimeProjectionProjectV1,
): Agent {
	const credentialId =
		transition.executionProfile.kind === "credential_reference"
			? transition.executionProfile.reference_id
			: undefined;
	const existingBinding = agent.runtimeBinding;
	const exactExistingBinding =
		existingBinding?.runtime === "hmux_managed_v1" &&
		existingBinding.sessionId === transition.sessionId &&
		existingBinding.workspaceId === transition.workspaceId &&
		sameHmuxManagedGeneration(existingBinding.stopFence, transition.stopFence)
			? existingBinding
			: undefined;
	const launchIdempotencyKey =
		transition.launchIdempotencyKey ??
		exactExistingBinding?.createIdempotencyKey;
	if (!launchIdempotencyKey) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	const runtimeBinding =
		project.kind === "local"
			? {
					...hmuxManagedBinding(
						transition.sessionId,
						transition.workspaceId,
						credentialId,
						undefined,
						transition.stopFence,
						backendProfileId,
					),
					createIdempotencyKey: launchIdempotencyKey,
				}
			: project.sshHostId
				? remoteHmuxManagedBinding(
						transition.sessionId,
						transition.workspaceId,
						project.sshHostId,
						exactExistingBinding?.source === "ssh" &&
							exactExistingBinding.hostId === project.sshHostId
							? exactExistingBinding.commandBridgeNonce
							: `bridge_${agent.id}`,
						launchIdempotencyKey,
						transition.stopFence,
						credentialId,
						exactExistingBinding?.source === "ssh" &&
							exactExistingBinding.hostId === project.sshHostId &&
							exactExistingBinding.credentialId === credentialId
							? exactExistingBinding.credentialProfileDirectory
							: undefined,
						backendProfileId,
					)
				: undefined;
	if (!runtimeBinding) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	// The same exact generation keeps the conversation its Host already
	// projected, and the Agent records that one; a successor has none until
	// its own Host projects one.
	const kept = exactGenerationConversationIdentity(
		exactExistingBinding?.conversationIdentity,
		{
			sessionId: transition.sessionId,
			workspaceId: transition.workspaceId,
			providerId: transition.providerId,
			...transition.stopFence,
		},
	);
	return {
		...agent,
		sessionId: transition.sessionId,
		sessionKind: project.kind === "local" ? "pty" : "ssh",
		runtimeBinding: kept
			? { ...runtimeBinding, conversationIdentity: kept }
			: runtimeBinding,
		interactionProfile: undefined,
		executionProfile: transition.executionProfile,
		started: true,
		accountId: credentialId ?? null,
		credentialId,
		conversationId:
			kept?.conversationId ?? transition.providerConversationRef ?? undefined,
		conversationIdentity: kept
			? readinessFromEvidence(kept.conversationId)
			: undefined,
		pendingCredentialSwitch: undefined,
		skipPermissions:
			transition.launchSelection.permissionMode === "skip_permissions",
	};
}

export function projectRuntimeTransition(
	agent: Agent,
	transition: AgentRuntimeTransitionProjectionV1,
	backendProfileId: string,
	project: AgentRuntimeProjectionProjectV1 | undefined,
	contextOptions?: AgentRuntimeProjectionContextOptionsV1,
): Agent {
	if (!project) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	if (!contextOptions) {
		if (
			agentRuntimeTransitionBackendProfileId(agent, project) !==
			backendProfileId
		) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
		return transition.interactionProfile === "structured_protocol"
			? projectStructuredChatTransition(agent, transition, backendProfileId)
			: projectNativeCliTransition(
					agent,
					transition,
					backendProfileId,
					project,
				);
	}

	const { projectionContext, routeAuthority } = contextOptions;
	assertAgentRuntimeProjectionContext(agent, project, {
		...contextOptions,
		followsProviderMove: true,
	});
	if (
		transition.agentId !== agent.id ||
		(transition.interactionProfile === "structured_protocol"
			? !backendProviderOf(agent, transition.providerId)
			: transition.providerId !== agent.provider) ||
		routeAuthority.profileId !== backendProfileId
	) {
		throw new Error("client_agent_runtime_transition_conflict");
	}

	const moving =
		(agent.projectId !== project.id || !isAgentFolder(agent, projectionContext.workspace.rootPath)) &&
		matchesCommittedWorkspaceMove(agent, projectionContext);
	if (
		moving &&
		(!("selectionRevision" in transition) ||
			typeof transition.selectionRevision !== "number" ||
			transition.selectionRevision <
				projectionContext.workspaceMove!.committedSelectionRevision)
	) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	// At the move's commit revision the interaction itself must be retained.
	// Later explicit mode changes still reconcile through the same projector.
	const committedMove = projectionContext.workspaceMove;
	if (
		moving && committedMove && "selectionRevision" in transition &&
		transition.selectionRevision === committedMove.committedSelectionRevision
	) {
		const structured = committedMove.sourceStructuredBinding;
		if (structured ? (
			transition.interactionProfile !== "structured_protocol" ||
			transition.interactionSessionId !== structured.interactionSessionId ||
			transition.providerConversationRef !== structured.providerConversationRef
		) : transition.interactionProfile !== "native_cli") {
			throw new Error("client_agent_runtime_transition_conflict");
		}
	}
	const existingRoute = agentRuntimeTransitionBackendProfileId(
		agent,
		moving ? { ...project, id: agent.projectId! } : project,
	);
	if (existingRoute !== undefined) {
		if (existingRoute !== backendProfileId) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
	} else if (agent.interactionProfile != null || agent.runtimeBinding != null) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	const projectedAgent = {
		...agent,
		projectId: project.id,
		...(moving ? { branch: "" } : {}),
		worktreePath: projectionContext.workspace.rootPath,
	};
	return transition.interactionProfile === "structured_protocol"
		? applyStructuredChatProjection(
				projectedAgent,
				transition,
				backendProfileId,
			)
		: applyNativeCliProjection(
				projectedAgent,
				transition,
				backendProfileId,
				project,
			);
}
