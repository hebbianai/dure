import { supportsStructuredChat } from "@/lib/agents/providers";
import { agentChangeWaits } from "@/lib/agents/agentRuntimeAtRest";
import type { Agent } from "@/types";
import type { AgentProjectMovePort } from "./agentProjectMoveTypes";

/** Whether an Agent's surfaces offer the move at all: its backend runs it. */
export function offersAgentProjectMove(agent: Agent): boolean {
	return (
		supportsStructuredChat(agent.provider) &&
		(agent.interactionProfile?.kind === "structured_protocol" ||
			agent.runtimeBinding?.runtime === "hmux_managed_v1")
	);
}

/** An Agent with a first command still to run or a change that waits for its
 * rest: a move would lose it. */
export function agentProjectMoveWaits(agent: Agent): boolean {
	return !!agent.pendingCmd || agentChangeWaits(agent);
}

/** An Agent's project move prepared in this window, with or without its pane.
 * The move logic loads only when the dialog first prepares. */
export function localAgentProjectMovePort(
	agentId: string,
): AgentProjectMovePort {
	return {
		prepare: async () =>
			(await import("./agentProjectMove")).prepareAgentProjectMove(agentId),
	};
}
