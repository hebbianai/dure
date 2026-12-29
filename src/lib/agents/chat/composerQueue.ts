import type { AgentQueuedInputV1, AgentTimelineRowV1 } from "./agentConversationTypes";

type QueueRow = Pick<AgentQueuedInputV1, "clientMessageId" | "preview" | "notice"> & {
	pending?: boolean;
};

/** A retained edit stands in for its original, even after cancellation.
 * A notice stays actionable and never becomes an editable message. */
export function composerQueue(
	queued: readonly AgentQueuedInputV1[],
	edits: readonly QueueRow[] = [],
	timeline?: readonly AgentTimelineRowV1[],
) {
	const rows = new Map<string, QueueRow>();
	for (const edit of edits) rows.set(edit.clientMessageId, { ...edit, pending: true });
	for (const input of queued) {
		if (input.notice || !rows.has(input.clientMessageId)) rows.set(input.clientMessageId, input);
	}
	const collapsible = rows.size > 3;
	return {
		rows: [...rows.values()],
		collapsible,
		since: collapsible && timeline ? oldestQueuedAt(queued, timeline) : undefined,
	};
}

/** The queue page has positions, not times. Match the latest admission of
 * each waiting input. A newer entry cannot date a head outside the loaded
 * timeline, and a requeued input can take a place ahead of older entries. */
function oldestQueuedAt(queued: readonly AgentQueuedInputV1[], timeline: readonly AgentTimelineRowV1[]) {
	const head = queued[0]?.clientMessageId;
	if (!head) return;
	const waiting = new Set(queued.map((input) => input.clientMessageId));
	let oldest: number | undefined;
	let headKnown = false;
	for (let i = timeline.length - 1; i >= 0 && waiting.size; i--) {
		const { clientMessageId, body, createdAtMs } = timeline[i].item;
		if (body.type !== "queued_input" || !clientMessageId || !waiting.delete(clientMessageId)) continue;
		if (body.state !== "queued") continue;
		if (clientMessageId === head) headKnown = true;
		oldest = Math.min(oldest ?? createdAtMs, createdAtMs);
	}
	return headKnown ? oldest : undefined;
}
