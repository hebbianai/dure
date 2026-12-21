// The receipts a personal message page carries beside its messages: Sent,
// Read or Answered, by sequence number. An older host sends none, and a
// status this build does not know reads as Sent.
import { count, each, record } from "@/lib/team/client/wireReaders";
import type { TeamMessage } from "@/lib/team/teamModel";

/** `messages` with the receipt the page's `receipts` holds for each. */
export function withReceipts(messages: readonly TeamMessage[], receipts: unknown): TeamMessage[] {
	const bySeq = new Map(each(receipts, (item) => {
		const receipt = record(item);
		if (!receipt || !count(receipt.seq)) return undefined;
		const status: NonNullable<TeamMessage["receipt"]> = receipt.status === "read" || receipt.status === "answered" ? receipt.status : "sent";
		return { seq: receipt.seq, status };
	}).map(({ seq, status }) => [seq, status] as const));
	return messages.map((message) => {
		const receipt = bySeq.get(message.seq);
		return receipt ? { ...message, receipt } : message;
	});
}
