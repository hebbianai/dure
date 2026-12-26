// One of the app's agents in Work: its row, and where Work answers what it
// asks, so its alert and the in-app list open the same place (#3113, #4173).
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { nativeAgentRequests } from "@/lib/agents/chat/nativeAgentRequests";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { agentKey } from "@/lib/work/conversationList";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

/** The key of the row of one of the app's agents. */
export function workRowKeyOf(agent: Agent): string {
	return agentKey(agentBackendProfileId(agent), agent.id);
}

/** What of an agent Work opens: its conversation, with its own terminal beside
 * it or without. */
export type AgentOpening = "conversation" | "terminal";

/**
 * What of the agent Work opens. Its conversation, where what it asks shows
 * with a card that takes the answer, or where it asks nothing; a Chat Agent's
 * cards answer there as in its Chat. Its own terminal beside the
 * conversation, while it waits on what only that answers: a request whose
 * card leads to the terminal, or a wait no card shows, such as a trust prompt
 * or a sign-in. Neither for an agent that names no runtime of its own, which
 * has only its pane.
 */
export function workOpeningOf(
	agent: Agent,
	runtime: HmuxAgentRuntimeState | undefined,
): AgentOpening | undefined {
	const target = agentSessionWindowTarget(agent);
	if (!target) return undefined;
	if (target.kind === "chat" || runtime?.lifecycle === "exited") return "conversation";
	const requests = nativeAgentRequests(runtime, undefined);
	if (requests.answersHere) return "conversation";
	return requests.answersInTerminal || (runtime?.attention ?? "none") !== "none" ? "terminal" : "conversation";
}
