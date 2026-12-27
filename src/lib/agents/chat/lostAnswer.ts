import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import { cloudContactLost } from "../../../../cli/lib/contracts/agent-session-exit.mjs";

/** Whether the lost answer of a cloud turn came after Dure asked for it, or
 * won't. */
export type LostAnswer = "arrived" | "missed";

/** What became of Dure's question for the answer of the lost turn `lost`,
 * read from the rows after it: the input whose ID names that row
 * (`CODEX_CLOUD_ANSWER_INPUT_PREFIX` in dure-app), also under the second ID
 * Dure queues input again with. */
export function lostAnswer(
	journal: readonly AgentTimelineRowV1[],
	lost: AgentTimelineRowV1,
): LostAnswer | undefined {
	if (!cloudContactLost(lost.item.body)?.followed) return undefined;
	const id = `cloud-answer-${lost.item.itemId}`;
	let asked = false;
	let turn: string | null = null;
	let became: LostAnswer | undefined;
	for (const { item } of journal.slice(journal.indexOf(lost) + 1)) {
		const { body } = item;
		const starts = body.type === "lifecycle" && body.state === "turn_started";
		if (item.clientMessageId !== id && item.clientMessageId !== `${id}-queued`) {
			// Another turn began, and nobody asks after that.
			if (starts && !asked) return "missed";
			if (turn === null || item.turnId !== turn) continue;
		}
		if (body.type === "queued_input") {
			asked = true;
			became = body.state === "canceled" ? "missed" : undefined;
		} else if (starts) {
			asked = true;
			turn = item.turnId;
			became = undefined;
		} else if (body.type === "lifecycle") {
			if (body.state === "turn_completed") became = "arrived";
			else if (body.state === "turn_failed" || body.state === "turn_canceled" || cloudContactLost(body))
				became = "missed";
		}
	}
	return became;
}
