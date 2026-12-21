import { readAccountsToShare } from "@/lib/agents/accountConversationSharing";
import {
	accountSwitchFailure,
	sharingNotAgreed,
	unqueuedSwitchFailure,
} from "@/lib/agents/accountSwitchFailure";
import { switchAgentRuntimeCredential } from "@/lib/agents/agentRuntimeTransitionAction";
import {
	managedCredentialSwitchIdentityBlock,
	switchesWithoutBackend,
} from "@/lib/agents/freshCredentialSwitch";
import { supportsBackendRuntime } from "@/lib/agents/providers";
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
	targetCredentialId,
	sourcePanelId,
	shareConversations,
}: {
	agentId: string;
	targetCredentialId: string | null;
	sourcePanelId: string;
	/** The person agreed that accounts share their conversations for this
	 * switch (`accountConversationSharing`). */
	shareConversations?: true;
}): Promise<AgentCredentialTransitionResult> {
	return withManagedCredentialSwitchTransition(agentId, async () => {
		const agent = useStore
			.getState()
			.agents.find((candidate) => candidate.id === agentId);
		if (!agent) {
			throw new Error("client_agent_runtime_transition_unavailable");
		}
		if (
			supportsBackendRuntime(agent.provider) &&
			!switchesWithoutBackend(agent)
		) {
			// Asked before anything is sent or queued, for every surface: a
			// switch that waits for a turn can't ask the person later.
			if (
				!shareConversations &&
				(await readAccountsToShare(agent, targetCredentialId)).length > 0
			) {
				throw sharingNotAgreed();
			}
			let result: Awaited<ReturnType<typeof switchAgentRuntimeCredential>>;
			try {
				result = await switchAgentRuntimeCredential(
					agentId,
					targetCredentialId,
					{ shareConversations },
				);
			} catch (error) {
				if (!(error instanceof DureAgentRuntimeSourceActiveError)) {
					throw await accountSwitchFailure(agentId, targetCredentialId, error);
				}
				// Only a busy session, or one the stop kept unsaid, can be
				// waited out; one the stop kept for a named cause says so now
				// (#2662).
				if (error.waitable && error.expectedSourceRevision !== undefined) {
					const scheduled = await scheduleBusyAgentCredentialSwitch(
						agentId,
						targetCredentialId,
						sourcePanelId,
						error.expectedSourceRevision,
						undefined,
						shareConversations,
					);
					if (scheduled) return scheduled;
				}
				// Selecting an account never authorizes interrupting active work.
				throw unqueuedSwitchFailure(error);
			}
			return {
				kind: "completed",
				conversationId: result.providerConversationRef,
				runtime: result,
			};
		}
		if (agent.runtimeBinding?.runtime !== "hmux_managed_v1") {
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
			sourcePanelId,
		);
	});
}
