import {
	EXPLICIT_RUNTIME_INSPECTION_LIMIT,
	observeRuntimeChange,
	sendOnceMoreForANewLogin,
} from "@/lib/agents/agentRuntimeConvergence";
import {
	observeAgentRuntimeAction,
	runtimeMutationSource,
} from "@/lib/agents/agentRuntimeActionObservation";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import {
	type AgentWaitingChangeEdit,
	agentWaitingChange,
	backendKeepsProviderMove,
	backendWaitsForRest,
	waitingChangeAsks,
	waitingChangeRequest,
} from "@/lib/agents/agentRuntimeAtRest";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import {
	type AgentRuntimeCredentialAction,
	resolveAgentRuntimeCredentialPreparation,
} from "@/lib/agents/agentRuntimeCredentialSwitch";
import type { AgentRuntimeLaunchPresentation } from "@/lib/agents/agentRuntimeLaunchPresentation";
import type { Provider } from "@/types";
import type { ProjectAccountsManualMoveOverrideV1 } from "@/lib/ipc/dureProjectAccounts";
import {
	type AgentRuntimeLaunchSelectionUpdateV1,
	resolveAgentRuntimeLaunchSelectionUpdate,
} from "@/lib/agents/agentRuntimeLaunchSelection";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { withAgentRuntimeProjectionContext } from "@/lib/agents/agentRuntimeProfileSwitch";
import { inspectStructuredAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionRecovery";
import {
	type AgentRuntimeNotice,
	type AgentRuntimeRepair,
	agentRuntimeRepair,
	agentRuntimeRepairIntent,
} from "@/lib/agents/agentRuntimeRepair";
import { createAgentRuntimeRepairCredentialPreparation } from "@/lib/agents/agentRuntimeRepairCredentialPreparation";
import {
	type AgentRuntimeRepairExecutionTargetV1,
	agentRuntimeRepairExecutionTarget,
	type PreparedAgentRuntimeReplacementTargetV1,
	resolveAgentRuntimeReplacementTarget,
} from "@/lib/agents/agentRuntimeReplacementTarget";
import {
	keepLogin,
	keepLoginRequest,
} from "@/lib/agents/agentRuntimeKeepLogin";
import { consumeRuntimeReplacement } from "@/lib/agents/agentRuntimeReplacementConsumption";
import {
	projectAgentRuntimeAtRest,
	projectAgentRuntimeTransition,
} from "@/lib/agents/agentRuntimeStoreProjector";
import { createStructuredAgentRuntimeProjectionRecovery } from "@/lib/agents/agentRuntimeStructuredProjectionRecovery";
import {
	currentCredentialActionContext,
	findTargetAgent,
	resolveTargetAgent,
	validateAgentRuntimeProjection,
} from "@/lib/agents/agentRuntimeTransitionTarget";
import type { AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	createDureAgentRuntimeClient,
	type DureAgentRuntimeInspectResultV1,
	type DureAgentRuntimeLaunchSelectionTargetV1,
	type DureAgentRuntimeRepairIntentV1,
	DureAgentRuntimeSourceActiveError,
	type DureAgentRuntimeSourceStopPolicyV1,
	type DureAgentRuntimeTransitionIntentV1,
	type DureAgentRuntimeTransitionResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import { assertDureBackendRouteAuthority, dureBackendCapabilityMissing } from "@/lib/ipc/dureBackend";
import {
	type DureBackendRouteAuthorityV1,
	sameDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackendRoute";
import { convergeManagedAgentRehost } from "@/lib/sessions/managed/managedAgentRehostConvergence";
import { hmuxPaneConversationId } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";
import {
	AGENT_RUNTIME_AT_REST_GOES_ON_CAPABILITY,
	agentRuntimeSelectionChange,
} from "../../../cli/lib/contracts/agent-runtime.mjs";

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
	/** Another provider the agent goes on with, as the same agent: the
	 * login `credentialAction` names is that provider's (#2857). */
	targetProviderId?: Provider;
	/** The person agreed that the accounts share their conversations. */
	shareConversations?: true;
	/** Main-window-only proof that the person confirmed moving outside the
	 * project's allowed account set (#4643). */
	projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1;
	/** End the switch that waits by keeping the login the agent still runs
	 * on, `credentialAction`'s (#3836). Refused, never sent as a switch, once
	 * that switch is gone or the login is another. */
	keepCurrentLogin?: true;
	/** Recheck a queued UI request after preparation, immediately before dispatch. */
	beforeTransition?(): void;
}

export interface AgentRuntimeTransitionObserver {
	onSourceProjection?(source: AgentRuntimeLaunchPresentation): void;
}

/** A change that may wait (#3902), as what its person does to the change the
 * agent's backend keeps for the agent's rest: a pick of an account, a model,
 * an effort or the move into Chat, or a part taken out. The request is built
 * over that change as the backend shows it when the request is sent, and
 * replaces exactly that, so two windows can't overwrite each other unseen. */
export interface AgentRuntimeAtRestRequest
	extends Pick<
		AgentRuntimeTransitionRequest,
		| "agentId"
		| "backendProfileId"
		| "expectedRouteAuthority"
		| "expectedSourceRevision"
		| "shareConversations"
		| "beforeTransition"
	> {
	readonly edit: AgentWaitingChangeEdit;
	/** The change it is about, where another may wait by now: then nothing
	 * is changed. */
	readonly expectedChangeId?: string;
	/** The person confirmed that it applies at once, over the agent's work
	 * when the agent is busy. That is the request it always was: it does not
	 * wait, and it ends the change it was built on. */
	readonly now?: true;
}

/** What a change that may wait came to: the agent runs on it, or its backend
 * keeps it for the agent's rest. */
export type AgentRuntimeAtRestOutcome =
	| {
			readonly kind: "applied";
			readonly result: DureAgentRuntimeTransitionResultV1;
	  }
	| { readonly kind: "waits"; readonly atRest: AgentRuntimeAtRestV1 };

/** Executes one explicit runtime mutation against the backend-owned revision.
 * Every UI surface calls this action and observes the one atomic store
 * projection written from its backend receipt. A change that names a login
 * prepares it anew when sent once more. */
export const transitionAgentRuntime = async (
	request: AgentRuntimeTransitionRequest,
	observer?: AgentRuntimeTransitionObserver,
): Promise<DureAgentRuntimeTransitionResultV1> => {
	const outcome = await (request.credentialAction
		? sendOnceMoreForANewLogin(() => transitionOnce(request, observer))
		: transitionOnce(request, observer));
	// Nothing asked to wait, so nothing can.
	if (outcome.kind !== "applied")
		throw new Error("client_agent_runtime_transition_conflict");
	return outcome.result;
};

/** The same action for a change that may wait (#3902): an account, a model,
 * an effort, or a terminal agent's move into Chat. A busy agent's backend
 * keeps it and applies it when the agent rests, and the agent's record shows
 * it from the answer on. It ends no work. A backend that keeps no change
 * gets the request every backend got before, and its busy answer is the
 * refusal it was. */
export const transitionAgentRuntimeAtRest = (
	{ edit, now, expectedChangeId, ...request }: AgentRuntimeAtRestRequest,
	observer?: AgentRuntimeTransitionObserver,
): Promise<AgentRuntimeAtRestOutcome> => {
	const once = (
		sourceStopPolicy: DureAgentRuntimeSourceStopPolicyV1,
		expectedSourceRevision = request.expectedSourceRevision,
	) =>
		sendOnceMoreForANewLogin(() =>
			transitionOnce(
				{
					...request,
					targetInteractionProfile: "preserve",
					sourceStopPolicy,
					expectedSourceRevision,
				},
				observer,
				{ edit, now, expectedChangeId },
			),
		);
	if (!now) return once("preserve");
	// An agent that came to rest meanwhile takes it without a stop. A busy
	// one is stopped at the revision its refusal named.
	return once("preserve").catch((error: unknown) => {
		if (!(error instanceof DureAgentRuntimeSourceActiveError)) throw error;
		return once("discard", error.expectedSourceRevision);
	});
};

async function transitionOnce(
	{
		agentId,
		backendProfileId,
		targetInteractionProfile: askedInteractionProfile,
		targetExecutionProfile,
		sourceStopPolicy = "preserve",
		expectedSourceRevision,
		expectedConversationId,
		expectedOperationId,
		expectedRouteAuthority,
		targetLaunchSelection,
		targetLaunchSelectionUpdate: askedLaunchSelectionUpdate,
		credentialAction: askedCredentialAction,
		targetProviderId: askedProviderId,
		shareConversations,
		projectAccountsOverride,
		keepCurrentLogin,
		beforeTransition,
	}: AgentRuntimeTransitionRequest,
	observer?: AgentRuntimeTransitionObserver,
	atRest?: Pick<AgentRuntimeAtRestRequest, "edit" | "now" | "expectedChangeId">,
): Promise<AgentRuntimeAtRestOutcome> {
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
		backendProfileId,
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
	// A change that may wait is built over what waits now, as the agent's
	// backend shows it, and replaces exactly that. The agent's record takes
	// the same reading.
	const kept = observation.state === "stable" ? observation.atRest : undefined;
	if (atRest && observation.state === "stable") {
		projectAgentRuntimeAtRest(agentId, kept, backendProfileId);
	}
	const asked =
		atRest &&
		waitingChangeRequest(
			agentWaitingChange({ atRest: kept }),
			atRest.edit,
			atRest.now === true,
		);
	if (atRest?.expectedChangeId !== undefined && kept?.changeId !== atRest.expectedChangeId) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	// Asked to go on already: its backend tells the agent, so a second press
	// that didn't see the change yet must not tell it too (#4621).
	if (atRest?.edit.goesOn && kept?.goesOnFrom !== undefined && kept.cause === undefined) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	// Applying at once needs a change to apply: one that waits or one that
	// ended, which is asked for again.
	if (asked && atRest?.now && !waitingChangeAsks(asked)) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	const targetInteractionProfile =
		asked?.targetInteractionProfile ?? askedInteractionProfile;
	const targetLaunchSelectionUpdate = asked
		? asked.targetLaunchSelectionUpdate
		: askedLaunchSelectionUpdate;
	const targetProviderId = asked ? asked.moveTo?.provider : askedProviderId;
	const chosenAccount = asked?.moveTo?.account ?? asked?.account;
	// A Chat starts on the login its agent runs on, unless another waits.
	const credentialAction: AgentRuntimeCredentialAction | undefined = !asked
		? askedCredentialAction
		: chosenAccount
			? { targetCredentialId: chosenAccount.id }
			: asked.targetInteractionProfile === "structured_protocol"
				? {
						targetCredentialId:
							agentCredentialReferenceId(initialAgent) ?? null,
					}
				: undefined;
	// A move to another provider goes on in that provider's own conversation, so
	// only its receipt may name a new one (#2857). Every other change keeps the
	// conversation it was asked from.
	const movesProvider =
		targetProviderId !== undefined &&
		targetProviderId !== initialAgent.provider;
	// A read of the backend can take the move into the store before its receipt
	// comes back: the store then already shows what the receipt names. A new
	// terminal is known by its session, as it may name its conversation later.
	const storeShowsMove = (result: DureAgentRuntimeTransitionResultV1) => {
		if (!movesProvider) return false;
		const current = resolveTargetAgent(agentId, backendProfileId);
		return (
			current.provider === result.providerId &&
			(result.interactionProfile === "native_cli"
				? current.sessionId === result.sessionId
				: current.conversationId === (result.providerConversationRef ?? undefined))
		);
	};
	const commit = async (
		result: DureAgentRuntimeTransitionResultV1,
	): Promise<AgentRuntimeAtRestOutcome> => {
		try {
			if (assertSelectedAuthority) await assertSelectedAuthority();
			checkpoint();
		} catch (error) {
			if (storeShowsMove(result)) return { kind: "applied", result };
			throw error;
		}
		// Nor does one that starts an agent this window still shows on the
		// provider it had before, which only a stopped agent's can be.
		if (
			!movesProvider &&
			(projectionContext?.agent.providerId ?? initialAgent.provider) === initialAgent.provider
		)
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
		return { kind: "applied", result };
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
	// Staying on the login the agent still runs on prepares nothing: its
	// request names the source's own profile (`keepLoginRequest`). So no
	// account is looked up for it, and a login this computer lists under
	// another ID, one registered under its folder's name, can be kept (#3901).
	const targetCredentialPreparation =
		targetCredentialAction && !keepCurrentLogin
			? resolveAgentRuntimeCredentialPreparation({
					...(targetProviderId ? { provider: targetProviderId } : {}),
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
	if (keepCurrentLogin) {
		checkpoint();
		const keep =
			transitionIntent &&
			keepLoginRequest({
				agentId,
				routeAuthority: observation.routeAuthority,
				waiting: transitionIntent,
				targetCredentialId: credentialAction?.targetCredentialId,
			});
		if (!keep || keep.expectedSourceRevision !== sourceRevision)
			throw new Error("client_agent_runtime_transition_conflict");
		if (assertSelectedAuthority) await assertSelectedAuthority();
		beforeTransition?.();
		const kept = await keepLogin(client, keep);
		validateAgentRuntimeProjection(agentId, kept, backendProfileId);
		return commit(kept);
	}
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
	// A change waits only where it ends no work and the backend keeps one.
	const waits =
		atRest !== undefined &&
		!atRest.now &&
		sourceStopPolicy === "preserve" &&
		(await (asked?.moveTo ? backendKeepsProviderMove : backendWaitsForRest)(observation.backendProfileId));
	if (assertSelectedAuthority) await assertSelectedAuthority();
	beforeTransition?.();
	const change = {
		agentId,
		targetInteractionProfile: resolvedTargetInteractionProfile,
		expectedSourceRevision: sourceRevision,
		targetExecutionProfile: executionProfile,
		targetLaunchSelection: resolvedTargetLaunchSelection,
		targetProviderId,
		sourceStopPolicy,
		shareConversations,
		...(projectAccountsOverride ? { projectAccountsOverride } : {}),
		routeAuthority: observation.routeAuthority,
	};
	try {
		if (!waits) {
			const applied = await commit(await client.transition(change));
			// Its backend ended the change this one was built on.
			if (asked?.replaces !== undefined) {
				projectAgentRuntimeAtRest(agentId, undefined, backendProfileId);
			}
			return applied;
		}
		const wait = {
			...(asked?.replaces !== undefined && { replaces: asked.replaces }),
		};
		const answer = await (asked?.goesOn
			? client.transitionAtRest({ ...change, atRest: { ...wait, goesOn: true } }).catch((error: unknown) => {
					// Refused before it was sent: this backend keeps the change alone,
					// and its answer shows that it tells the agent nothing.
					if (!dureBackendCapabilityMissing(error, AGENT_RUNTIME_AT_REST_GOES_ON_CAPABILITY)) throw error;
					return client.transitionAtRest({ ...change, atRest: wait });
				})
			: client.transitionAtRest({ ...change, atRest: wait }));
		if (answer.kind === "waits") {
			projectAgentRuntimeAtRest(agentId, answer.atRest, backendProfileId);
			return { kind: "waits", atRest: answer.atRest };
		}
		// It applied, or the agent already ran on it: its backend removed the
		// change this one replaced, and keeps none.
		const applied = await commit(answer.result);
		projectAgentRuntimeAtRest(agentId, undefined, backendProfileId);
		return applied;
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
		backendProfileId?: string;
		sourceStopPolicy?: DureAgentRuntimeSourceStopPolicyV1;
		expectedSourceRevision?: number;
		shareConversations?: true;
		projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1;
		targetProviderId?: Provider;
		keepCurrentLogin?: true;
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
export function observeAgentRuntimeRepair(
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
		if (observation?.state === "closed" && observation.supersededBy) {
			const { operationId, routeAuthority, supersededBy } = observation;
			recordAgentRuntimeRepair(agentId, { operationId, routeAuthority, supersededBy });
			return;
		}
		if (
			observation?.state === "transitioning" &&
			observation.conversationHolderSessionId
		) {
			const { operationId, routeAuthority, conversationHolderSessionId, conversationHolder } =
				observation;
			recordAgentRuntimeRepair(agentId, {
				operationId, routeAuthority, conversationHolderSessionId,
				...(conversationHolder && { conversationHolder }),
			});
			return;
		}
		const repair = observation && agentRuntimeRepair(observation);
		if (!repair || observation?.state !== "repair_required") {
			recordAgentRuntimeRepair(agentId, undefined);
			return;
		}
		// The same change read again keeps what its intent said of it.
		const known = useStore.getState().agentRuntimeRepair[agentId];
		if (
			known?.operationId === repair.operationId &&
			known.change !== undefined &&
			known.change !== "unknown"
		) {
			const { change, from } = known;
			recordAgentRuntimeRepair(agentId, { ...repair, change, from });
			return;
		}
		void createDureAgentRuntimeClient({
			profileId: observation.backendProfileId,
		})
			.inspectTransitionIntent(observation)
			.then(agentRuntimeRepairIntent, () => ({ change: "unknown" as const }))
			.then((intent) => {
				if (newest()) recordAgentRuntimeRepair(agentId, { ...repair, ...intent });
			});
	};
}

function recordAgentRuntimeRepair(
	agentId: string,
	repair: AgentRuntimeNotice | undefined,
) {
	if (getAgentById(agentId))
		useStore.getState().setAgentRuntimeRepair(agentId, repair);
}

export const recoverStructuredAgentRuntimeProjection =
	createStructuredAgentRuntimeProjectionRecovery({
		inspect: (source, expectedGeneration) =>
			inspectStructuredAgentRuntimeProjection(
				source,
				undefined,
				expectedGeneration,
			),
		isCurrentSource: (source) => {
			const profile = findTargetAgent(source)?.interactionProfile;
			return (
				profile?.kind === "structured_protocol" &&
				profile.backendProfileId === source.backendProfileId &&
				profile.interactionSessionId === source.interactionSessionId
			);
		},
		project: (agentId, observation) => {
			projectAgentRuntimeTransition(agentId, observation);
		},
		// Repairs are kept by ID, for the Agent that ID finds here.
		observeRepair: (source, observation) => {
			if (findTargetAgent(source) === getAgentById(source.agentId))
				observeAgentRuntimeRepair(source.agentId, observation);
		},
		currentOwnerKey: (source) => {
			const agent = findTargetAgent(source);
			return agent ? agentRuntimePresentationOwnerKey(agent) : undefined;
		},
	});

function getAgentById(agentId: string) {
	return useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
}
