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

/** Which turn a fold shows: the one running now, or the newest finished one
 * that wrote to the person. An agent answers the person with `dure notify`,
 * so the turn that ran it is the one that wrote its answer, even when the
 * agent went on with a turn of its own; no message names its turn. */
export type AgentTurnStepsOf = "running" | "answer";

const isTool = (row: AgentChatProjectedRow) => row.timeline.item.body.type === "tool";
const NOTIFY = /\bdure\s+notify\b/;
const wroteToPerson = (row: AgentChatProjectedRow) => {
	const { body } = row.timeline.item;
	return body.type === "tool" && NOTIFY.test(JSON.stringify(body.input ?? null));
};

/** The tool calls of that turn, as the Chat projects them; none when it is
 * not in the page or ran no tool. */
export function turnSteps(
	page: Pick<AgentTimelinePageV1, "rows" | "activeTurn">,
	of: AgentTurnStepsOf,
): AgentTurnSteps | undefined {
	const blocks = projectAgentChatTranscript(splitWaitingInputs(page.rows).rows);
	for (let index = blocks.length - 1; index >= 0; index -= 1) {
		const block = blocks[index];
		if (block?.kind !== "turn") continue;
		// The newest turn is the running one, or nothing runs that the page holds.
		if (of === "running" && block.state !== "active") return undefined;
		if (of === "answer" && (block.state === "active" || !block.rows.some(wroteToPerson))) continue;
		const rows = block.rows.filter(isTool);
		if (rows.length === 0) return undefined;
		const running =
			of === "running" ? transcriptTailFacts(blocks, page.activeTurn ?? undefined).activeTurnRunningTool : null;
		return { key: block.key, rows, runningKey: running?.toolKey ?? null };
	}
	return undefined;
}

/** Where the fold shows in the agent's conversation with the person: last
 * while it responds, after the newest message, so each new message moves it
 * and the timeline follows; once it has answered the person's newest
 * message, closed above that answer; otherwise nowhere. */
export type AgentTurnStepsPlace = { at: "end"; after: number | undefined } | { at: "before"; seq: number };

export function turnStepsPlace(
	messages: readonly Pick<TeamMessage, "seq" | "author" | "threadRoot">[] | undefined,
	viewer: PrincipalId,
	responding: boolean,
): AgentTurnStepsPlace | undefined {
	let answer: number | undefined;
	for (let index = (messages?.length ?? 0) - 1; index >= 0; index -= 1) {
		const message = messages?.[index];
		if (message === undefined || message.threadRoot !== undefined) continue;
		if (responding) return { at: "end", after: message.seq };
		if (message.author === viewer) return answer === undefined ? undefined : { at: "before", seq: answer };
		answer = message.seq;
	}
	return responding ? { at: "end", after: undefined } : undefined;
}
