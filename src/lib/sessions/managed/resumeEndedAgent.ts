import { resumeAgentChat } from "@/lib/agents/chat/agentChatSessionRuntime";
import {
	managedAgentAwaitsFirstStart,
	remoteAgentStartsFreshHere,
	startAgentFirstSessionInPane,
} from "@/lib/sessions/launch/managedAgentFirstStart";
import { chatProfileOf } from "@/lib/sessions/managed/endedAgentResumability";
import { exitedAtSignIn } from "@/lib/sessions/managed/exitedAtSignIn";
import { recoverExitedManagedConversationPane } from "@/lib/sessions/managed/managedConversationLaunch";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { recoverManagedConversationPane } from "@/lib/sessions/managed/managedConversationRecovery";
import { useStore } from "@/store";
import type { Agent } from "@/types";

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
