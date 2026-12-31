import { readAccountsToShare } from "@/lib/agents/accountConversationSharing";
import {
	accountSwitchFailure,
	sharingNotAgreed,
	providerMoveFailure,
	unqueuedSwitchFailure,
} from "@/lib/agents/accountSwitchFailure";
import {
	switchAgentRuntimeCredential,
	transitionAgentRuntimeAtRest,
} from "@/lib/agents/agentRuntimeTransitionAction";
import { resolveTargetAgent } from "@/lib/agents/agentRuntimeTransitionTarget";
import {
	managedCredentialSwitchIdentityBlock,
	usesBackendCredentialSwitch,
} from "@/lib/agents/freshCredentialSwitch";
import {
	DureAgentRuntimeSourceActiveError,
	type DureAgentRuntimeTransitionResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import { requestManagedCredentialSwitch } from "@/lib/sessions/credentials/deferredCredentialSwitchRuntime";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { withManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import type { ProjectAccountsManualMoveOverrideV1 } from "@/lib/ipc/dureProjectAccounts";
import { useStore } from "@/store";
import type { Agent, Provider } from "@/types";

export type AgentCredentialTransitionResult =
	| {
			kind: "completed";
			conversationId: string | null;
			runtime?: DureAgentRuntimeTransitionResultV1;
	  }
	/** It waits for the agent's rest (#3902): its backend keeps it, or this
	 * app does for a terminal agent with no backend switch. */
	| { kind: "scheduled"; conversationId: string | null };

/** Route credential changes to the runtime authority owning the Agent. An
 * agent's backend applies the switch at once when the agent rests, and
 * otherwise keeps it for the agent's rest with whatever else waits. */
export function requestAgentCredentialTransition({
	agentId,
	backendProfileId,
	targetCredentialId,
	sourcePanelId,
	shareConversations,
	projectAccountsOverride,
	stopAtRevision,
	targetProviderId,
	whenIdle,
	keepCurrentLogin,
}: {
	agentId: string;
	backendProfileId?: string;
	targetCredentialId: string | null;
	sourcePanelId: string | ((agent: Agent) => string);
	/** The person agreed that accounts share their conversations for this
	 * switch (`accountConversationSharing`). */
	shareConversations?: true;
	/** Main-window-only proof that the person confirmed moving outside the
	 * project's allowed account set (#4643). */
	projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1;
	/** A person chose Stop and switch for this exact busy Chat. */
	stopAtRevision?: number;
	/** Another provider the agent goes on with, on that provider's login
	 * `targetCredentialId` (#2857): a conversation of its own there, so no
	 * account shares one. */
	targetProviderId?: Provider;
	/** Its backend keeps that move until the agent's turn ends. */
	whenIdle?: true;
	/** End the switch that waits by keeping `targetCredentialId`, the login
	 * the agent still runs on (#3836): never a switch. */
	keepCurrentLogin?: true;
}): Promise<AgentCredentialTransitionResult> {
	return withManagedCredentialSwitchTransition(agentId, async () => {
		const agent = resolveTargetAgent(agentId, backendProfileId);
		const movesProvider =
			targetProviderId !== undefined && targetProviderId !== agent.provider;
		// A pane is needed only for the switch this app runs itself.
		const panel = () =>
			typeof sourcePanelId === "string" ? sourcePanelId : sourcePanelId(agent);
		if (usesBackendCredentialSwitch(agent)) {
			// Asked before anything is sent or queued, for every surface: a
			// switch that waits for a turn can't ask the person later.
			if (
				!shareConversations &&
				!movesProvider &&
				!keepCurrentLogin &&
				(await readAccountsToShare(agent, targetCredentialId)).length > 0
			) {
				throw sharingNotAgreed();
			}
			// A stop its person confirmed and keeping the login a waiting switch
			// left are the requests they were: neither waits. A move to another
			// provider does where its person chose the end of the turn.
			const immediate =
				stopAtRevision !== undefined ||
				(movesProvider && !whenIdle) ||
				keepCurrentLogin ||
				projectAccountsOverride !== undefined;
			try {
				if (!immediate) {
					const outcome = await transitionAgentRuntimeAtRest({
						agentId,
						...(backendProfileId !== undefined && { backendProfileId }),
						...(shareConversations && { shareConversations }),
						edit:
							movesProvider && targetProviderId
								? { moveTo: { provider: targetProviderId, account: { id: targetCredentialId } } }
								: { account: { id: targetCredentialId } },
					});
					if (outcome.kind === "waits") {
						return {
							kind: "scheduled",
							conversationId: managedConversationId(agent) ?? null,
						};
					}
					return {
						kind: "completed",
						conversationId: outcome.result.providerConversationRef,
						runtime: outcome.result,
					};
				}
				const result = await switchAgentRuntimeCredential(
					agentId,
					targetCredentialId,
					{
						shareConversations,
						...(projectAccountsOverride && { projectAccountsOverride }),
						backendProfileId,
						...(targetProviderId && { targetProviderId }),
						...(keepCurrentLogin && { keepCurrentLogin }),
						...(stopAtRevision !== undefined && {
							sourceStopPolicy: "discard",
							expectedSourceRevision: stopAtRevision,
						}),
					},
				);
				return {
					kind: "completed",
					conversationId: result.providerConversationRef,
					runtime: result,
				};
			} catch (error) {
				const kept =
					movesProvider && targetProviderId
						? providerMoveFailure(agent, targetProviderId, error)
						: undefined;
				if (kept) throw kept;
				if (!(error instanceof DureAgentRuntimeSourceActiveError)) {
					throw await accountSwitchFailure(agentId, targetCredentialId, error, undefined, backendProfileId);
				}
				// Selecting an account never authorizes interrupting active work,
				// and what a backend can't keep for the agent's rest is refused.
				throw unqueuedSwitchFailure(error, targetCredentialId);
			}
		}
		if (
			targetProviderId ||
			keepCurrentLogin ||
			agent.runtimeBinding?.runtime !== "hmux_managed_v1"
		) {
			throw new Error("client_agent_runtime_transition_unavailable");
		}
		const block = managedCredentialSwitchIdentityBlock(
			agent,
			useStore.getState().sessionAgentRuntimeState[
				agent.runtimeBinding.sessionId
			],
		);
		if (block?.code === "account_switch_conversation_stays") {
			throw new Error(block.reason);
		}
		return requestManagedCredentialSwitch(
			agentId,
			targetCredentialId,
			panel(),
		);
	});
}
