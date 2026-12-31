// The receipts and quiet interim progress a personal message page carries
// beside its messages. An older host sends neither. Keep the message when
// there is no receipt we understand.
import { count, each, record, text } from "@/lib/team/client/wireReaders";
import type { TeamConversationProgress, TeamMessage } from "@/lib/team/teamModel";

/** `messages` with the receipt the page's `receipts` holds for each. */
function withReceipts(messages: readonly TeamMessage[], receipts: unknown, deliveries: unknown): TeamMessage[] {
	const bySeq = new Map(each(receipts, (item) => {
		const receipt = record(item);
		if (!receipt || !count(receipt.seq)) return undefined;
		const { status } = receipt;
		if (status !== "sent" && status !== "read" && status !== "answered") return undefined;
		return { seq: receipt.seq, status: status === "sent" && receipt.inSession === true ? "inSession" : status } as const;
	}).map(({ seq, status }) => [seq, status] as const));
	const agents = new Map(each(deliveries, (item) => {
		const row = record(item);
		if (!row || !count(row.seq) || typeof row.previouslyTaken !== "boolean") return undefined;
		const { seq, previouslyTaken, retractionTaken } = row;
		return { seq, delivery: { previouslyTaken, ...(typeof retractionTaken === "boolean" ? { retractionTaken } : {}) } };
	}).map(({ seq, delivery }) => [seq, delivery] as const));
	return messages.map((message) => {
		const receipt = bySeq.get(message.seq);
		const agentDelivery = agents.get(message.seq);
		return { ...message, ...(receipt ? { receipt } : {}), ...(agentDelivery ? { agentDelivery } : {}) };
	});
}

function positiveTimestamp(value: unknown): number | undefined {
	return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : undefined;
}

/** Reads optional quiet interim progress projected onto a personal message page. */
function readConversationProgress(value: unknown): TeamConversationProgress | undefined {
	const doc = record(value);
	if (!doc) return undefined;
	// Older hosts mixed transcript excerpts with deliberate progress updates.
	const summary = doc.explicit === true && text(doc.summary) ? doc.summary.trim() || undefined : undefined;
	const updatedAtMs = positiveTimestamp(doc.updatedAtMs);
	const activityAtMs = positiveTimestamp(doc.activityAtMs);
	if (summary === undefined && activityAtMs === undefined) return undefined;
	return {
		...(summary !== undefined ? { summary } : {}),
		...(updatedAtMs !== undefined ? { updatedAtMs } : {}),
		...(activityAtMs !== undefined ? { activityAtMs } : {}),
	};
}

/** Reads a `messages` answer body with its personal receipts and optional quiet progress. */
export function readPersonalMessagePage<Checked>(
	body: Record<string, unknown>,
	readOne: (value: unknown) => TeamMessage | undefined,
	checked: Checked | undefined,
) {
	const progress = readConversationProgress(body.progress);
	return {
		answer: "messages" as const,
		messages: withReceipts(each(body.messages, readOne), body.receipts, body.agentDeliveries),
		...(progress ? { progress } : {}),
		more: body.more === true,
		...(count(body.missing) ? { missing: body.missing } : {}),
		...(checked ? { checked } : {}),
	};
}
