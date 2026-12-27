import {
	agentWaitingChange,
	launchSelectionWith,
} from "@/lib/agents/agentRuntimeAtRest";
import type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/ipc/dureAgentRuntime";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { withManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import type { PaneActionExecution } from "@/lib/workspace/pane/paneAction";
import type { Agent } from "@/types";
import {
	type AgentRuntimeLaunchExpectation,
	type AgentRuntimeLaunchSelectionUpdateV1,
	type AgentRuntimeLaunchSelectionView,
	agentRuntimeLaunchApplied,
} from "./agentRuntimeLaunchSelection";
import {
	type AgentRuntimeTransitionObserver,
	transitionAgentRuntimeAtRest,
} from "./agentRuntimeTransitionAction";
import { resolveTargetAgent } from "./agentRuntimeTransitionTarget";

/** The model and effort that wait for the agent's rest, laid over `current`,
 * what it runs with. An account or a move into Chat that waits alone is not
 * one: their own controls show those. Until what the agent runs with is
 * read there is nothing to lay the change over, and none is shown: the
 * parts it leaves alone would show values nobody chose. Every surface that
 * shows the change reads it here. */
export function pendingLaunchSelectionChange(
	agent: Pick<Agent, "atRest" | "pendingCredentialSwitch"> | undefined,
	current: DureAgentRuntimeLaunchSelectionV1 | undefined,
): AgentRuntimeLaunchSelectionView["pending"] {
	const change = agentWaitingChange(agent);
	if (!current || (!change?.model && !change?.effort)) return undefined;
	return {
		requestId: change.id,
		selection: launchSelectionWith(change, current),
		...(change.goesOn && { goesOn: change.goesOn }),
		error: change.cause,
	};
}

/** A model or effort for a running agent. Its backend applies the change at
 * once when the agent rests, and otherwise keeps it for the agent's rest with
 * whatever else waits (#3902): nothing ends the agent's work. A permission
 * mode can't wait, so a busy agent refuses that pick as it always did. Every
 * surface that changes a running agent's model or effort asks here: the
 * pane's pills, and the Work view's About, which names the agent's backend. */
export function requestAgentLaunchSelectionChange(
	{
		agentId,
		backendProfileId,
		update,
		expected,
		expectedRouteAuthority,
		goesOn,
		isCurrent = () => true,
	}: {
		agentId: string;
		/** The backend that owns the agent, for a surface that knows it: two
		 * computers' agents can share an ID. */
		backendProfileId?: string;
		update: AgentRuntimeLaunchSelectionUpdateV1;
		expected?: AgentRuntimeLaunchExpectation;
		/** The route the surface read the agent's selection over. */
		expectedRouteAuthority?: DureBackendRouteAuthorityV1;
		/** A change that waits tells the agent to go on once it applied. */
		goesOn?: true;
		isCurrent?(): boolean;
	},
	observer?: AgentRuntimeTransitionObserver,
): Promise<PaneActionExecution> {
	return withManagedCredentialSwitchTransition(agentId, async () => {
		let sourceRevision: number | undefined;
		let target: DureAgentRuntimeLaunchSelectionV1 | undefined;
		const conversationId = managedConversationId(
			resolveTargetAgent(agentId, backendProfileId),
		);
		const outcome = await transitionAgentRuntimeAtRest(
			{
				agentId,
				...(backendProfileId !== undefined && { backendProfileId }),
				...(expectedRouteAuthority && { expectedRouteAuthority }),
				...expected,
				beforeTransition: () => {
					if (!isCurrent()) {
						throw new Error("client_agent_runtime_transition_conflict");
					}
				},
				edit: {
					...(goesOn && { goesOn }),
					// `base` is what the agent runs with, under what already waits.
					settings: (base) => {
						const selection = update(base);
						target = {
							...selection,
							permissionMode: selection.permissionMode ?? base.permissionMode,
						};
						return target;
					},
				},
			},
			{
				onSourceProjection: (source) => {
					sourceRevision = source.selectionRevision;
					observer?.onSourceProjection?.(source);
				},
			},
		);
		if (outcome.kind === "applied") {
			return agentRuntimeLaunchApplied(outcome.result, sourceRevision);
		}
		return {
			outcome: "pending",
			value: {
				conversationId: conversationId ?? null,
				settings: target,
				requestId: outcome.atRest.changeId,
				reasonCode: outcome.reasonCode,
			},
		};
	});
}
