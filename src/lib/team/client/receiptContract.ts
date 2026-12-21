// What became of the person's own messages on a page of messages (the core's
// `MessagePage.receipts`), read at the boundary. An older host sends none.
import { count, type Document, each, record } from "@/lib/team/client/wireReaders";
import type { TeamMessage } from "@/lib/team/teamModel";

type Receipt = NonNullable<TeamMessage["receipt"]>;

/** Each message's receipt on the page, by its `seq`. A status this build
 * does not know reads as Sent. */
function readReceipts(body: Document): ReadonlyMap<number, Receipt> {
	return new Map(
		each(body.receipts, (item) => {
			const receipt = record(item);
			if (!receipt || !count(receipt.seq)) return undefined;
			const status: Receipt = receipt.status === "read" || receipt.status === "answered" ? receipt.status : "sent";
			return { seq: receipt.seq, status };
		}).map(({ seq, status }) => [seq, status] as const),
	);
}

/** The page's messages, each with its receipt where the page has one. */
export function withReceipts(body: Document, messages: readonly TeamMessage[]): TeamMessage[] {
	const receipts = readReceipts(body);
	return messages.map((message) => {
		const receipt = receipts.get(message.seq);
		return receipt ? { ...message, receipt } : message;
	});
}
