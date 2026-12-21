import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import {
	observeRuntimeChange,
	observeRuntimeConvergence,
	sendOnceMoreForANewLogin,
} from "@/lib/agents/agentRuntimeConvergence";
import {
	type AgentRuntimeCredentialAction,
	resolveAgentRuntimeCredentialPreparation,
} from "@/lib/agents/agentRuntimeCredentialSwitch";
import type { AgentRuntimeLaunchPresentation } from "@/lib/agents/agentRuntimeLaunchPresentation";
import {
	type AgentRuntimeLaunchSelectionUpdateV1,
	resolveAgentRuntimeLaunchSelectionUpdate,
} from "@/lib/agents/agentRuntimeLaunchSelection";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import {
	agentRuntimeTransitionRoute,
	assertAgentRuntimeProjectionContext,
	resolveAgentRuntimeProjectionProject,
	withAgentRuntimeProjectionContext,
} from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	inspectSelectedAgentRuntimeProjection,
	inspectStructuredAgentRuntimeProjection,
} from "@/lib/agents/agentRuntimeProjectionRecovery";
import {
	type AgentRuntimeRepair,
	agentRuntimeRepair,
	agentRuntimeRepairChange,
} from "@/lib/agents/agentRuntimeRepair";
import { createAgentRuntimeRepairCredentialPreparation } from "@/lib/agents/agentRuntimeRepairCredentialPreparation";
import {
	type AgentRuntimeRepairExecutionTargetV1,
	agentRuntimeRepairExecutionTarget,
	agentRuntimeReplacementResultMatches,
	type PreparedAgentRuntimeReplacementTargetV1,
	resolveAgentRuntimeReplacementTarget,
} from "@/lib/agents/agentRuntimeReplacementTarget";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import { createStructuredAgentRuntimeProjectionRecovery } from "@/lib/agents/agentRuntimeStructuredProjectionRecovery";
import type { AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	createDureAgentRuntimeClient,
	type DureAgentRuntimeInspectResultV1,
	type DureAgentRuntimeLaunchSelectionTargetV1,
	type DureAgentRuntimeProjectionContextV1,
	type DureAgentRuntimeProjectionInspectResultV1,
	type DureAgentRuntimeRepairIntentV1,
	DureAgentRuntimeSourceActiveError,
	type DureAgentRuntimeSourceStopPolicyV1,
	type DureAgentRuntimeTransitionIntentV1,
	type DureAgentRuntimeTransitionResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import {
	assertDureBackendRouteAuthority,
	resolveSelectedDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackend";
import {
	type DureBackendRouteAuthorityV1,
	sameDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackendRoute";
import { adoptCurrentManagedAgentCheckpoint } from "@/lib/sessions/managed/managedAgentCheckpointBinding";
import { convergeManagedAgentRehost } from "@/lib/sessions/managed/managedAgentRehostConvergence";
import { hmuxPaneConversationId } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";
import { agentRuntimeSelectionChange } from "../../../cli/lib/contracts/agent-runtime.mjs";

export interface AgentRuntimeTransitionRequest {
	agentId: string;
	/** Owning backend profile (`local` or remote profile id) when known, so an
	 * agent ID shared across two backends targets only this one. */
	backendProfileId?: string;
	targetInteractionProfile: "preserve" | "native_cli" | "structured_protocol";
	targetExecutionProfile?: AgentExecutionProfileV1;
	sourceStopPolicy?: DureAgentRuntimeSourceStopPolicyV1;
	expectedSourceRevision?: number;
	expectedConversationId?: string;
	/** Restrict recovery to the exact operation the user reviewed. */
	expectedOperationId?: string;
	expectedRouteAuthority?: DureBackendRouteAuthorityV1;
	targetLaunchSelection?: DureAgentRuntimeLaunchSelectionTargetV1;
	targetLaunchSelectionUpdate?: AgentRuntimeLaunchSelectionUpdateV1;
	credentialAction?: AgentRuntimeCredentialAction;
	/** The person agreed that the accounts share their conversations. */
	shareConversations?: true;
	/** Recheck a queued UI request after preparation, immediately before dispatch. */
	beforeTransition?(): void;
}

export interface AgentRuntimeTransitionObserver {
	onSourceProjection?(source: AgentRuntimeLaunchPresentation): void;
}

/** Executes one explicit runtime mutation against the backend-owned revision.
 * Every UI surface calls this action and observes the one atomic store
 * projection written from its backend receipt. A change that names a login
 * prepares it anew when sent once more. */
export const transitionAgentRuntime = (
	request: AgentRuntimeTransitionRequest,
	observer?: AgentRuntimeTransitionObserver,
) =>
	request.credentialAction
		? sendOnceMoreForANewLogin(() => transitionOnce(request, observer))
		: transitionOnce(request, observer);

async function transitionOnce(
	{
		agentId,
		backendProfileId,
		targetInteractionProfile,
		targetExecutionProfile,
		sourceStopPolicy = "preserve",
		expectedSourceRevision,
		expectedConversationId,
		expectedOperationId,
		expectedRouteAuthority,
		targetLaunchSelection,
		targetLaunchSelectionUpdate,
		credentialAction,
		shareConversations,
		beforeTransition,
	}: AgentRuntimeTransitionRequest,
	observer?: AgentRuntimeTransitionObserver,
): Promise<DureAgentRuntimeTransitionResultV1> {
	const initialAgent = resolveTargetAgent(agentId, backendProfileId);
	// A setting edit names the conversation visible at invocation. Runtime
	// generations may converge, but inspection must not turn the edit into a
	// conversation-selection action before its revision is even submitted.
	const initialConversationId =
		hmuxPaneConversationId(initialAgent.runtimeBinding) ??
		initialAgent.conversationId;
	let conversationId = expectedConversationId ?? initialConversationId;
	const assertConversation = (observed: string | null | undefined) => {
		if (conversationId !== undefined && observed !== conversationId) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
		conversationId ??= observed ?? undefined;
	};
	if (initialConversationId !== undefined)
		assertConversation(initialConversationId);
	// A replacement can outlive the frontend request that created it. Fold any
	// durable successor into the one backend-owned runtime revision before every
	// explicit mutation. Discovery is advisory for a backend-owned runtime, but
	// an unmanaged checkpoint cannot be adopted from an unobserved lineage.
	const rehostConvergence = convergeManagedAgentRehost(
		agentId,
		`agent:${agentId}`,
	);
	await rehostConvergence.catch(() => null);
	const {
		client,
		observation,
		checkpoint,
		assertSelectedAuthority,
		projectionContext,
		sourcePresentation,
	} = await observeAgentRuntimeAction(
		agentId,
		assertConversation,
		rehostConvergence,
		backendProfileId,
	);
	if (
		expectedRouteAuthority &&
		!sameDureBackendRouteAuthority(
			expectedRouteAuthority,
			observation.routeAuthority,
		)
	) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	if (
		expectedOperationId !== undefined &&
		((observation.state !== "repair_required" &&
			observation.state !== "transitioning") ||
			observation.operationId !== expectedOperationId)
	) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	if (sourcePresentation && observer?.onSourceProjection) {
		try {
			observer.onSourceProjection(sourcePresentation);
		} catch {
			// Presentation observers cannot participate in runtime authority.
		}
	}
	const commit = async (result: DureAgentRuntimeTransitionResultV1) => {
		if (assertSelectedAuthority) await assertSelectedAuthority();
		checkpoint();
		assertConversation(result.providerConversationRef);
		const projected = withAgentRuntimeProjectionContext(
			result,
			observation.routeAuthority,
			projectionContext,
		);
		if (backendProfileId === undefined) {
			projectAgentRuntimeTransition(agentId, projected);
		} else {
			projectAgentRuntimeTransition(agentId, projected, backendProfileId);
		}
		resolveTargetAgent(agentId, backendProfileId);
		return result;
	};
	let transitionIntent: DureAgentRuntimeTransitionIntentV1 | undefined;
	if (
		observation.state === "repair_required" ||
		observation.state === "transitioning"
	) {
		checkpoint();
		transitionIntent = await client.inspectTransitionIntent(observation);
		checkpoint();
	}
	const repairIntent =
		transitionIntent?.state === "repair_required"
			? transitionIntent
			: undefined;
	const mutationSource = runtimeMutationSource(observation, transitionIntent);
	const observedSourceRevision = mutationSource.selectionRevision;
	if (
		expectedSourceRevision !== undefined &&
		observedSourceRevision !== expectedSourceRevision
	) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	const sourceRevision = expectedSourceRevision ?? observedSourceRevision;
	const resolvedTargetLaunchSelection = targetLaunchSelectionUpdate
		? resolveAgentRuntimeLaunchSelectionUpdate(
				targetLaunchSelectionUpdate,
				mutationSource.launchSelection,
			)
		: targetLaunchSelection;
	const credentialContext = currentCredentialActionContext(
		agentId,
		backendProfileId,
	);
	const resolvedTargetInteractionProfile =
		targetInteractionProfile === "preserve"
			? mutationSource.interactionProfile
			: targetInteractionProfile;
	// Resume may prove the source account without claiming its launch generation.
	// Prepare that same account for the target; never rewrite the source's proof.
	const targetCredentialAction =
		credentialAction ??
		(targetExecutionProfile === undefined &&
		observation.state === "stable" &&
		observation.executionProfile.kind === "credential_reference" &&
		observation.executionProfile.credential_generation === null
			? { targetCredentialId: observation.executionProfile.reference_id }
			: undefined);
	const targetCredentialPreparation = targetCredentialAction
		? resolveAgentRuntimeCredentialPreparation({
				backendProfileId: observation.backendProfileId,
				routeAuthority: observation.routeAuthority,
				action: targetCredentialAction,
				projectionContext,
				agent: credentialContext.agent,
				accounts: credentialContext.accounts,
			})
		: undefined;
	const repairCredentialPreparation = repairIntent
		? createAgentRuntimeRepairCredentialPreparation({
				required: repairIntent,
				projectionContext,
				agent: credentialContext.agent,
				accounts: credentialContext.accounts,
			})
		: undefined;
	const credentialPreparation =
		targetCredentialPreparation ?? repairCredentialPreparation;
	const prepareCredential = async () => {
		if (!credentialPreparation) {
			throw new Error("client_agent_runtime_repair_required");
		}
		if (assertSelectedAuthority) await assertSelectedAuthority();
		checkpoint();
		return await credentialPreparation({
			routeAuthority: observation.routeAuthority,
			checkpoint,
			assertRouteAuthority: async () => {
				checkpoint();
				if (assertSelectedAuthority) {
					await assertSelectedAuthority();
				} else {
					await assertDureBackendRouteAuthority(observation.routeAuthority);
				}
				checkpoint();
			},
		});
	};
	const repairExecutionTarget = (preparedProfile?: AgentExecutionProfileV1) =>
		agentRuntimeRepairExecutionTarget(
			targetExecutionProfile,
			preparedProfile ? credentialPreparation : targetCredentialPreparation,
			preparedProfile,
		);
	const repairTarget = (execution?: AgentRuntimeRepairExecutionTargetV1) => ({
		agentId,
		routeAuthority: observation.routeAuthority,
		expectedSourceRevision: sourceRevision,
		interactionProfile: resolvedTargetInteractionProfile,
		...(execution ? { execution } : {}),
		...(resolvedTargetLaunchSelection
			? { launchSelection: resolvedTargetLaunchSelection }
			: {}),
	});
	const replacementTarget = (
		required: DureAgentRuntimeRepairIntentV1,
		preparedProfile?: AgentExecutionProfileV1,
	) =>
		resolveAgentRuntimeReplacementTarget(
			required,
			repairTarget(repairExecutionTarget(preparedProfile)),
		);
	const prepareReplacementTarget = async (
		required: DureAgentRuntimeRepairIntentV1,
	): Promise<PreparedAgentRuntimeReplacementTargetV1> => {
		let plan = replacementTarget(required);
		if (plan?.kind === "prepare_execution_profile") {
			const preparedProfile = await prepareCredential();
			checkpoint();
			plan = resolveAgentRuntimeReplacementTarget(
				required,
				repairTarget(repairExecutionTarget(preparedProfile)),
			);
		}
		if (!plan || plan.kind === "prepare_execution_profile") {
			throw new Error("client_agent_runtime_repair_required");
		}
		return plan;
	};
	let executionProfile = targetExecutionProfile;
	if (!repairIntent && targetCredentialPreparation) {
		executionProfile = await prepareCredential();
	}
	checkpoint();
	if (repairIntent) {
		const plan = await prepareReplacementTarget(repairIntent);
		return commit(
			await consumeRuntimeReplacement(
				client,
				repairIntent,
				plan,
				() => {
					beforeTransition?.();
					return client.transition({
						agentId,
						targetInteractionProfile: plan.target.interactionProfile,
						expectedSourceRevision: sourceRevision,
						expectedOperationId: repairIntent.operationId,
						targetExecutionProfile: plan.target.executionProfile,
						targetLaunchSelection: plan.target.launchSelection,
						shareConversations,
						routeAuthority: observation.routeAuthority,
					});
				},
				checkpoint,
				assertSelectedAuthority,
			),
		);
	}
	if (assertSelectedAuthority) await assertSelectedAuthority();
	beforeTransition?.();
	try {
		const result = await client.transition({
			agentId,
			targetInteractionProfile: resolvedTargetInteractionProfile,
			expectedSourceRevision: sourceRevision,
			targetExecutionProfile: executionProfile,
			targetLaunchSelection: resolvedTargetLaunchSelection,
			sourceStopPolicy,
			shareConversations,
			routeAuthority: observation.routeAuthority,
		});
		return commit(result);
	} catch (error) {
		if (error instanceof DureAgentRuntimeSourceActiveError) {
			throw new DureAgentRuntimeSourceActiveError(
				error.requestError,
				sourceRevision,
			);
		}
		const converged = await observeRuntimeChange(
			client,
			{ agentId, routeAuthority: observation.routeAuthority },
			agentRuntimeSelectionChange({
				sourceRevision,
				interactionProfile: resolvedTargetInteractionProfile,
				executionProfile,
				launchSelection: resolvedTargetLaunchSelection,
			}),
			error,
			EXPLICIT_RUNTIME_INSPECTION_LIMIT,
		);
		validateAgentRuntimeProjection(agentId, converged, backendProfileId);
		return commit(converged);
	}
}

/** Preserves the currently committed interaction surface while changing its
 * credential. Spaces, detached windows, Chat, and Terminal all use this one
 * command instead of writing compatibility fields directly. */
export function switchAgentRuntimeCredential(
	agentId: string,
	targetCredentialId: string | null,
	options?: {
		sourceStopPolicy?: DureAgentRuntimeSourceStopPolicyV1;
		expectedSourceRevision?: number;
		shareConversations?: true;
		beforeTransition?(): void;
	},
) {
	return transitionAgentRuntime({
		agentId,
		targetInteractionProfile: "preserve",
		credentialAction: { targetCredentialId },
		...(options ?? {}),
	});
}

/** Restarts an Agent whose runtime change was parked for repair as it was
 * before that change: its account, mode, launch settings and conversation.
 * Input queued for it starts once it runs. `dure runs resume` runs the same
 * repair. A repair that fails can park again under its own operation, which
 * is recorded for the next Resume. */
export async function resumeAgentRuntimeRepair(
	agentId: string,
	repair: AgentRuntimeRepair,
): Promise<void> {
	try {
		await transitionAgentRuntime({
			agentId,
			targetInteractionProfile: "preserve",
			expectedOperationId: repair.operationId,
			expectedRouteAuthority: repair.routeAuthority,
		});
	} catch (error) {
		await createDureAgentRuntimeClient({
			profileId: repair.routeAuthority.profileId,
		})
			.inspectExact(agentId, repair.routeAuthority)
			.then((observed) => observeAgentRuntimeRepair(agentId, observed), () => {});
		throw error;
	}
}

/** Reads whether a change is parked for the Agent's Chat runtime now, past
 * any snapshot a pane already holds, and records it. A send the conversation
 * refused for want of a runtime asks this: the runtime the pane last saw
 * may have been stopped for a change that did not start. */
export async function refreshAgentRuntimeRepair(agentId: string): Promise<void> {
	const profile = getAgentById(agentId)?.interactionProfile;
	if (profile?.kind !== "structured_protocol") return;
	const source = {
		agentId,
		backendProfileId: profile.backendProfileId,
		interactionSessionId: profile.interactionSessionId,
	};
	const observe = beginRepairObservation(agentId);
	const observation = await inspectStructuredAgentRuntimeProjection(
		source,
	).catch(() => undefined);
	const current = getAgentById(agentId)?.interactionProfile;
	if (
		!observation ||
		current?.kind !== "structured_protocol" ||
		current.backendProfileId !== source.backendProfileId ||
		current.interactionSessionId !== source.interactionSessionId
	)
		return;
	observe(observation.state === "stable" ? undefined : observation);
}

/** Records whether an inspection shows a change parked for repair. */
function observeAgentRuntimeRepair(
	agentId: string,
	observation: DureAgentRuntimeInspectResultV1 | undefined,
) {
	beginRepairObservation(agentId)(observation);
}

/** The newest observation begun for each Agent: an older one that answers
 * later records nothing. */
const repairObservations = new Map<string, number>();

/** Begins one observation of the Agent's parked change; what it records,
 * once its inspection answers, applies only while it is the newest begun.
 * A newly parked change is recorded once the backend's intent for it names
 * which change it was (`unknown` if that cannot be read), so the ways on
 * are never offered for a change not yet named. */
function beginRepairObservation(agentId: string) {
	const sequence = (repairObservations.get(agentId) ?? 0) + 1;
	repairObservations.set(agentId, sequence);
	const newest = () => repairObservations.get(agentId) === sequence;
	return (observation: DureAgentRuntimeInspectResultV1 | undefined) => {
		if (!newest()) return;
		const repair = observation && agentRuntimeRepair(observation);
		if (!repair || observation?.state !== "repair_required") {
			recordAgentRuntimeRepair(agentId, undefined);
			return;
		}
		// The same change read again keeps the name its intent gave it.
		const known = useStore.getState().agentRuntimeRepair[agentId];
		if (
			known?.operationId === repair.operationId &&
			known.change !== undefined &&
			known.change !== "unknown"
		) {
			recordAgentRuntimeRepair(agentId, { ...repair, change: known.change });
			return;
		}
		void createDureAgentRuntimeClient({
			profileId: observation.backendProfileId,
		})
			.inspectTransitionIntent(observation)
			.then(agentRuntimeRepairChange, () => "unknown" as const)
			.then((change) => {
				if (newest()) recordAgentRuntimeRepair(agentId, { ...repair, change });
			});
	};
}

function recordAgentRuntimeRepair(
	agentId: string,
	repair: AgentRuntimeRepair | undefined,
) {
	if (getAgentById(agentId))
		useStore.getState().setAgentRuntimeRepair(agentId, repair);
}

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

const EXPLICIT_RUNTIME_INSPECTION_LIMIT = 4;

export const recoverStructuredAgentRuntimeProjection =
	createStructuredAgentRuntimeProjectionRecovery({
		inspect: (source, expectedGeneration) =>
			inspectStructuredAgentRuntimeProjection(
				source,
				undefined,
				expectedGeneration,
			),
		isCurrentSource: (source) => {
			const profile = getAgentById(source.agentId)?.interactionProfile;
			return (
				profile?.kind === "structured_protocol" &&
				profile.backendProfileId === source.backendProfileId &&
				profile.interactionSessionId === source.interactionSessionId
			);
		},
		project: (agentId, observation) => {
			projectAgentRuntimeTransition(agentId, observation);
		},
		observeRepair: observeAgentRuntimeRepair,
		currentOwnerKey: (agentId) => {
			const agent = getAgentById(agentId);
			return agent ? agentRuntimePresentationOwnerKey(agent) : undefined;
		},
	});

function getAgentById(agentId: string) {
	return useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
}

function resolveTargetAgent(agentId: string, backendProfileId?: string) {
	const state = useStore.getState();
	const resolved = resolveBackendAgentTarget(
		state.agents,
		state.projects,
		agentId,
		backendProfileId,
	);
	if (resolved.kind === "missing") {
		throw new Error("client_agent_runtime_transition_missing");
	}
	if (resolved.kind === "ambiguous") {
		throw new Error("client_agent_runtime_transition_ambiguous");
	}
	return resolved.agent;
}

function getAgentRuntimeRouteKey(agentId: string, backendProfileId?: string) {
	const state = useStore.getState();
	const resolved = resolveBackendAgentTarget(
		state.agents,
		state.projects,
		agentId,
		backendProfileId,
	);
	if (resolved.kind === "missing") return undefined;
	if (resolved.kind === "ambiguous") {
		throw new Error("client_agent_runtime_transition_ambiguous");
	}
	const agent = resolved.agent;
	const project = state.projects.find(
		(candidate) => candidate.id === agent.projectId,
	);
	return agentRuntimeTransitionRoute(agent, project)?.key;
}

function isRestartableClosedObservation(
	observation: AgentRuntimeInspection,
): observation is RestartableClosedAgentRuntimeInspection {
	return (
		observation.state === "closed" &&
		observation.stage === "stopped" &&
		observation.source !== undefined
	);
}

function runtimeMutationSource(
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
	const assertCurrentConversation = () => {
		const current = resolveTargetAgent(agentId, backendProfileId);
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
		} else if (!projectionAuthority) {
			observed = await inspectSelectedAgentRuntimeProjection(agentId);
			projectionAuthority = observed.routeAuthority;
		} else {
			observed = await inspectSelectedAgentRuntimeProjection(agentId, {
				expectedRouteAuthority: projectionAuthority,
			});
		}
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
		assertCurrentConversation();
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
	const routeLessAction =
		initialRouteKey === undefined && projectionContext !== undefined;
	const assertCurrentSelectedAuthority = async () => {
		const selectedAuthority =
			await resolveSelectedDureBackendRouteAuthority(undefined);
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

async function consumeRuntimeReplacement(
	client: ReturnType<typeof createDureAgentRuntimeClient>,
	required: DureAgentRuntimeRepairIntentV1,
	plan: PreparedAgentRuntimeReplacementTargetV1,
	request: () => Promise<DureAgentRuntimeTransitionResultV1>,
	checkpoint: () => void,
	assertSelectedAuthority?: () => Promise<void>,
): Promise<DureAgentRuntimeTransitionResultV1> {
	if (assertSelectedAuthority) await assertSelectedAuthority();
	checkpoint();
	try {
		const receipt = await request();
		// Workspace repair needs both the durable replacement lineage and the
		// authoritative workspace relation before projecting success.
		const result = required.workspaceMovePlan
			? await client.inspectExact(required.agentId, required.routeAuthority)
			: receipt;
		checkpoint();
		if (!("selectionRevision" in result))
			throw new Error("client_agent_runtime_transition_conflict");
		if (!agentRuntimeReplacementResultMatches(required, plan, result)) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
		return result;
	} catch (error) {
		const converged = await observeRuntimeConvergence(
			{
				inspect: () =>
					client.inspectExact(required.agentId, required.routeAuthority),
			},
			required.agentId,
			{ maxInspections: EXPLICIT_RUNTIME_INSPECTION_LIMIT },
		).catch(() => undefined);
		if (
			converged?.state === "stable" &&
			agentRuntimeReplacementResultMatches(required, plan, converged)
		) {
			checkpoint();
			return converged;
		}
		throw error;
	}
}

function currentCredentialActionContext(
	agentId: string,
	backendProfileId?: string,
) {
	const state = useStore.getState();
	const resolved = resolveBackendAgentTarget(
		state.agents,
		state.projects,
		agentId,
		backendProfileId,
	);
	return {
		agent: resolved.kind === "match" ? resolved.agent : undefined,
		accounts: state.accounts,
	};
}

function validateAgentRuntimeProjection(
	agentId: string,
	observation: AgentRuntimeInspection,
	backendProfileId?: string,
) {
	const projectionContext = observation.projectionContext;
	if (!projectionContext) return;
	const state = useStore.getState();
	const resolved = resolveBackendAgentTarget(
		state.agents,
		state.projects,
		agentId,
		backendProfileId,
	);
	const agent = resolved.kind === "match" ? resolved.agent : undefined;
	const project = agent
		? resolveAgentRuntimeProjectionProject(
				agent,
				state.projects,
				projectionContext,
				observation.routeAuthority,
				state.sshHosts,
			)
		: undefined;
	if (!agent || !project) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	assertAgentRuntimeProjectionContext(agent, project, {
		projectionContext,
		routeAuthority: observation.routeAuthority,
		sshHosts: state.sshHosts,
	});
}
