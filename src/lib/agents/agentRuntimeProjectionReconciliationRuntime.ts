import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { observeRuntimeConvergence } from "@/lib/agents/agentRuntimeConvergence";
import {
	exactCensusSession,
	hasPositiveAgentRuntimeObservation,
	isExitedHmuxSession,
} from "@/lib/agents/agentRuntimeLiveness";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { agentRuntimeTransitionRoute, resolveAgentRuntimeProjectionProject } from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	type AgentRuntimeProjectionInspectionSourceV1,
	inspectAgentRuntimeProjection,
} from "@/lib/agents/agentRuntimeProjectionInspection";
import {
	projectAgentRuntimeAtRest,
	projectAgentRuntimeTransition,
} from "@/lib/agents/agentRuntimeStoreProjector";
import { observeAgentRuntimeRepair } from "@/lib/agents/agentRuntimeTransitionAction";
import { convergeUnmanagedAgentSuccessor } from "@/lib/agents/agentRuntimeUnmanagedSuccessor";
import { subscribeHmuxControlPlaneCensus } from "@/lib/hmux/identity/hmuxControlPlaneCensusFeed";
import {
	HMUX_MANAGED_GENERATION_FIELDS,
	sameHmuxManagedGeneration,
} from "@/lib/hmux/identity/hmuxManagedGeneration";
import type { HmuxControlPlaneCensus, HmuxSessionSummary } from "@/lib/ipc";
import type {
	AgentRuntimeAtRestV1,
	DureAgentRuntimeInspectResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import { assertExactDureBackendProjectTarget, sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { createKeyedConcurrencyLimit } from "@/lib/scheduling/keyedConcurrencyLimit";
import { useStore } from "@/store";
import type { Agent } from "@/types";

type StoreSnapshot = ReturnType<typeof useStore.getState>;
type StableRuntimeProjection = Extract<
	DureAgentRuntimeInspectResultV1,
	{ state: "stable" }
>;

/** Who saw the evidence. Hmux sees a source retire before another client
 * publishes its successor, so a read that leaves the source in place is read
 * again. The backend announces a change only once it committed, so one read
 * settles its evidence. */
type AgentRuntimeProjectionEvidenceOrigin = "hmux" | "backend";

export interface AgentRuntimeProjectionRefreshHintV1 {
	readonly agentId: string;
	readonly backendProfileId?: string;
	/** Replaceable evidence identity. Equal evidence for the same exact source
	 * is handled once, after its rereads; a later source generation receives a
	 * new lease. */
	readonly evidence: string;
	readonly origin: AgentRuntimeProjectionEvidenceOrigin;
}

export interface AgentRuntimeProjectionReconciler {
	request(hint: AgentRuntimeProjectionRefreshHintV1): void;
	stop(): void;
}

interface ProjectionSource extends AgentRuntimeProjectionInspectionSourceV1 {
	readonly key: string;
}

interface ActiveReconciliation {
	readonly hint: AgentRuntimeProjectionRefreshHintV1;
	pending?: AgentRuntimeProjectionRefreshHintV1;
	/** Set while the next read of the same evidence waits; no read is in flight. */
	reread?: ReturnType<typeof setTimeout>;
}

/** What one backend read did with the suspect source.
 * - `settled`: projected, adopted, or nothing for this window to change.
 * - `unchanged`: the backend still names the source this window shows.
 * - `pending`: the backend is still transitioning, or a successor is pending.
 * - `failed`: the read itself failed, such as a busy backend or transport.
 * A final `settled` or `unchanged` handles the evidence; a final `pending` or
 * `failed` leaves it unhandled so equal evidence can ask again. */
type ReconciliationRead = "settled" | "unchanged" | "pending" | "failed";

interface HandledEvidence {
	readonly sourceKey: string;
	readonly evidence: string;
}

interface AgentRuntimeProjectionReconciliationDependencies {
	subscribeCensus(
		listener: (census: HmuxControlPlaneCensus) => void,
	): () => void;
	snapshot(): StoreSnapshot;
	inspect(
		source: AgentRuntimeProjectionInspectionSourceV1,
	): Promise<DureAgentRuntimeInspectResultV1>;
	project(agentId: string, projection: StableRuntimeProjection): void;
	/** The change the backend keeps for the agent's rest, where the read
	 * changes nothing else this window shows (#3902), with what the read
	 * says the agent runs with. */
	projectAtRest(
		agentId: string,
		atRest: AgentRuntimeAtRestV1 | undefined,
		backendProfileId: string,
		runsWith?: StableRuntimeProjection,
	): void;
	convergeUnmanaged: typeof convergeUnmanagedAgentSuccessor;
	warn(error: unknown): void;
}

const defaultDependencies: AgentRuntimeProjectionReconciliationDependencies = {
	subscribeCensus: subscribeHmuxControlPlaneCensus,
	snapshot: () => useStore.getState(),
	inspect: inspectAgentRuntimeProjection,
	project: projectAgentRuntimeTransition,
	projectAtRest: projectAgentRuntimeAtRest,
	convergeUnmanaged: convergeUnmanagedAgentSuccessor,
	warn: (error) =>
		console.warn("[agent runtime projection reconciliation]", error),
};

const PASSIVE_RUNTIME_INSPECTION_LIMIT = 8;
/** Reads of one backend profile in flight at once. A resync asks for every
 * Agent of a backend; the backend admits only a few requests at a time and
 * an SSH profile opens a connection per overlapping read. */
const PROFILE_READ_LIMIT = 4;
/** Waits before each reread of an unsettled read: about 60 s in all. */
const UNSETTLED_REREAD_DELAYS_MS = [1_000, 2_000, 4_000, 8_000, 15_000, 30_000];
/** Which reads are read again, by who saw the evidence. Another client
 * publishes a native rehost only after the source Host exited and the
 * replacement launched (the CLI's `dure hmux rehost`), so a read on Hmux's
 * evidence can still name the retired source; a failed one is asked again by
 * Hmux's next evidence. A backend announcement follows its commit, so its
 * answer is final, but it is sent once: a read that failed is read again. */
const REREAD_OUTCOMES: Record<
	AgentRuntimeProjectionEvidenceOrigin,
	ReadonlySet<ReconciliationRead>
> = {
	hmux: new Set(["unchanged", "pending"]),
	backend: new Set(["failed"]),
};

function targetAgent(
	snapshot: StoreSnapshot,
	{ agentId, backendProfileId }: { agentId: string; backendProfileId?: string },
): Agent | undefined {
	const target = resolveBackendAgentTarget(
		snapshot.agents, snapshot.projects, agentId, backendProfileId,
	);
	return target.kind === "match" ? target.agent : undefined;
}

/** The backend profile whose runtime this reconciler reads for an Agent;
 * `undefined` for an Agent it does not reconcile. */
export function reconciledAgentBackendProfile(
	snapshot: Pick<StoreSnapshot, "projects">,
	agent: Agent,
): string | undefined {
	return sourceOf(snapshot, agent)?.backendProfileId;
}

function sourceOf(
	snapshot: Pick<StoreSnapshot, "projects">,
	agent: Agent,
): ProjectionSource | undefined {
	const project = snapshot.projects.find(
		(candidate) => candidate.id === agent.projectId,
	);
	const route = agentRuntimeTransitionRoute(agent, project);
	if (!route) return undefined;
	return {
		agentId: agent.id,
		backendProfileId: route.backendProfileId,
		key: `${route.key}\0${agentRuntimePresentationOwnerKey(agent)}`,
	};
}

function retiredLocalSourceEvidence(
	snapshot: StoreSnapshot,
	agent: Agent,
	sessions: readonly HmuxSessionSummary[],
): string | undefined {
	const binding = agent.runtimeBinding;
	if (
		agent.interactionProfile !== undefined ||
		binding?.runtime !== "hmux_managed_v1" ||
		binding.source !== "local"
	) {
		return undefined;
	}
	if (agent.sessionId !== binding.sessionId) {
		return JSON.stringify(["agent_session_replaced", binding.sessionId]);
	}
	const session = exactCensusSession(sessions, binding);
	if (!session) {
		if (
			hasPositiveAgentRuntimeObservation({
				agent,
				agentActivity: snapshot.agentActivity,
				sessionAgentRuntimeState: snapshot.sessionAgentRuntimeState,
			})
		) {
			return undefined;
		}
		return JSON.stringify([
			"session_absent",
			binding.sessionId,
			liveWorkspaceSessionIds(binding, sessions),
		]);
	}
	const generationChanged =
		session.health === "generation_changed" ||
		(binding.stopFence !== undefined &&
			session.terminalEpoch !== binding.stopFence.terminalEpoch) ||
		(binding.stopFence !== undefined &&
			session.stopFence !== undefined &&
			!sameHmuxManagedGeneration(binding.stopFence, session.stopFence));
	if (
		!isExitedHmuxSession(session) &&
		session.lifecycle === "ready" &&
		session.sessionClass !== "standalone" &&
		session.hostProcessAlive !== false &&
		!generationChanged
	) {
		return undefined;
	}
	return JSON.stringify([
		"session_retired",
		session.sessionId,
		session.terminalEpoch,
		session.sessionClass ?? null,
		session.lifecycle,
		session.manifestLifecycle ?? null,
		session.health ?? null,
		session.hostProcessAlive ?? null,
		session.inputAllowed ?? null,
		session.outputSeq,
		session.stopFence
			? HMUX_MANAGED_GENERATION_FIELDS.map(
					(field) => session.stopFence?.[field] ?? null,
				)
			: null,
		liveWorkspaceSessionIds(binding, sessions),
	]);
}

/** Another client (the CLI's runtime wake, a rehost elsewhere) can start the
 * Agent on a new root in the same runtime workspace without notifying this
 * window. A new live session there is fresh evidence to re-read the backend. */
function liveWorkspaceSessionIds(
	binding: { sessionId: string; workspaceId: string },
	sessions: readonly HmuxSessionSummary[],
): string[] {
	return sessions
		.filter(
			(session) =>
				session.workspaceId === binding.workspaceId &&
				session.sessionId !== binding.sessionId &&
				session.sessionClass !== "standalone" &&
				session.lifecycle === "ready" &&
				!isExitedHmuxSession(session),
		)
		.map((session) => session.sessionId)
		.sort();
}

function assertCurrentProjectionTarget(
	snapshot: StoreSnapshot,
	source: ProjectionSource,
	projection: Extract<DureAgentRuntimeInspectResultV1, { state: "stable" | "unmanaged" }>,
): void {
	const agent = targetAgent(snapshot, source);
	const project = snapshot.projects.find((candidate) => candidate.id === agent?.projectId) ??
		(agent && projection.state === "stable" && projection.projectionContext
			? resolveAgentRuntimeProjectionProject(agent, snapshot.projects, projection.projectionContext,
				projection.routeAuthority, snapshot.sshHosts)
			: undefined);
	if (
		!agent ||
		!project ||
		sourceOf(snapshot, agent)?.key !== source.key ||
		projection.routeAuthority.profileId !== source.backendProfileId
	) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	assertExactDureBackendProjectTarget(
		projection.routeAuthority,
		project,
		snapshot.sshHosts,
		(code, message) => {
			throw new Error(`${code}: ${message}`);
		},
	);
}

function isCurrentNativeProjection(
	snapshot: StoreSnapshot,
	source: ProjectionSource,
	projection: StableRuntimeProjection,
): boolean {
	if (projection.interactionProfile !== "native_cli") return false;
	const agent = targetAgent(snapshot, source);
	const binding = agent?.runtimeBinding;
	const notice = snapshot.sessionScheduleNotices?.[projection.sessionId]?.[projection.backendProfileId];
	return (
		notice?.revision === projection.scheduleNotice?.revision &&
		(!notice || (notice.selectionRevision === projection.selectionRevision &&
			sameDureBackendRouteAuthority(notice.routeAuthority, projection.routeAuthority) &&
			!!agent && notice.ownerKey === agentRuntimePresentationOwnerKey(agent))) &&
		agent?.sessionId === projection.sessionId &&
		binding?.runtime === "hmux_managed_v1" &&
		binding.sessionId === projection.sessionId &&
		binding.workspaceId === projection.workspaceId &&
		(projection.launchIdempotencyKey === null ||
			binding.createIdempotencyKey === projection.launchIdempotencyKey) &&
		sameHmuxManagedGeneration(binding.stopFence, projection.stopFence)
	);
}

/** Reconciles native sources Hmux proved suspect and any managed agent the
 * backend announced changed. Neither chooses Chat or Terminal here: Hmux's complete
 * census and semantic observer, and the backend's runtime change feed,
 * schedule an inspection. An unmanaged backend can adopt an already completed
 * Hmux successor; it cannot launch a replacement. Existing backend state
 * remains authoritative and uses the shared store projector. Reads of one
 * backend profile wait their turn; an unsettled read is read again on a
 * bounded schedule, as `REREAD_OUTCOMES` says for its evidence. */
export function installAgentRuntimeProjectionReconciliationRuntime(
	dependencies: AgentRuntimeProjectionReconciliationDependencies = defaultDependencies,
): AgentRuntimeProjectionReconciler {
	let disposed = false;
	const active = new Map<string, ActiveReconciliation>();
	const handledEvidence = new Map<string, HandledEvidence>();
	const profileReads = createKeyedConcurrencyLimit(PROFILE_READ_LIMIT);

	const isCurrent = (source: ProjectionSource) => {
		if (disposed) return false;
		const snapshot = dependencies.snapshot();
		const agent = targetAgent(snapshot, source);
		return !!agent && sourceOf(snapshot, agent)?.key === source.key;
	};

	const readOnce = async (
		source: ProjectionSource,
	): Promise<ReconciliationRead> => {
		const { agentId, backendProfileId } = source;
		// A writer can take or release the conversation without settling the
		// wake. An open Chat needs the first notice as well as later changes.
		const inspect = async () => {
			const before = dependencies.snapshot();
			const notice = before.agentRuntimeRepair[agentId];
			const current = await dependencies.inspect(source);
			if (
				current.state !== "stable" &&
				((current.state === "transitioning" && current.conversationHolderSessionId) ||
					(current.state === "closed" && current.supersededBy) ||
					(notice && !("failureKind" in notice))) &&
				current.agentId === agentId &&
				current.backendProfileId === backendProfileId &&
				(!notice || notice.routeAuthority.profileId === backendProfileId) &&
				isCurrent(source)
			) {
				const snapshot = dependencies.snapshot();
				const agent = targetAgent(snapshot, source);
				if (
					agent?.interactionProfile?.kind === "structured_protocol" &&
					agent === snapshot.agents.find((candidate) => candidate.id === agentId) &&
					snapshot.agentRuntimeRepair[agentId] === notice
				)
					observeAgentRuntimeRepair(agentId, current);
			}
			return current;
		};
		const observation = await observeRuntimeConvergence(
			{ inspect },
			source.agentId,
			{
				maxInspections: PASSIVE_RUNTIME_INSPECTION_LIMIT,
				shouldContinue: () => isCurrent(source),
			},
		);
		if (!observation || !isCurrent(source)) return "pending";
		if (observation.state === "unmanaged") {
			// Only a native source can have an Hmux successor to adopt.
			if (targetAgent(dependencies.snapshot(), source)?.interactionProfile)
				return "settled";
			assertCurrentProjectionTarget(
				dependencies.snapshot(),
				source,
				observation,
			);
			return (await dependencies.convergeUnmanaged(source, observation, () =>
				isCurrent(source),
			))
				? "settled"
				: "pending";
		}
		if (observation.state !== "stable") {
			// A stop and a removal delete the change that waited.
			if (observation.state === "closed") {
				dependencies.projectAtRest(
					source.agentId,
					undefined,
					source.backendProfileId,
				);
			}
			return "settled";
		}
		const snapshot = dependencies.snapshot();
		assertCurrentProjectionTarget(snapshot, source, observation);
		if (isCurrentNativeProjection(snapshot, source, observation)) {
			// The same runtime, and what it keeps for its rest may have changed.
			dependencies.projectAtRest(
				source.agentId,
				observation.atRest,
				source.backendProfileId,
				observation,
			);
			// Only a known restart replaces the retired Host's usual bounded
			// checks with the backend announcement on publication or expiry.
			return observation.pendingNativeRehost?.state === "applying" ? "settled" : "unchanged";
		}
		dependencies.project(source.agentId, observation);
		return "settled";
	};

	const finish = (
		source: ProjectionSource,
		reconciliation: ActiveReconciliation,
	) => {
		if (active.get(source.key) === reconciliation) active.delete(source.key);
		if (reconciliation.pending && isCurrent(source)) {
			request(reconciliation.pending);
		}
	};

	const readUntilSettled = (
		source: ProjectionSource,
		reconciliation: ActiveReconciliation,
		attempt: number,
	) => {
		let failure: unknown;
		void profileReads(source.backendProfileId, () => readOnce(source))
			.catch((error): ReconciliationRead => {
				failure = error;
				return "failed";
			})
			.then((outcome) => {
				if (active.get(source.key) !== reconciliation) return;
				const delay = UNSETTLED_REREAD_DELAYS_MS[attempt];
				if (
					REREAD_OUTCOMES[reconciliation.hint.origin].has(outcome) &&
					delay !== undefined &&
					reconciliation.pending === undefined &&
					isCurrent(source)
				) {
					reconciliation.reread = globalThis.setTimeout(() => {
						reconciliation.reread = undefined;
						if (isCurrent(source)) {
							readUntilSettled(source, reconciliation, attempt + 1);
						} else {
							finish(source, reconciliation);
						}
					}, delay);
					return;
				}
				if (outcome === "failed") {
					if (isCurrent(source)) dependencies.warn(failure);
				} else if (outcome !== "pending") {
					handledEvidence.set(source.agentId, {
						sourceKey: source.key,
						evidence: reconciliation.hint.evidence,
					});
				}
				finish(source, reconciliation);
			});
	};

	const request = (hint: AgentRuntimeProjectionRefreshHintV1) => {
		if (disposed) return;
		const snapshot = dependencies.snapshot();
		const agent = targetAgent(snapshot, hint);
		if (!agent || (hint.origin === "hmux" && agent.interactionProfile)) return;
		const source = sourceOf(snapshot, agent);
		const handled = handledEvidence.get(hint.agentId);
		if (
			!source ||
			(handled?.sourceKey === source.key && handled.evidence === hint.evidence)
		) {
			return;
		}
		const existing = active.get(source.key);
		if (existing) {
			if (existing.hint.evidence === hint.evidence) return;
			if (existing.reread === undefined) {
				existing.pending = hint;
				return;
			}
			// Newer evidence is read now and takes over the waiting schedule.
			globalThis.clearTimeout(existing.reread);
			active.delete(source.key);
		}
		const reconciliation: ActiveReconciliation = { hint };
		active.set(source.key, reconciliation);
		readUntilSettled(source, reconciliation, 0);
	};

	const stopCensus = dependencies.subscribeCensus((census) => {
		const snapshot = dependencies.snapshot();
		const agents = snapshot.agents;
		const currentAgentIds = new Set(agents.map((agent) => agent.id));
		for (const agentId of handledEvidence.keys()) {
			if (!currentAgentIds.has(agentId)) handledEvidence.delete(agentId);
		}
		for (const agent of agents) {
			const evidence = retiredLocalSourceEvidence(
				snapshot,
				agent,
				census.sessions,
			);
			if (evidence) request({ agentId: agent.id, evidence, origin: "hmux" });
		}
	});

	return {
		request,
		stop: () => {
			if (disposed) return;
			disposed = true;
			stopCensus();
			for (const reconciliation of active.values()) {
				globalThis.clearTimeout(reconciliation.reread);
			}
			active.clear();
			handledEvidence.clear();
		},
	};
}
