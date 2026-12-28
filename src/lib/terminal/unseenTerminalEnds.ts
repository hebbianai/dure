// The last picture and the exit of a free terminal whose program ended while
// nobody could see it. Its Host is gone by the time the pane is shown, so no
// attach can bring those lines back, and they often say why it ended.
import type { HmuxStructuredTerminalAttachReceipt } from "@/lib/ipc";
import type { StructuredTerminalCarrierRecord } from "@/lib/terminal/structuredTerminalRecord";

interface UnseenTerminalEnd {
	readonly receipt: HmuxStructuredTerminalAttachReceipt;
	/** One whole picture, then the exit. */
	readonly records: readonly StructuredTerminalCarrierRecord[];
}

type TerminalCarrierRecord = Extract<
	StructuredTerminalCarrierRecord,
	{ kind: "terminal" }
>;

/** The attachment that shows a picture later has sent no intents that the
 * picture could answer. */
function unanswered(picture: TerminalCarrierRecord): TerminalCarrierRecord {
	const { record } = picture.decoded;
	if (record.body.case !== "viewportFrame") return picture;
	const value = { ...record.body.value, appliedIntentSeq: 0n };
	return {
		...picture,
		decoded: {
			...picture.decoded,
			record: { ...record, body: { case: "viewportFrame", value } },
		},
	};
}

/** A pane closed before it is shown leaves its end behind; the oldest go. */
const MAX_UNSEEN_ENDS = 32;
const ends = new Map<string, UnseenTerminalEnd>();

export const unseenTerminalEnds = {
	get: (key: string) => ends.get(key),
	delete: (key: string) => ends.delete(key),
};

/** Follows one attachment and keeps its end if nobody sees it. */
export function keepUnseenTerminalEnd(
	key: string,
	unseen: () => boolean,
	readReceipt: () => HmuxStructuredTerminalAttachReceipt,
): (record: StructuredTerminalCarrierRecord) => void {
	let picture: TerminalCarrierRecord | undefined;
	return (carrier) => {
		if (carrier.kind === "terminal") {
			if (carrier.decoded.record.body.case === "viewportFrame") picture = carrier;
			return;
		}
		if (
			!picture ||
			carrier.kind !== "adapter" ||
			carrier.record.kind !== "control" ||
			carrier.record.body?.kind !== "exit" ||
			!unseen()
		) {
			return;
		}
		// The session's own facts are old by then; its picture is not.
		const { session: _session, ...receipt } = readReceipt();
		const { body } = carrier.record;
		const exit = {
			...carrier,
			record: {
				...carrier.record,
				body: { ...body, payload: { ...body.payload, repeated: true as const } },
			},
		};
		ends.delete(key);
		ends.set(key, { receipt, records: [unanswered(picture), exit] });
		const oldest = ends.keys().next();
		if (ends.size > MAX_UNSEEN_ENDS && !oldest.done) ends.delete(oldest.value);
	};
}
