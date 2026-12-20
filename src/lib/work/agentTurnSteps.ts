// The steps of the turn that answers the person, folded as the Chat folds
// them (#2967): read from the agent's own conversation when shown, never
// copied into the kept one.
import {
	type AgentChatProjectedRow,
	projectAgentChatTranscript,
	splitWaitingInputs,
	transcriptTailFacts,
} from "@/lib/agents/chat/agentChatProjection";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationTypes";
import type { PrincipalId, TeamMessage } from "@/lib/team/teamModel";

export interface AgentTurnSteps {
	/** The turn's own key, so a fold keeps its open state while it grows. */
	key: string;
	/** Its tool calls, in order. */
	rows: AgentChatProjectedRow[];
	/** The call running now, which the fold names as it runs. */
	runningKey: string | null;
}

/** The tool calls of the agent's latest turn, as the Chat projects them;
 * none before it ran one. */
export function latestTurnSteps(page: Pick<AgentTimelinePageV1, "rows" | "activeTurn">): AgentTurnSteps | undefined {
	const blocks = projectAgentChatTranscript(splitWaitingInputs(page.rows).rows);
	for (let index = blocks.length - 1; index >= 0; index -= 1) {
		const block = blocks[index];
		if (block?.kind !== "turn") continue;
		const rows = block.rows.filter((row) => row.timeline.item.body.type === "tool");
		if (rows.length === 0) return undefined;
		const running = transcriptTailFacts(blocks, page.activeTurn ?? undefined).activeTurnRunningTool;
		return { key: block.key, rows, runningKey: running?.toolKey ?? null };
	}
	return undefined;
}

/** Where the fold of the agent's latest turn shows in its conversation with
 * the person: last while it responds; once it has answered the person's
 * newest message, closed above that answer; otherwise nowhere, since no
 * message names the turn that wrote it. */
export type AgentTurnStepsPlace = { at: "end" } | { at: "before"; seq: number };

export function turnStepsPlace(
	messages: readonly Pick<TeamMessage, "seq" | "author" | "threadRoot">[] | undefined,
	viewer: PrincipalId,
	responding: boolean,
): AgentTurnStepsPlace | undefined {
	if (responding) return { at: "end" };
	let answer: number | undefined;
	for (let index = (messages?.length ?? 0) - 1; index >= 0; index -= 1) {
		const message = messages?.[index];
		if (message === undefined || message.threadRoot !== undefined) continue;
		if (message.author === viewer) return answer === undefined ? undefined : { at: "before", seq: answer };
		answer = message.seq;
	}
	return undefined;
}
