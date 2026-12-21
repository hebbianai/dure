import { count, each, record } from "@/lib/team/client/wireReaders";
import type { TeamMessage } from "@/lib/team/teamModel";

/** Receipts describe only messages on this page. Unknown statuses stay Sent. */
export function messagesWithReceipts(messages: TeamMessage[], value: unknown): TeamMessage[] {
	const receipts = new Map(each(value, (item) => {
		const receipt = record(item);
		if (!receipt || !count(receipt.seq)) return undefined;
		const status: NonNullable<TeamMessage["receipt"]> = receipt.status === "read" || receipt.status === "answered" ? receipt.status : "sent";
		return { seq: receipt.seq, status };
	}).map(({ seq, status }) => [seq, status] as const));
	return messages.map((message) => {
		const receipt = receipts.get(message.seq);
		return receipt ? { ...message, receipt } : message;
	});
}
