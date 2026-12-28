import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { remoteQuote } from "@/lib/interactions/framedMessage";
import { firstId } from "../../../../cli/lib/contracts/agent-input-shown-once.mjs";

/** What the join reads of a projected row (`AgentChatProjectedRow`). */
interface Row {
	key: string;
	timeline: AgentTimelineRowV1;
}

/** What it reads of a transcript block (`AgentChatTranscriptBlock`). */
type Block = { kind: "turn"; rows: Row[] } | { kind: "row"; row: Row };

/** The code of the row in which Dure says that a message's delivery could
 * not be confirmed (`AGENT_INPUT_UNCONFIRMED_ERROR_CODE` in the backend). The
 * activity feed names it as the cause of the turn that ended so. */
export const DELIVERY_UNCONFIRMED_CODE = "agent_conversation_turn_unconfirmed";

/** What the backend writes there when a local agent never answered the
 * hand-over (`AGENT_INPUT_UNCONFIRMED_WORDS` in
 * `crates/dure-app/src/agent_timeline.rs`). A cloud's agent has its own. */
export const DELIVERY_UNCONFIRMED_WORDS =
	"Message delivery could not be confirmed. Check the conversation before sending again.";

/** Whether `row` is Dure's word that the delivery of the message it names
 * could not be confirmed (#4301): its provider never answered when Dure
 * handed it over, as the start of a turn (#4817) or from the queue. The
 * phone's chat asks this of its own rows. */
export function isDeliveryUnconfirmedRow({
	item,
}: {
	readonly item: Pick<AgentTimelineRowV1["item"], "body" | "clientMessageId">;
}): boolean {
	return (
		item.body.type === "error" &&
		item.body.code === DELIVERY_UNCONFIRMED_CODE &&
		item.clientMessageId !== null
	);
}

/** Whether `row` is Dure's record that the provider's own event stream later
 * confirmed delivery of `clientMessageId` (#4301). */
export function isDeliveryConfirmedRow({
	item,
}: {
	readonly item: Pick<AgentTimelineRowV1["item"], "body" | "clientMessageId">;
}): boolean {
	return (
		item.body.type === "provider_evidence" &&
		item.body.namespace === "dure.delivery" &&
		item.body.kind === "confirmed" &&
		item.clientMessageId !== null
	);
}

function tookBackFallback(row: AgentTimelineRowV1): boolean {
	const { body } = row.item;
	return (
		body.type === "provider_evidence" &&
		typeof body.value === "object" &&
		body.value !== null &&
		!Array.isArray(body.value) &&
		(body.value as Record<string, unknown>).tookBackFallback === true
	);
}

function confirmedSets(deltaRows: readonly AgentTimelineRowV1[]): {
	confirmed: Map<string, number>;
	tookBack: Map<string, number>;
} | null {
	let confirmed: Map<string, number> | undefined;
	let tookBack: Map<string, number> | undefined;
	for (const row of deltaRows) {
		if (!isDeliveryConfirmedRow(row) || row.item.clientMessageId === null)
			continue;
		const id = row.item.clientMessageId;
		const seq = row.cursor.sequence;
		confirmed ??= new Map();
		const prev = confirmed.get(id);
		if (prev === undefined || seq > prev) confirmed.set(id, seq);
		if (tookBackFallback(row)) {
			tookBack ??= new Map();
			const prevTook = tookBack.get(id);
			if (prevTook === undefined || seq > prevTook) tookBack.set(id, seq);
		}
	}
	return confirmed
		? { confirmed, tookBack: tookBack ?? new Map() }
		: null;
}

function isFailedTurnRow({ item }: AgentTimelineRowV1): boolean {
	return item.body.type === "lifecycle" && item.body.state === "turn_failed";
}

/** Whether `row` closed the turn of a start that `before`, the row above it,
 * says nobody answered, or says was confirmed since: the store writes the two
 * together (#4817). The store reads its own rows by the same rule
 * (`CLOSED_UNCONFIRMED_SQL` in `crates/dure-app/sqlite/src/agent_timeline.rs`):
 * a live delta brings only the confirmation, so a page read before it settles
 * its rows here. */
function closesUnconfirmedStart(
	row: AgentTimelineRowV1,
	before: AgentTimelineRowV1 | undefined,
): boolean {
	return (
		before !== undefined &&
		isFailedTurnRow(row) &&
		(isDeliveryUnconfirmedRow(before) || isDeliveryConfirmedRow(before)) &&
		before.cursor.sequence === row.cursor.sequence - 1 &&
		before.item.clientMessageId === row.item.clientMessageId
	);
}

function confirmedRowBody(row: AgentTimelineRowV1): AgentTimelineRowV1["item"]["body"] | undefined {
	const id = row.item.clientMessageId;
	if (id === null) return undefined;
	// A start nobody answered has two rows: the one that says so, and the one
	// that closed its turn.
	if (isDeliveryUnconfirmedRow(row) || isFailedTurnRow(row)) {
		return {
			type: "provider_evidence",
			namespace: "dure.delivery",
			kind: "confirmed",
			value: { clientMessageId: id },
		};
	}
	if (row.item.body.type === "queued_input" && firstId(id) !== undefined) {
		return {
			type: "provider_evidence",
			namespace: "dure.delivery",
			kind: "confirmed",
			value: { queuedClientMessageId: id },
		};
	}
	return undefined;
}

/** Whether only a fresh `Tail` read can settle what a live `after` delta
 * confirmed: it took back a fallback whose original notice was already
 * projected away as `dure.delivery` / `refused_steer` on an earlier read, and
 * that read restores the notice's markdown; or the page begins with a failed
 * turn's end of the confirmed message, and the row above, which says whose end
 * it is (`closesUnconfirmedStart`), is not loaded. */
export function needsResetForConfirmedDelivery(
	rows: readonly AgentTimelineRowV1[],
	deltaRows: readonly AgentTimelineRowV1[],
): boolean {
	const sets = confirmedSets(deltaRows);
	if (!sets) return false;
	const first = rows[0];
	if (
		first &&
		isFailedTurnRow(first) &&
		first.cursor.sequence < (sets.confirmed.get(first.item.clientMessageId ?? "") ?? 0)
	) {
		return true;
	}
	if (sets.tookBack.size === 0) return false;
	return rows.some(({ cursor, item }) => {
		const id = item.clientMessageId;
		if (id === null) return false;
		const confirmedSeq = sets.tookBack.get(id);
		return (
			confirmedSeq !== undefined &&
			cursor.sequence < confirmedSeq &&
			item.body.type === "provider_evidence" &&
			item.body.namespace === "dure.delivery" &&
			item.body.kind === "refused_steer"
		);
	});
}

/** Reconciles two reads of the same sequence when one holds an unsettled
 * unconfirmed/fallback row and the other holds its `dure.delivery` /
 * `confirmed` projection: keeps the settled row (#4301). */
export function reconcileSettledDeliveryRow(
	left: AgentTimelineRowV1,
	right: AgentTimelineRowV1,
	equal: (a: unknown, b: unknown) => boolean,
): AgentTimelineRowV1 | undefined {
	for (const [unsettled, settled] of [
		[left, right],
		[right, left],
	] as const) {
		const body = confirmedRowBody(unsettled);
		if (!body) continue;
		const projected: AgentTimelineRowV1 = {
			...unsettled,
			item: { ...unsettled.item, body },
		};
		if (equal(projected, settled)) return settled;
	}
	return undefined;
}

/** Rewrites retained rows that a later `dure.delivery` / `confirmed` evidence
 * row in `deltaRows` settled, matching the store's `Tail` projection while
 * preserving every cursor and item ID. Only rows strictly before the
 * confirmation's sequence are rewritten, and fallback `queued_input` rows are
 * only rewritten when the confirmation recorded `tookBackFallback: true`. */
export function settleConfirmedDeliveries(
	rows: AgentTimelineRowV1[],
	deltaRows: readonly AgentTimelineRowV1[],
): AgentTimelineRowV1[] {
	const sets = confirmedSets(deltaRows);
	if (!sets) return rows;
	let changed = false;
	const settled = rows.map((row, at) => {
		const id = row.item.clientMessageId;
		if (id === null) return row;
		const confirmedSeq = sets.confirmed.get(id);
		if (
			confirmedSeq !== undefined &&
			row.cursor.sequence < confirmedSeq &&
			(isDeliveryUnconfirmedRow(row) || closesUnconfirmedStart(row, rows[at - 1]))
		) {
			changed = true;
			return {
				...row,
				item: {
					...row.item,
					body: {
						type: "provider_evidence" as const,
						namespace: "dure.delivery",
						kind: "confirmed",
						value: { clientMessageId: id },
					},
				},
			};
		}
		const original =
			row.item.body.type === "queued_input" ? firstId(id) : undefined;
		const tookBackSeq =
			original !== undefined ? sets.tookBack.get(original) : undefined;
		if (tookBackSeq !== undefined && row.cursor.sequence < tookBackSeq) {
			changed = true;
			return {
				...row,
				item: {
					...row.item,
					body: {
						type: "provider_evidence" as const,
						namespace: "dure.delivery",
						kind: "confirmed",
						value: { queuedClientMessageId: id },
					},
				},
			};
		}
		return row;
	});
	return changed ? settled : rows;
}

/** A message, including a link's framed message from a remote agent.
 * An inbox reminder without a quoted message is only a notice. */
export function isDeliveryMessageRow({ item }: {
	readonly item: Pick<AgentTimelineRowV1["item"], "body">;
}): boolean {
	const { body } = item;
	return (body.type === "message" && body.role === "user") ||
		(body.type === "notice" && body.notice.kind === "remote_message" && remoteQuote(body.markdown)?.ends === true);
}

const NOWHERE: ReadonlySet<string> = new Set();

/** Puts Dure's word that a message's delivery could not be confirmed under
 * that message: the row leaves its place, wherever in the page the missing
 * answer became known, and `under` holds the key of the message's row. Where
 * the page does not hold the message, or holds it as something other than a
 * sendable message, the row stays and `under` holds its own key: it says so
 * alone.
 *
 * A conversation in a cloud (`place`) keeps the row as its backend wrote
 * it: its cloud may hold what this conversation does not show, so the
 * sentence would send its person to the wrong place. */
export function joinUnconfirmedDeliveries<B extends Block>(
	blocks: B[],
	place?: { kind: string } | null,
): { blocks: B[]; under: ReadonlySet<string> } {
	if (place?.kind === "cloud") return { blocks, under: NOWHERE };
	const named = new Set<string>();
	const shown = new Set<string>();
	for (const block of blocks) {
		for (const { timeline } of block.kind === "turn" ? block.rows : [block.row]) {
			const id = timeline.item.clientMessageId;
			if (id === null) continue;
			if (isDeliveryUnconfirmedRow(timeline)) named.add(id);
			else if (isDeliveryMessageRow(timeline)) shown.add(id);
		}
	}
	if (named.size === 0) return { blocks, under: NOWHERE };
	const under = new Set<string>();
	/** Whether the row stays where it is; a row the line stands under is noted. */
	const stays = ({ key, timeline }: Row): boolean => {
		const id = timeline.item.clientMessageId;
		if (id === null || !named.has(id)) return true;
		if (isDeliveryUnconfirmedRow(timeline)) {
			if (shown.has(id)) return false;
			under.add(key);
		} else if (isDeliveryMessageRow(timeline)) under.add(key);
		return true;
	};
	const joined = blocks.flatMap((block): B[] => {
		if (block.kind === "row") return stays(block.row) ? [block] : [];
		const rows = block.rows.filter(stays);
		return [rows.length === block.rows.length ? block : { ...block, rows }];
	});
	return { blocks: joined, under };
}
