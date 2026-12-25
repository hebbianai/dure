import { readAccountsToShare } from "@/lib/agents/accountConversationSharing";
import {
	accountSwitchFailure,
	sharingNotAgreed,
	unqueuedSwitchFailure,
} from "@/lib/agents/accountSwitchFailure";
import { switchAgentRuntimeCredential } from "@/lib/agents/agentRuntimeTransitionAction";
import { resolveTargetAgent } from "@/lib/agents/agentRuntimeTransitionTarget";
import {
	managedCredentialSwitchIdentityBlock,
	usesBackendCredentialSwitch,
} from "@/lib/agents/freshCredentialSwitch";
import {
	DureAgentRuntimeSourceActiveError,
	type DureAgentRuntimeTransitionResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import {
	requestManagedCredentialSwitch,
	scheduleBusyAgentCredentialSwitch,
} from "@/lib/sessions/credentials/deferredCredentialSwitchRuntime";
import { withManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import { useStore } from "@/store";
import type { Agent, Provider } from "@/types";

export type AgentCredentialTransitionResult =
	| {
			kind: "completed";
			conversationId: string | null;
			runtime?: DureAgentRuntimeTransitionResultV1;
	  }
	| { kind: "scheduled"; conversationId: string };

/** Route credential changes to the runtime authority owning the Agent. */
export function requestAgentCredentialTransition({
	agentId,
	backendProfileId,
	targetCredentialId,
	sourcePanelId,
	shareConversations,
	stopAtRevision,
	targetProviderId,
	keepCurrentLogin,
}: {
	agentId: string;
	backendProfileId?: string;
	targetCredentialId: string | null;
	sourcePanelId: string | ((agent: Agent) => string);
	/** The person agreed that accounts share their conversations for this
	 * switch (`accountConversationSharing`). */
	shareConversations?: true;
	/** A person chose Stop and switch for this exact busy Chat. */
	stopAtRevision?: number;
	/** Another provider a Chat agent goes on with, on that provider's login
	 * `targetCredentialId` (#2857): a conversation of its own there, so no
	 * account shares one. */
	targetProviderId?: Provider;
	/** End the switch that waits by keeping `targetCredentialId`, the login
	 * the agent still runs on (#3836): never a switch. */
	keepCurrentLogin?: true;
}): Promise<AgentCredentialTransitionResult> {
	return withManagedCredentialSwitchTransition(agentId, async () => {
		const agent = resolveTargetAgent(agentId, backendProfileId);
		const movesProvider =
			targetProviderId !== undefined && targetProviderId !== agent.provider;
		// A pane is needed only for a native replacement or its deferred queue.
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
			let result: Awaited<ReturnType<typeof switchAgentRuntimeCredential>>;
			try {
				result = await switchAgentRuntimeCredential(
					agentId,
					targetCredentialId,
					{
						shareConversations,
						backendProfileId,
						...(targetProviderId && { targetProviderId }),
						...(keepCurrentLogin && { keepCurrentLogin }),
						...(stopAtRevision !== undefined && {
							sourceStopPolicy: "discard",
							expectedSourceRevision: stopAtRevision,
						}),
					},
				);
			} catch (error) {
				if (!(error instanceof DureAgentRuntimeSourceActiveError)) {
					throw await accountSwitchFailure(agentId, targetCredentialId, error);
				}
				// The deferred queue belongs to a local terminal. Never enqueue
				// another computer's matching ID or a confirmed immediate change.
				if (
					error.waitable &&
					error.expectedSourceRevision !== undefined &&
					stopAtRevision === undefined &&
					agent.runtimeBinding?.source === "local" &&
					resolveTargetAgent(agentId).sessionId === agent.sessionId
				) {
					const scheduled = await scheduleBusyAgentCredentialSwitch(
						agentId,
						targetCredentialId,
						panel(),
						error.expectedSourceRevision,
						undefined,
						shareConversations,
					);
					if (scheduled) return scheduled;
				}
				// Selecting an account never authorizes interrupting active work.
				throw unqueuedSwitchFailure(error, targetCredentialId);
			}
			return {
				kind: "completed",
				conversationId: result.providerConversationRef,
				runtime: result,
			};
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
