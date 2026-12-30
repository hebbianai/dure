// The read every explicit runtime action starts from: the backend's settled
// view of one agent, checked against the conversation and the route the
// action was asked from, with the checkpoint that later steps repeat before
// they change anything.

import {
	EXPLICIT_RUNTIME_INSPECTION_LIMIT,
	observeRuntimeConvergence,
} from "@/lib/agents/agentRuntimeConvergence";
import type { AgentRuntimeLaunchPresentation } from "@/lib/agents/agentRuntimeLaunchPresentation";
import { agentRuntimeTransitionRoute } from "@/lib/agents/agentRuntimeProfileSwitch";
import { inspectSelectedAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionRecovery";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import {
	backendNamedWithoutProject,
	getAgentRuntimeRouteKey,
	resolveTargetAgent,
	validateAgentRuntimeProjection,
} from "@/lib/agents/agentRuntimeTransitionTarget";
import {
	createDureAgentRuntimeClient,
	type DureAgentRuntimeInspectResultV1,
	type DureAgentRuntimeProjectionContextV1,
	type DureAgentRuntimeProjectionInspectResultV1,
	type DureAgentRuntimeTransitionIntentV1,
} from "@/lib/ipc/dureAgentRuntime";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { adoptCurrentManagedAgentCheckpoint } from "@/lib/sessions/managed/managedAgentCheckpointBinding";
import { hmuxPaneConversationId } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";

type AgentRuntimeInspection = (
	| DureAgentRuntimeInspectResultV1
	| DureAgentRuntimeProjectionInspectResultV1
) & {
	readonly projectionContext?: DureAgentRuntimeProjectionContextV1;
};
type AdmittedAgentRuntimeInspection = Extract<
	AgentRuntimeInspection,
	{ state: "transitioning" }
> & { stage: "admitted" };
type SettledAgentRuntimeInspection = Exclude<
	AgentRuntimeInspection,
	{ state: "transitioning" }
>;
type ActionableAgentRuntimeInspection =
	| Extract<AgentRuntimeInspection, { state: "stable" | "repair_required" }>
	| RestartableClosedAgentRuntimeInspection
	| AdmittedAgentRuntimeInspection;

type ClosedAgentRuntimeInspection = Extract<
	AgentRuntimeInspection,
	{ state: "closed" }
>;
type RestartableClosedAgentRuntimeInspection = ClosedAgentRuntimeInspection & {
	stage: "stopped";
	source: NonNullable<ClosedAgentRuntimeInspection["source"]>;
};

/** A stopped close that names its source is the source of an explicit
 * successor, unless Agent removal owns the close: the backend keeps that one
 * as a permanent fence (`agentRuntimeRestartableClosedSource`). */
export function isRestartableClosedObservation(
	observation: AgentRuntimeInspection,
): observation is RestartableClosedAgentRuntimeInspection {
	return (
		observation.state === "closed" &&
		observation.stage === "stopped" &&
		observation.closedBy !== "agent_removal" &&
		observation.source !== undefined
	);
}

export function runtimeMutationSource(
	observation: ActionableAgentRuntimeInspection,
	transitionIntent: DureAgentRuntimeTransitionIntentV1 | undefined,
) {
	if (observation.state === "stable") {
		return {
			selectionRevision: observation.selectionRevision,
			interactionProfile: observation.interactionProfile,
			launchSelection: observation.launchSelection,
		};
	}
	if (observation.state === "closed") return observation.source;
	if (transitionIntent) {
		return {
			selectionRevision: transitionIntent.sourceSelectionRevision,
			interactionProfile: transitionIntent.sourceInteractionProfile,
			launchSelection: transitionIntent.sourceLaunchSelection,
		};
	}
	throw new Error("client_agent_runtime_transition_unavailable");
}

export async function observeAgentRuntimeAction(
	agentId: string,
	assertConversation: (observed: string | null | undefined) => void,
	rehostConvergence: Promise<unknown>,
	backendProfileId?: string,
): Promise<{
	client: ReturnType<typeof createDureAgentRuntimeClient>;
	observation: ActionableAgentRuntimeInspection;
	checkpoint: () => void;
	assertSelectedAuthority?: () => Promise<void>;
	projectionContext?: DureAgentRuntimeProjectionContextV1;
	sourcePresentation?: AgentRuntimeLaunchPresentation;
}> {
	const state = useStore.getState();
	const agent = resolveTargetAgent(agentId, backendProfileId);
	const project = state.projects.find(
		(candidate) => candidate.id === agent.projectId,
	);
	const { profileId: namedProfileId, assertStillNamed } =
		backendNamedWithoutProject(agent);
	const assertCurrentConversation = (observed?: AgentRuntimeInspection) => {
		const current = resolveTargetAgent(agentId, backendProfileId);
		assertStillNamed(current, observed);
		assertConversation(
			hmuxPaneConversationId(current.runtimeBinding) ?? current.conversationId,
		);
	};
	assertCurrentConversation();
	const route = agentRuntimeTransitionRoute(agent, project);
	const initialRouteKey = route?.key;
	const selectedClient = route
		? createDureAgentRuntimeClient({ profileId: route.backendProfileId })
		: undefined;
	let projectionAuthority: AgentRuntimeInspection["routeAuthority"] | undefined;
	let admittedObservation: AdmittedAgentRuntimeInspection | undefined;
	const inspect = async (): Promise<AgentRuntimeInspection> => {
		let observed: AgentRuntimeInspection;
		if (selectedClient) {
			observed = await selectedClient.inspect(agentId);
		} else if (!projectionAuthority && namedProfileId === undefined) {
			observed = await inspectSelectedAgentRuntimeProjection(agentId);
		} else {
			observed = await inspectSelectedAgentRuntimeProjection(agentId, {
				backendProfileId: namedProfileId,
				expectedRouteAuthority: projectionAuthority,
			});
		}
		projectionAuthority ??= observed.routeAuthority;
		admittedObservation =
			observed.state === "transitioning" && observed.stage === "admitted"
				? (observed as AdmittedAgentRuntimeInspection)
				: undefined;
		return observed;
	};
	const observeActionableState = async (): Promise<
		SettledAgentRuntimeInspection | AdmittedAgentRuntimeInspection | undefined
	> => {
		admittedObservation = undefined;
		const settled = await observeRuntimeConvergence({ inspect }, agentId, {
			maxInspections: EXPLICIT_RUNTIME_INSPECTION_LIMIT,
		});
		return settled ?? admittedObservation;
	};
	let observation = await observeActionableState();
	if (!observation) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	// A fresh native launch can learn its conversation after registration. Reuse
	// exact checkpoint admission on this explicit action; ordinary reads stay
	// probe-free, and only the backend may publish the newly observed identity.
	if (
		observation.state === "unmanaged" ||
		(observation.state === "stable" &&
			observation.interactionProfile === "native_cli" &&
			observation.providerConversationRef === null &&
			(hmuxPaneConversationId(agent.runtimeBinding) ?? agent.conversationId) !==
				undefined)
	) {
		// Reuse the settled attempt, including its exact failure. This does not
		// query Hmux again or replace an authoritative backend runtime decision.
		if (observation.state === "unmanaged") await rehostConvergence;
		assertCurrentConversation(observation);
		await adoptCurrentManagedAgentCheckpoint(
			agentId,
			observation.routeAuthority,
		);
		observation = await observeActionableState();
		if (!observation) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
	}
	if (
		observation.state !== "stable" &&
		observation.state !== "repair_required" &&
		!isRestartableClosedObservation(observation) &&
		!(observation.state === "transitioning" && observation.stage === "admitted")
	) {
		throw new Error("client_agent_runtime_transition_unavailable");
	}
	const actionableObservation = observation;
	validateAgentRuntimeProjection(
		agentId,
		actionableObservation,
		backendProfileId,
	);
	const projectionContext = actionableObservation.projectionContext;
	// The person asked this of an agent that has moved to another provider since
	// (#2857): its login, model or mode may mean something else there. The store
	// hears of a running agent's move from its own reads, and they can choose
	// again. It never does of a stopped one's, which starts as the backend has it.
	if (
		actionableObservation.state === "stable" &&
		projectionContext &&
		projectionContext.agent.providerId !== agent.provider
	) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	const routeLessAction = !route && projectionContext !== undefined;
	const assertCurrentSelectedAuthority = async () => {
		const selectedAuthority =
			await resolveSelectedDureBackendRouteAuthority(namedProfileId);
		if (
			!sameDureBackendRouteAuthority(
				selectedAuthority,
				actionableObservation.routeAuthority,
			)
		) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
	};
	let sourcePresentation: AgentRuntimeLaunchPresentation | undefined;
	if (actionableObservation.state === "stable") {
		if (routeLessAction) {
			if (
				getAgentRuntimeRouteKey(agentId, backendProfileId) !== initialRouteKey
			) {
				throw new Error("client_agent_runtime_transition_conflict");
			}
			await assertCurrentSelectedAuthority();
			if (
				getAgentRuntimeRouteKey(agentId, backendProfileId) !== initialRouteKey
			) {
				throw new Error("client_agent_runtime_transition_conflict");
			}
			validateAgentRuntimeProjection(
				agentId,
				actionableObservation,
				backendProfileId,
			);
		}
		assertCurrentConversation();
		assertConversation(actionableObservation.providerConversationRef);
		sourcePresentation =
			backendProfileId === undefined
				? projectAgentRuntimeTransition(agentId, actionableObservation)
				: projectAgentRuntimeTransition(
						agentId,
						actionableObservation,
						backendProfileId,
					);
		// A late committed observation can converge, but cannot authorize a new
		// mutation from a source older than the projector's current selection.
		if (
			sourcePresentation.selectionRevision >
			actionableObservation.selectionRevision
		) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
	}
	const routeKey = getAgentRuntimeRouteKey(agentId, backendProfileId);
	if (!routeKey && !projectionContext) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	const checkpoint = () => {
		assertCurrentConversation();
		const currentRouteKey = getAgentRuntimeRouteKey(agentId, backendProfileId);
		if (routeKey) {
			if (currentRouteKey !== routeKey) {
				throw new Error("client_agent_runtime_transition_conflict");
			}
			return;
		}
		if (currentRouteKey !== undefined) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
		validateAgentRuntimeProjection(
			agentId,
			actionableObservation,
			backendProfileId,
		);
	};
	const assertSelectedAuthority = routeLessAction
		? async () => {
				checkpoint();
				await assertCurrentSelectedAuthority();
				checkpoint();
			}
		: undefined;
	return {
		client: createDureAgentRuntimeClient({
			profileId: actionableObservation.backendProfileId,
		}),
		observation: actionableObservation,
		checkpoint,
		...(assertSelectedAuthority ? { assertSelectedAuthority } : {}),
		...(projectionContext ? { projectionContext } : {}),
		...(sourcePresentation ? { sourcePresentation } : {}),
	};
}
