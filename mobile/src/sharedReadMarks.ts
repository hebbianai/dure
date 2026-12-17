/**
 * What the person reads on this phone, told to the computer (#2056): the
 * agent's read mark rises on the backend that hosts it, so the desktop
 * reads the result as read too. A result counts as read here when the
 * person dismisses its card or sees its agent's screen (`seenResults.ts`).
 *
 * Only for a row whose computer raises marks (`mark_read`) and names the
 * agent's turn count (`HomeRow.read`): the mark says "read through the
 * newest finished turn" in that count, never a time, so neither clock plays
 * a part. A mark only rises, so a lost answer is simply sent again the next
 * time the person sees the agent.
 */

import { invoke } from "@tauri-apps/api/core";
import { resultRead } from "@/lib/agents/agentReadMarks";
import { queueKey } from "./chatQueue";
import type { HomeRow } from "./homeProjection";
import { createSeenResults, type SeenResultsRecord } from "./seenResults";

/** One mark to raise on one computer. */
export interface ReadMarkTarget {
	readonly hubId: string;
	readonly agentId: string;
	readonly terminalEpoch: string;
	readonly readThrough: number;
}

/** The mark that reads `view`'s agent through its newest finished turn, when
 * its computer takes one and does not already read that far. */
export function readMarkTarget(view: HomeRow): ReadMarkTarget | undefined {
	const source = view.row.source;
	const read = view.read;
	if (source.kind !== "hub" || source.session.mark_read !== true || !read) return undefined;
	const agentId =
		view.agentId ?? (source.session.agent_chat ? source.session.session_id : undefined);
	if (!agentId || resultRead(read) === true) return undefined;
	return {
		hubId: source.hubId,
		agentId,
		terminalEpoch: read.terminalEpoch,
		readThrough: read.turns,
	};
}

/** The mark for the row whose card key (`FinishedCard.key`) is `key`. */
export function readMarkTargetOf(
	rows: readonly HomeRow[],
	key: string,
): ReadMarkTarget | undefined {
	const view = rows.find(({ row: { source } }) => {
		if (source.kind !== "hub") return false;
		const { box_id, workspace_id, session_id } = source.session;
		return queueKey(source.hubId, box_id, workspace_id, session_id) === key;
	});
	return view && readMarkTarget(view);
}

/** Raise the mark on its computer (`MarkAgentReadV1`). Its answer says what
 * the computer holds now; this phone needs none of it. */
function sendReadMark({ hubId, agentId, terminalEpoch, readThrough }: ReadMarkTarget) {
	return invoke("hub_mark_agent_read", {
		id: hubId,
		input: { agentId, terminalEpoch, readThrough },
	});
}

/** Sends each mark once while it is on its way. */
export function createReadMarkWriter(
	send: (target: ReadMarkTarget) => Promise<unknown> = sendReadMark,
): (target: ReadMarkTarget | undefined) => void {
	const sending = new Set<string>();
	return (target) => {
		if (!target) return;
		const key = JSON.stringify([
			target.hubId,
			target.agentId,
			target.terminalEpoch,
			target.readThrough,
		]);
		if (sending.has(key)) return;
		sending.add(key);
		// A failure stays this phone's own record; the next sight sends again.
		void send(target)
			.catch(() => undefined)
			.finally(() => sending.delete(key));
	};
}

/** This phone's seen record (`seenResults.ts`), telling each agent's
 * computer what the person saw or dismissed, by the rows home lists now. */
export function createSharedSeenResults(rows: () => readonly HomeRow[]): SeenResultsRecord {
	const write = createReadMarkWriter();
	return createSeenResults(localStorage, Date.now, document, (key) =>
		write(readMarkTargetOf(rows(), key)),
	);
}
