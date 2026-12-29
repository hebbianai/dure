// One of the app's agents in Work: its row, and where Work answers what it
// asks, so its alert and the in-app list open the same place (#3113, #4173).
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { questionBackendOf } from "@/lib/agents/chat/nativeAgentQuestionAnswering";
import { nativeAgentRequests } from "@/lib/agents/chat/nativeAgentRequests";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { agentKey } from "@/lib/work/conversationList";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

/** The key of the row of one of the app's agents. */
export function workRowKeyOf(agent: Agent): string {
	return agentKey(agentBackendProfileId(agent), agent.id);
}

/**
 * Whether only the agent's own terminal takes the answer it waits for: a
 * request whose card leads to the terminal, or a wait no card shows, such as
 * a trust prompt or a sign-in. Undefined while nothing of its state was read.
 * A Chat Agent has no terminal: its cards answer in Work as in its Chat.
 */
export function answersOnlyInTerminal(
	agent: Agent,
	runtime: HmuxAgentRuntimeState | undefined,
): boolean | undefined {
	if (agentSessionWindowTarget(agent)?.kind !== "terminal") return false;
	if (!runtime) return undefined;
	if (runtime.lifecycle === "exited" || runtime.attention === "none") return false;
	return !nativeAgentRequests(runtime, undefined, questionBackendOf(agent)).answersHere;
}
