import {
	agentTargetBackendProfileId,
	resolveBackendAgentTarget,
} from "@/lib/agents/agentBackendProfile";
import { effectiveAgentPermissionMode } from "@/lib/agents/agentPermissionMode";
import { hmuxStructuredTerminalAttachError } from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import { inspectHmuxSessionExact } from "@/lib/hmux/identity/exactHmuxSessionInspection";
import { sameHmuxManagedGeneration } from "@/lib/hmux/identity/hmuxManagedGeneration";
import { resolveRemoteHmuxStandaloneController } from "@/lib/hmux/remote/remoteHmuxControllerResolution";
import { t } from "@/lib/i18n";
import {
	type HmuxExistingManagedWriterInspection,
	type HmuxManagedRehostResolution,
	type HmuxSessionSummary,
	hmux,
} from "@/lib/ipc";
import { createDureAgentRuntimeClient } from "@/lib/ipc/dureAgentRuntime";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import {
	type ConversationHolderV1,
	readConversationHolderName,
	readConversationHolders,
} from "@/lib/ipc/dureConversationHolders";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { managedAgentCredentialLaunchReferences } from "@/lib/sessions/managed/managedAgentExistingWriter";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import type { RemoteHmuxManagedPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";
import type { AccountProfile, Agent, Project, Provider } from "@/types";

export class ManagedConversationOwnershipUnavailableError extends Error {
	readonly code = "conversation_ownership_unavailable";

	constructor(readonly reason: string) {
		super(`managed conversation ownership is unavailable: ${reason}`);
		this.name = "ManagedConversationOwnershipUnavailableError";
	}
}

/** An Agent this window doesn't list holds the conversation: `agentId` on the
 * backend `backendProfileId`. Nothing was started. */
export class ManagedConversationUnlistedHolderError extends Error {
	readonly code = "conversation_held_by_unlisted_agent";

	constructor(
		readonly agentId: string,
		readonly backendProfileId: string,
		/** What its Run is called, or its ID. */
		readonly agentName: string,
	) {
		super(t("terminal.recovery.continuesBody", { name: agentName }));
		this.name = "ManagedConversationUnlistedHolderError";
	}
}

interface OwnershipState {
	agents: readonly Agent[];
	projects: readonly Project[];
	accounts: readonly AccountProfile[];
	skipPermissions: Readonly<Partial<Record<Provider, boolean>>>;
}

interface OwnershipRuntime {
	state(): OwnershipState;
	inspectSession(input: {
		sessionId: string;
		workspaceId: string;
	}): Promise<HmuxSessionSummary | undefined>;
	resolveSuccessor(
		sessionId: string,
		workspaceId: string,
	): Promise<HmuxManagedRehostResolution>;
	inspectWriter(input: {
		sessionId: string;
		workspaceId: string;
		providerId: Provider;
		conversationId: string;
		cwd: string;
		permissionMode: "default" | "bypass_approvals";
		launchReference?: string;
	}): Promise<HmuxExistingManagedWriterInspection>;
	/** Rejects with `hmux_session_exited` once its Host says that it ended. */
	inspectRemoteSession(
		binding: RemoteHmuxManagedPaneBindingV1,
	): Promise<{ session: { hostLiveness?: string } }>;
	readHolders: typeof readConversationHolders;
	readHolderName: typeof readConversationHolderName;
	/** Whether the backend manages the Agent's runtime. */
	isManaged(
		agentId: string,
		authority: DureBackendRouteAuthorityV1,
	): Promise<boolean>;
}

const runtime: OwnershipRuntime = {
	state: useStore.getState,
	inspectSession: inspectHmuxSessionExact,
	resolveSuccessor: hmux.resolveManagedRehost,
	inspectWriter: hmux.inspectExistingManagedWriter,
	inspectRemoteSession: (binding) =>
		resolveRemoteHmuxStandaloneController(useStore.getState().sshHosts, binding),
	readHolders: readConversationHolders,
	readHolderName: readConversationHolderName,
	isManaged: async (agentId, authority) =>
		(
			await createDureAgentRuntimeClient({
				profileId: authority.profileId,
			}).inspectExact(agentId, authority)
		).state !== "unmanaged",
};

interface ConversationCandidate {
	agent: Agent;
	permissionMode: "default" | "bypass_approvals";
	launchReferences: readonly (string | undefined)[];
	fingerprint: string;
}

export interface ManagedConversationLaunchPermit {
	readonly schemaVersion: 1;
	readonly providerId: Provider;
	readonly conversationId: string;
	/** The backend the choice belongs to, where the caller named it. */
	readonly backendProfileId?: string;
	readonly candidateFingerprints: readonly string[];
}

export type ManagedConversationOwnership =
	| { state: "active"; agent: Agent }
	| { state: "pending"; agent: Agent; permit: ManagedConversationLaunchPermit }
	| { state: "vacant"; permit: ManagedConversationLaunchPermit };

function bindingFingerprint(agent: Agent): readonly unknown[] {
	const binding = agent.runtimeBinding;
	if (!binding) return ["legacy_implicit", agent.sessionKind, agent.sessionId];
	if (binding.runtime !== "hmux_managed_v1") {
		return [binding.runtime, binding.source, binding.hostId, binding.sessionId];
	}
	if (binding.source !== "local") {
		return [
			binding.runtime,
			binding.source,
			binding.hostId,
			binding.sessionId,
			binding.workspaceId,
			binding.createIdempotencyKey,
			binding.commandBridgeNonce,
			binding.credentialId,
			binding.credentialProfileDirectory,
			binding.stopFence?.runnerPrincipal,
			binding.stopFence?.runnerInstance,
			binding.stopFence?.channelEpoch,
			binding.stopFence?.hostInstanceId,
			binding.stopFence?.terminalEpoch,
		];
	}
	return [
		binding.runtime,
		binding.source,
		binding.hostId,
		binding.sessionId,
		binding.workspaceId,
		binding.createIdempotencyKey,
		binding.credentialId,
		binding.credentialGeneration,
		binding.stopFence?.runnerPrincipal,
		binding.stopFence?.runnerInstance,
		binding.stopFence?.channelEpoch,
		binding.stopFence?.hostInstanceId,
		binding.stopFence?.terminalEpoch,
	];
}

function candidateFingerprint(
	agent: Agent,
	projectKind: Project["kind"] | undefined,
	permissionMode: "default" | "bypass_approvals",
	launchReferences: readonly (string | undefined)[],
): string {
	return JSON.stringify([
		agent.id,
		agent.provider,
		agent.projectId,
		projectKind,
		agent.worktreePath,
		agent.sessionId,
		agent.sessionKind,
		managedConversationId(agent),
		agent.started,
		agent.credentialId,
		launchReferences,
		permissionMode,
		bindingFingerprint(agent),
	]);
}

/** A legacy root has no final-edge launch identity. These are only candidates
 * whose canonical Agent credential and provider-directory alias are already
 * established by the current store snapshot; Hmux must still prove the exact
 * one before it can identify a writer. */
function verifiedRootLaunchReferences(
	agent: Agent,
	accounts: readonly AccountProfile[],
): readonly (string | undefined)[] {
	const binding = agent.runtimeBinding;
	const credentialId =
		binding?.runtime === "hmux_managed_v1"
			? (binding.credentialId ??
				agent.credentialId ??
				(typeof agent.accountId === "string" ? agent.accountId : undefined))
			: undefined;
	return managedAgentCredentialLaunchReferences(
		agent.provider,
		credentialId,
		accounts,
	);
}

function conversationCandidates(
	state: OwnershipState,
	providerId: Provider,
	conversationId: string,
	excludeAgentId?: string,
	backendProfileId: string = LOCAL_BACKEND_PROFILE,
): ConversationCandidate[] {
	const projects = new Map(
		state.projects.map((project) => [project.id, project]),
	);
	return state.agents
		.flatMap((agent): ConversationCandidate[] => {
			const project = projects.get(agent.projectId);
			if (
				agent.id === excludeAgentId ||
				(agent.runtimeBinding
					? agent.runtimeBinding.source !== "local" ||
						// A terminal here is no holder of a server's conversation.
						(backendProfileId !== LOCAL_BACKEND_PROFILE &&
							agentTargetBackendProfileId(agent, state.projects) !==
								backendProfileId)
					: agentTargetBackendProfileId(agent, state.projects) !==
						backendProfileId) ||
				agent.provider !== providerId ||
				managedConversationId(agent) !== conversationId
			) {
				return [];
			}
			const permissionMode = effectiveAgentPermissionMode(
				agent,
				state.skipPermissions,
			);
			const launchReferences = verifiedRootLaunchReferences(
				agent,
				state.accounts,
			);
			return [
				{
					agent,
					permissionMode,
					launchReferences,
					fingerprint: candidateFingerprint(
						agent,
						project?.kind,
						permissionMode,
						launchReferences,
					),
				},
			];
		})
		.sort((left, right) => left.fingerprint.localeCompare(right.fingerprint));
}

function fingerprints(candidates: readonly ConversationCandidate[]): string[] {
	return candidates.map((candidate) => candidate.fingerprint);
}

function sameFingerprints(
	left: readonly string[],
	right: readonly string[],
): boolean {
	return (
		left.length === right.length &&
		left.every((fingerprint, index) => fingerprint === right[index])
	);
}

function definitivelyAbsent(session: HmuxSessionSummary): boolean {
	return (
		session.lifecycle === "exited" ||
		session.manifestLifecycle === "exited" ||
		session.health === "exited" ||
		session.hostProcessAlive === false
	);
}

function assertNoDurableSuccessor(
	resolution: HmuxManagedRehostResolution,
	binding: Extract<
		Agent["runtimeBinding"],
		{ runtime: "hmux_managed_v1"; source: "local" }
	>,
): void {
	if (resolution.state !== "not_found") {
		const detail =
			resolution.state === "retry_required"
				? `durable successor ${resolution.operationId} is incomplete`
				: "the conversation has a durable successor";
		throw new ManagedConversationOwnershipUnavailableError(detail);
	}
	if (
		resolution.source.sessionId !== binding.sessionId ||
		resolution.source.workspaceId !== binding.workspaceId
	) {
		throw new ManagedConversationOwnershipUnavailableError(
			"successor lookup returned a different source",
		);
	}
}

function assertWriter(
	candidate: ConversationCandidate,
	conversationId: string,
	inspection: HmuxExistingManagedWriterInspection,
	launchReference: string | undefined,
): void {
	const binding = candidate.agent.runtimeBinding;
	if (
		binding?.runtime !== "hmux_managed_v1" ||
		binding.source !== "local" ||
		inspection.session.sessionId !== binding.sessionId ||
		inspection.session.workspaceId !== binding.workspaceId ||
		inspection.session.sessionClass !== "managed" ||
		inspection.session.lifecycle !== "ready" ||
		inspection.session.inputAllowed !== true ||
		!inspection.session.stopFence ||
		inspection.conversationId !== conversationId ||
		inspection.permissionMode !== candidate.permissionMode ||
		inspection.launchReference !== launchReference ||
		(binding.createIdempotencyKey !== undefined &&
			inspection.idempotencyKey !== binding.createIdempotencyKey) ||
		(binding.stopFence !== undefined &&
			!sameHmuxManagedGeneration(
				binding.stopFence,
				inspection.session.stopFence,
			))
	) {
		throw new ManagedConversationOwnershipUnavailableError(
			"exact managed writer changed generation",
		);
	}
}

async function inspectCandidate(
	candidate: ConversationCandidate,
	conversationId: string,
	deps: OwnershipRuntime,
): Promise<"active" | "pending" | "absent"> {
	// No Hmux session writes a Chat agent's conversation, so there is none to
	// prove: the agent that keeps it is its owner.
	if (candidate.agent.interactionProfile?.kind === "structured_protocol") {
		return "active";
	}
	const binding = candidate.agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1" || binding.source !== "local") {
		throw new ManagedConversationOwnershipUnavailableError(
			"owner candidate has no exact local managed identity",
		);
	}
	if (
		candidate.agent.started === false &&
		binding.createIdempotencyKey &&
		!binding.stopFence
	) {
		// A retained create is resumed through its original Hmux ledger key.
		// It is neither a live writer nor permission to register another Agent.
		return "pending";
	}

	assertNoDurableSuccessor(
		await deps.resolveSuccessor(binding.sessionId, binding.workspaceId),
		binding,
	);

	const exact = await deps.inspectSession({
		sessionId: binding.sessionId,
		workspaceId: binding.workspaceId,
	});
	if (!exact || definitivelyAbsent(exact)) {
		assertNoDurableSuccessor(
			await deps.resolveSuccessor(binding.sessionId, binding.workspaceId),
			binding,
		);
		return "absent";
	}
	let writer: HmuxExistingManagedWriterInspection | undefined;
	let firstError: unknown;
	for (const launchReference of candidate.launchReferences) {
		try {
			const inspected = await deps.inspectWriter({
				sessionId: binding.sessionId,
				workspaceId: binding.workspaceId,
				providerId: candidate.agent.provider,
				conversationId,
				cwd: candidate.agent.worktreePath,
				permissionMode: candidate.permissionMode,
				launchReference,
			});
			assertWriter(candidate, conversationId, inspected, launchReference);
			writer = inspected;
			break;
		} catch (error) {
			if (error instanceof ManagedConversationOwnershipUnavailableError) {
				throw error;
			}
			firstError ??= error;
		}
	}
	if (!writer) {
		throw new ManagedConversationOwnershipUnavailableError(
			`exact writer could not be verified: ${String(firstError)}`,
		);
	}
	assertNoDurableSuccessor(
		await deps.resolveSuccessor(binding.sessionId, binding.workspaceId),
		binding,
	);
	return "active";
}

interface OwnershipRequest {
	providerId: Provider;
	conversationId: string;
	/** The backend the choice belongs to. */
	backendProfileId?: string;
	excludeAgentId?: string;
}

async function resolveWithRuntime(
	input: OwnershipRequest,
	deps: OwnershipRuntime,
): Promise<ManagedConversationOwnership> {
	const conversationId = input.conversationId.trim();
	const before = conversationCandidates(
		deps.state(),
		input.providerId,
		conversationId,
		input.excludeAgentId,
		input.backendProfileId,
	);
	const outcomes = await Promise.all(
		before.map((candidate) =>
			inspectCandidate(candidate, conversationId, deps),
		),
	);
	const after = conversationCandidates(
		deps.state(),
		input.providerId,
		conversationId,
		input.excludeAgentId,
		input.backendProfileId,
	);
	if (!sameFingerprints(fingerprints(before), fingerprints(after))) {
		throw new ManagedConversationOwnershipUnavailableError(
			"owner registrations changed during exact inspection",
		);
	}
	const owners = outcomes.flatMap((outcome, index) =>
		outcome !== "absent" ? [{ state: outcome, agent: after[index].agent }] : [],
	);
	if (owners.length > 1) {
		throw new ManagedConversationOwnershipUnavailableError(
			"multiple exact conversation owners are present",
		);
	}
	const owner = owners[0];
	if (owner?.state === "active") return { state: "active", agent: owner.agent };
	const permit: ManagedConversationLaunchPermit = {
		schemaVersion: 1,
		providerId: input.providerId,
		conversationId,
		...(input.backendProfileId
			? { backendProfileId: input.backendProfileId }
			: {}),
		candidateFingerprints: fingerprints(
			after.filter((candidate) => candidate.agent.id !== owner?.agent.id),
		),
	};
	return owner
		? { state: "pending", agent: owner.agent, permit }
		: { state: "vacant", permit };
}

/** How long a choice waits for what a backend knows of its conversation. */
const HOLDERS_TIMEOUT_MS = 5_000;

/** What `read` answers, or undefined when it fails or takes too long. */
async function answerInTime<T>(read: Promise<T>): Promise<T | undefined> {
	let timer: ReturnType<typeof setTimeout> | undefined;
	const late = new Promise<undefined>((resolve) => {
		timer = setTimeout(resolve, HOLDERS_TIMEOUT_MS, undefined);
	});
	try {
		return await Promise.race([read, late]);
	} catch {
		return undefined;
	} finally {
		clearTimeout(timer);
	}
}

/** Whether the terminal of an Agent the backend names is known to have ended.
 * The backend records a stop, not a session that exited by itself. */
async function holderTerminalEnded(
	{ session }: ConversationHolderV1,
	agent: Agent | undefined,
	backendProfileId: string,
	deps: OwnershipRuntime,
): Promise<boolean> {
	// One between two sessions has the conversation all the same.
	if (!session) return false;
	const binding = agent?.runtimeBinding;
	try {
		if (binding?.runtime === "hmux_managed_v1" && binding.source === "ssh") {
			if (binding.sessionId !== session.sessionId) return false;
			const listed = await deps.inspectRemoteSession(binding);
			return listed.session.hostLiveness === "absent";
		}
		if (binding?.source !== "local" && backendProfileId !== LOCAL_BACKEND_PROFILE) {
			return false;
		}
		const exact = await deps.inspectSession(session);
		return !exact || definitivelyAbsent(exact);
	} catch (error) {
		return (
			hmuxStructuredTerminalAttachError(error)?.code === "hmux_session_exited"
		);
	}
}

/** The Agent that the choice's backend says has the conversation, where this
 * window's records don't: a Chat's names its conversation only after a resume
 * or a switch. Undefined when none has it or the backend can't say. */
async function backendHolder(
	input: OwnershipRequest,
	deps: OwnershipRuntime,
): Promise<Agent | undefined> {
	const { providerId, backendProfileId, excludeAgentId } = input;
	if (!backendProfileId) return undefined;
	const conversationId = input.conversationId.trim();
	const answer = await answerInTime(
		deps.readHolders({ providerId, conversationId, backendProfileId }),
	);
	if (!answer) return undefined;
	const { agents, projects } = deps.state();
	const holders = answer.agents
		.filter(({ agentId }) => agentId !== excludeAgentId)
		.map((holder) => {
			const target = resolveBackendAgentTarget(
				agents,
				projects,
				holder.agentId,
				backendProfileId,
			);
			return {
				holder,
				agent: target.kind === "match" ? target.agent : undefined,
			};
		})
		// One that runs goes before one at rest, and one that shows here first.
		.sort(
			(left, right) =>
				Number(left.holder.ended) - Number(right.holder.ended) ||
				Number(!left.agent) - Number(!right.agent),
		);
	for (const { holder, agent } of holders) {
		// A Chat keeps its conversation at rest too: it goes on there.
		if (agent?.interactionProfile?.kind === "structured_protocol") return agent;
		if (holder.ended) continue;
		// Of one it doesn't manage the backend has only a record, which stays
		// after the Agent ended.
		if (
			!holder.session &&
			(await answerInTime(
				deps.isManaged(holder.agentId, answer.routeAuthority),
			)) === false
		) {
			continue;
		}
		const recorded = agent && managedConversationId(agent);
		// Its Host's word here is newer than the backend's record, and the session
		// of a local terminal recorded on this conversation was inspected already.
		if (
			recorded &&
			(recorded !== conversationId ||
				(holder.session && agent.runtimeBinding?.source === "local"))
		) {
			continue;
		}
		if (await holderTerminalEnded(holder, agent, backendProfileId, deps)) {
			continue;
		}
		if (agent) return agent;
		const name = await answerInTime(
			deps.readHolderName(holder.agentId, answer.routeAuthority),
		);
		throw new ManagedConversationUnlistedHolderError(
			holder.agentId,
			backendProfileId,
			name ?? holder.agentId,
		);
	}
	return undefined;
}

/** Resolve conversation registrations. Hmux proves live writers; an unfinished
 * registration may only continue its existing create identity. Where the
 * window's records name no owner, `backendProfileId`, the backend the choice
 * belongs to, is asked once; without it none is. */
export async function resolveManagedConversationOwnership(
	input: OwnershipRequest,
): Promise<ManagedConversationOwnership> {
	const recorded = await resolveWithRuntime(input, runtime);
	if (recorded.state === "active") return recorded;
	const agent = await backendHolder(input, runtime);
	// An unfinished start of its own goes on.
	return agent &&
		!(recorded.state === "pending" && recorded.agent.id === agent.id)
		? { state: "active", agent }
		: recorded;
}

/** The other Agent that holds a conversation chosen for `agent`, which would
 * go on with it itself. Undefined when none is known to: its own resume then
 * finds out, as it does where no backend runs `agent`. */
export async function otherConversationHolder(
	agent: Agent,
	conversationId: string,
): Promise<Agent | undefined> {
	const backendProfileId = agentTargetBackendProfileId(
		agent,
		runtime.state().projects,
	);
	if (!backendProfileId) return undefined;
	const request = {
		providerId: agent.provider,
		conversationId,
		backendProfileId,
		excludeAgentId: agent.id,
	};
	const recorded = await resolveWithRuntime(request, runtime).catch(
		(error: unknown) => {
			if (error instanceof ManagedConversationOwnershipUnavailableError) {
				return undefined;
			}
			throw error;
		},
	);
	return recorded?.state === "active"
		? recorded.agent
		: backendHolder(request, runtime);
}

export function assertManagedConversationLaunchPermit(
	permit: ManagedConversationLaunchPermit,
	state: OwnershipState,
): void {
	const current = fingerprints(
		conversationCandidates(
			state,
			permit.providerId,
			permit.conversationId,
			undefined,
			permit.backendProfileId,
		),
	);
	if (!sameFingerprints(permit.candidateFingerprints, current)) {
		throw new ManagedConversationOwnershipUnavailableError(
			"owner registrations changed before launch staging",
		);
	}
}

/** Re-run exact liveness after provider preflight and immediately before Hmux
 * create. The transaction's own staged Agent is excluded; every source
 * candidate must still be the same conclusively absent identity. */
export async function revalidateManagedConversationLaunchPermit(
	permit: ManagedConversationLaunchPermit,
	transactionAgentId: string,
): Promise<void> {
	const resolution = await resolveWithRuntime(
		{
			providerId: permit.providerId,
			conversationId: permit.conversationId,
			backendProfileId: permit.backendProfileId,
			excludeAgentId: transactionAgentId,
		},
		runtime,
	);
	if (
		resolution.state !== "vacant" ||
		!sameFingerprints(
			permit.candidateFingerprints,
			resolution.permit.candidateFingerprints,
		)
	) {
		throw new ManagedConversationOwnershipUnavailableError(
			"an exact conversation owner became live before create",
		);
	}
}
