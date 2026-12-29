import { cutNoticeMessages, openWorkMessage } from "@/lib/agents/attachmentPrompt";
import { fnv1a64Hex } from "@/lib/platform/hash";
import { parseSlashCommandDraft } from "../../../../cli/lib/contracts/slash-command.mjs";
import type { AgentTimelineRowV1 } from "./agentConversationTypes";
import { deletedMessageId } from "./deletedMessage";
import { isDeliveryMessageRow, isDeliveryUnconfirmedRow } from "./unconfirmedDelivery";
import { editedInputIdScope } from "./workMessageDraft";

const RESEND_ID = /-(again-[a-f0-9]{16})-(\d+)(?:-queued)*$/;

export function isResendId(id: string): boolean {
	return RESEND_ID.test(id);
}

function resendKey(original: string) {
	return `again-${fnv1a64Hex(original)}`;
}

/** Use the hub's PressIds::of on both devices, including the turn ID:
 * deliver_input distinguishes a refused start from a refused steer by it.
 * A digest keeps even a resend of a resend within the 64-byte action limit
 * and leaves room for the backend's -queued suffix. Work recognizes replies
 * by the original mention's edit prefix (personal_replies.rs). */
export function resendIds(original: string, refusal = 0) {
	const actionId = `${resendKey(original)}-${refusal}`;
	const scope = editedInputIdScope(original);
	return {
		actionId,
		clientMessageId: `${scope ?? "phone-message"}-${actionId}`,
		turnId: `phone-turn-${actionId}`,
	};
}

type Row = {
	readonly item: Pick<AgentTimelineRowV1["item"], "body" | "clientMessageId">;
};

type Resend = ReturnType<typeof resendIds> & { message: string };

/** Dure's notice of a cut turn can hold several separate messages. Only
 * unwrap a single one, keeping the full prompt (sender, Work instructions
 * and file references). A provider command can arrive without a sender
 * line even from dure send. */
export function singleMessage(markdown: string | null | undefined): string | undefined {
	if (!markdown) return undefined;
	const messages = cutNoticeMessages(markdown);
	return messages.length === 1 ? messages[0] : undefined;
}

/** Join each diagnostic to its own earlier message. A cloud may hold input
 * the page doesn't show. Past a gap the provider's own history can do so too.
 * A queued fallback may stand under a second ID, even after dispatch. */
export function unconfirmedResends(
	rows: readonly Row[],
	{
		cloud, held, queued, refusals,
	}: {
		cloud: boolean;
		held: boolean;
		queued: readonly { clientMessageId: string }[];
		refusals?: ReadonlyMap<string, number>;
	},
) {
	const available = new Map<string, Resend>();
	const sent = new Set<string>();
	const result = { available, sent };
	if (cloud) return result;
	const waiting = new Set(queued.map((each) => each.clientMessageId));
	const queueRows = new Set<string>();
	const named = new Set<string>();
	const copies = new Set<string>();
	const attempts = new Map<string, number>();
	// Another device can have passed more refused receipts than this one.
	// Count the hub's older queue prefix and the backend's fallback suffix.
	function observe(id: string) {
		copies.add(id);
		const match = RESEND_ID.exec(id);
		if (match) attempts.set(match[1]!, Math.max(attempts.get(match[1]!) ?? 0, Number(match[2])));
	}
	for (const id of waiting) observe(id);
	// A message its sender deleted is never offered, also where the page
	// still holds its words (#5097). A copy that was deleted had been sent:
	// its ID is not used a second time.
	const deleted = new Set(rows.flatMap((row) => deletedMessageId(row) ?? []));
	for (const id of deleted) observe(id);
	for (let at = rows.length - 1; at >= 0; at--) {
		const row = rows[at]!;
		const { clientMessageId: id, body } = row.item;
		if (body.type === "history_boundary") break;
		if (!id) continue;
		if (isDeliveryUnconfirmedRow(row)) named.add(id);
		if (body.type === "queued_input") {
			// Only the last state counts. A withdrawn notice supplies no
			// words, even if the journal still includes its whole text.
			if (!queueRows.has(id) && body.state !== "canceled") observe(id);
			queueRows.add(id);
			continue;
		}
		if (!isDeliveryMessageRow(row) || (body.type !== "message" && body.type !== "notice")) continue;
		observe(id);
		if (!named.delete(id) || deleted.has(id)) continue;
		const refusal = refusals?.get(id) ?? 0;
		const ids = resendIds(id, refusal);
		if (copies.has(`${id}-queued`) || (attempts.get(resendKey(id)) ?? -1) >= refusal) {
			sent.add(id);
			continue;
		}
		if (held || waiting.has(id) || (body.type === "message" && body.images?.length)) continue;
		const message = singleMessage(body.markdown);
		if (!message?.trim() || parseSlashCommandDraft(message)) continue;
		// A Work prompt without its mention ID cannot route the answer.
		if (openWorkMessage(message) && !editedInputIdScope(id)) continue;
		if (ids.clientMessageId.length + "-queued".length > 160) continue;
		available.set(id, { ...ids, message });
	}
	return result;
}
