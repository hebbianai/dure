import { resumeAgentChat } from "@/lib/agents/chat/agentChatSessionRuntime";
import {
	managedAgentAwaitsFirstStart,
	remoteAgentStartsFreshHere,
	startAgentFirstSessionInPane,
} from "@/lib/sessions/launch/managedAgentFirstStart";
import { chatProfileOf } from "@/lib/sessions/managed/endedAgentResumability";
import { recoverExitedManagedConversationPane } from "@/lib/sessions/managed/managedConversationLaunch";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { recoverManagedConversationPane } from "@/lib/sessions/managed/managedConversationRecovery";
import { isHmuxSignInFailure } from "@/lib/hmux/failure/sessionFailure";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Whether this exact session generation ended because its provider stopped at
 * the sign-in screen, by the runtime's typed failure. Never read from terminal
 * output. */
export function exitedAtSignIn(
	{ hmuxSessionMetadata }: Pick<ReturnType<typeof useStore.getState>, "hmuxSessionMetadata">,
	{ runtimeBinding }: Agent,
): boolean {
	return (
		runtimeBinding?.runtime === "hmux_managed_v1" &&
		isHmuxSignInFailure(
			hmuxSessionMetadata[hmuxSessionMetadataKey(runtimeBinding.workspaceId, runtimeBinding.sessionId)]?.failure,
		)
	);
}

/** Resume with or without a pane. A never-created session, a sign-in
 * exit before a conversation, or an app-managed SSH session without one
 * starts fresh. Chat and existing conversations keep their own identity. */
export function resumeEndedAgent(
	agent: Agent,
	panelId = `agent:${agent.id}`,
): Promise<unknown> {
	if (managedAgentAwaitsFirstStart(agent))
		return startAgentFirstSessionInPane(agent.id, panelId);
	const chat = chatProfileOf(agent);
	if (chat) return resumeAgentChat(agent.id, chat);
	if (
		remoteAgentStartsFreshHere(agent) ||
		(!managedConversationId(agent) && exitedAtSignIn(useStore.getState(), agent))
	)
		return recoverExitedManagedConversationPane({ agentId: agent.id, panelId, target: { kind: "fresh" } });
	return recoverManagedConversationPane(
		agent.id,
		panelId,
		managedConversationId(agent) ?? "",
	);
}
