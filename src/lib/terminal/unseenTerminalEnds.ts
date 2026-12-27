// The last picture and the exit of a free terminal whose program ended while
// nobody could see it. Its Host is gone by the time the pane is shown, so no
// attach can bring those lines back, and they often say why it ended.
import type { HmuxStructuredTerminalAttachReceipt } from "@/lib/ipc";
import type { StructuredTerminalCarrierRecord } from "@/lib/terminal/structuredTerminalRecord";

export interface UnseenTerminalEnd {
	readonly receipt: HmuxStructuredTerminalAttachReceipt;
	/** One whole picture, then the exit. */
	readonly records: readonly StructuredTerminalCarrierRecord[];
}

/** A pane closed before it is shown leaves its end behind; the oldest go. */
const MAX_UNSEEN_ENDS = 32;
const ends = new Map<string, UnseenTerminalEnd>();

export const unseenTerminalEnds = {
	get: (key: string) => ends.get(key),
	delete: (key: string) => ends.delete(key),
};

/** Follows one attachment nobody sees and keeps its end. */
export function keepUnseenTerminalEnd(
	key: string,
	readReceipt: () => HmuxStructuredTerminalAttachReceipt,
): (record: StructuredTerminalCarrierRecord) => void {
	let picture: StructuredTerminalCarrierRecord | undefined;
	return (carrier) => {
		if (carrier.kind === "terminal") {
			const { record } = carrier.decoded;
			if (record.body.case !== "viewportFrame") return;
			// A later attachment has sent no intents that a picture could answer.
			const value = { ...record.body.value, appliedIntentSeq: 0n };
			picture = {
				...carrier,
				decoded: {
					...carrier.decoded,
					record: { ...record, body: { case: "viewportFrame", value } },
				},
			};
			return;
		}
		if (
			!picture ||
			carrier.kind !== "adapter" ||
			carrier.record.kind !== "control" ||
			carrier.record.body?.kind !== "exit"
		) {
			return;
		}
		// The session's own facts are old by then; its picture is not.
		const { session: _session, ...receipt } = readReceipt();
		ends.delete(key);
		ends.set(key, { receipt, records: [picture, carrier] });
		const oldest = ends.keys().next();
		if (ends.size > MAX_UNSEEN_ENDS && !oldest.done) ends.delete(oldest.value);
	};
}
