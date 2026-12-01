import { conversationTitle } from "@/lib/agents/chat/conversationPresentationState";
import {
	observedTitle,
	resolveAgentPaneTitle,
} from "@/lib/workspace/pane/paneTitle";
import type { AppState } from "@/store";
import type { Agent } from "@/types";

/** An Agent's title from what the store has observed of it: the one title
 * authority (`resolveAgentPaneTitle`) over the provider's conversation
 * title, the terminal's title and the Agent's directory. The Work and Spaces
 * rows and the large window show it, as the pane header does. Provider
 * conversation titles live outside the store, so a caller that renders it
 * also follows `subscribeConversationPresentation`. */
export function agentTitle(
	agent: Agent,
	state: Pick<AppState, "sessionTitle" | "sessionCwd">,
): string {
	return resolveAgentPaneTitle({
		agent,
		runtimeTitle:
			conversationTitle(agent.id) ??
			observedTitle(state.sessionTitle[agent.sessionId], agent.conversationId),
		opaqueConversationId: agent.conversationId,
		directoryCandidates: [
			state.sessionCwd[agent.sessionId],
			agent.worktreePath,
		],
	});
}
