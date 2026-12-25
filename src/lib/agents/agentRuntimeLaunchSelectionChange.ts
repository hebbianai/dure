import {
	type DureAgentRuntimeLaunchSelectionV1,
	DureAgentRuntimeSourceActiveError,
} from "@/lib/ipc/dureAgentRuntime";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { evaluateDeferredCredentialSwitchIntent } from "@/lib/sessions/credentials/deferredCredentialSwitch";
import {
	cancelDeferredCredentialSwitch,
	scheduleBusyAgentCredentialSwitch,
} from "@/lib/sessions/credentials/deferredCredentialSwitchRuntime";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import {
	getManagedCredentialSwitchTransition,
	withManagedCredentialSwitchTransition,
} from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import type { PaneActionExecution } from "@/lib/workspace/pane/paneAction";
import { useStore } from "@/store";
import type { Agent } from "@/types";
import { resolveBackendAgentTarget } from "./agentBackendProfile";
import { agentCredentialReferenceId } from "./agentLaunchCredential";
import {
	type AgentRuntimeLaunchExpectation,
	type AgentRuntimeLaunchSelectionUpdateV1,
	type AgentRuntimeLaunchSelectionView,
	agentRuntimeLaunchApplied,
} from "./agentRuntimeLaunchSelection";
import {
	type AgentRuntimeTransitionObserver,
	transitionAgentRuntime,
} from "./agentRuntimeTransitionAction";
import { deferredQueueTakes } from "./agentRuntimeTransitionTarget";

/** The settings change the queue keeps for a working agent, with the account
 * a switch waiting with it goes to. An account switch alone is not one: the
 * account control shows that. Every surface that shows the change reads it
 * here. */
export function pendingLaunchSelectionChange(
	agent: Pick<Agent, "pendingCredentialSwitch"> | undefined,
): AgentRuntimeLaunchSelectionView["pending"] {
	const intent = agent?.pendingCredentialSwitch;
	if (!intent?.targetLaunchSelection) return undefined;
	return {
		requestId: intent.requestId,
		selection: intent.targetLaunchSelection,
		error: intent.lastError,
	};
}

/** Drops that change, whole. One being applied right now stays. */
export function cancelPendingLaunchSelectionChange(
	agentId: string,
	requestId: string | undefined,
): boolean {
	return (
		!getManagedCredentialSwitchTransition(agentId) &&
		cancelDeferredCredentialSwitch(agentId, requestId)
	);
}

/** Settings share the existing durable account-change queue and stop boundary.
 * Active work and retained input enqueue; neither permits discarding the source.
 * Every surface that changes a running agent's model or effort asks here: the
 * pane's pills, and the Work view's About, which names the agent's backend. */
export function requestAgentLaunchSelectionChange(
	{
		agentId,
		backendProfileId,
		panelId,
		update,
		expected,
		expectedRouteAuthority,
		isCurrent = () => true,
	}: {
		agentId: string;
		/** The backend that owns the agent, for a surface that knows it: two
		 * computers' agents can share an ID. */
		backendProfileId?: string;
		panelId: string;
		update: AgentRuntimeLaunchSelectionUpdateV1;
		expected?: AgentRuntimeLaunchExpectation;
		/** The route the surface read the agent's selection over. */
		expectedRouteAuthority?: DureBackendRouteAuthorityV1;
		isCurrent?(): boolean;
	},
	observer?: AgentRuntimeTransitionObserver,
): Promise<PaneActionExecution> {
	return withManagedCredentialSwitchTransition(agentId, async () => {
		let sourceRevision: number | undefined;
		let target: DureAgentRuntimeLaunchSelectionV1 | undefined;
		const targetAgent = () => {
			const state = useStore.getState();
			if (backendProfileId === undefined) {
				return state.agents.find((agent) => agent.id === agentId);
			}
			const resolved = resolveBackendAgentTarget(
				state.agents,
				state.projects,
				agentId,
				backendProfileId,
			);
			return resolved.kind === "match" ? resolved.agent : undefined;
		};
		const initial = targetAgent();
		const previous = initial?.pendingCredentialSwitch;
		const conversationId = initial ? managedConversationId(initial) : undefined;
		const assertCurrent = () => {
			const state = useStore.getState();
			const current = targetAgent();
			if (
				!isCurrent() ||
				!current ||
				current.pendingCredentialSwitch?.requestId !== previous?.requestId ||
				(previous &&
					evaluateDeferredCredentialSwitchIntent(
						previous,
						current,
						state.accounts,
						state.sessionAgentRuntimeState[current.sessionId],
					).kind === "stale")
			) {
				throw new Error("client_agent_runtime_transition_conflict");
			}
		};
		assertCurrent();
		try {
			const result = await transitionAgentRuntime(
				{
					agentId,
					...(backendProfileId !== undefined && { backendProfileId }),
					...(expectedRouteAuthority && { expectedRouteAuthority }),
					targetInteractionProfile: "preserve",
					expectedSourceRevision: previous?.sourceSelectionRevision,
					...expected,
					beforeTransition: assertCurrent,
					...(previous &&
					previous.targetCredentialId !== previous.sourceCredentialId
						? {
								credentialAction: {
									targetCredentialId: previous.targetCredentialId,
								},
							}
						: {}),
					targetLaunchSelectionUpdate: (source) => {
						if (
							previous?.sourceSelectionRevision !== undefined &&
							previous.sourceSelectionRevision !== sourceRevision
						) {
							throw new Error("client_agent_runtime_transition_conflict");
						}
						const base = previous?.targetLaunchSelection ?? source;
						const selection = update(base);
						target = {
							...selection,
							permissionMode: selection.permissionMode ?? source.permissionMode,
						};
						return target;
					},
				},
				{
					onSourceProjection: (source) => {
						sourceRevision = source.selectionRevision;
						observer?.onSourceProjection?.(source);
					},
				},
			);
			if (previous) cancelDeferredCredentialSwitch(agentId, previous.requestId);
			return agentRuntimeLaunchApplied(result, sourceRevision);
		} catch (error) {
			if (
				!(error instanceof DureAgentRuntimeSourceActiveError) ||
				error.expectedSourceRevision === undefined ||
				!target ||
				!conversationId ||
				!initial ||
				!deferredQueueTakes(initial)
			)
				throw error;
			assertCurrent();
			const scheduled = await scheduleBusyAgentCredentialSwitch(
				agentId,
				agentCredentialReferenceId(initial) ?? null,
				panelId,
				error.expectedSourceRevision,
				{ selection: target, conversationId, beforeQueue: assertCurrent },
			);
			if (!scheduled) throw error;
			return {
				outcome: "pending",
				value: { conversationId: scheduled.conversationId, settings: target },
			};
		}
	});
}
