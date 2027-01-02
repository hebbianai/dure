/**
 * What the person reads on this phone, told to the computer (#2056): the
 * agent's read mark rises on the backend that hosts it, so the desktop
 * reads the result as read too. A result counts as read here when the
 * person sees its agent's screen (`seenResults.ts`).
 *
 * Only for a row whose computer raises marks (`mark_read`) and names the
 * agent's turn count (`HomeRow.read`): the mark says "read through the
 * newest finished turn" in that count, never a time, so neither clock plays
 * a part. A mark only rises, so a lost answer is simply sent again the next
 * time the person sees the agent.
 */

import { invoke } from "@tauri-apps/api/core";
import { resultRead } from "@/lib/agents/agentReadMarks";
import { agentKey } from "./allSessions";
import {
	type HomeRow,
	markedAgentId,
	readMarkKey,
	type SentReadMarks,
	seenHere,
} from "./homeProjection";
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
	if (source.kind !== "hub" || !source.reachable || source.session.mark_read !== true || !read) return undefined;
	const agentId = markedAgentId(view);
	if (!agentId || resultRead(read) === true) return undefined;
	return {
		hubId: source.hubId,
		agentId,
		terminalEpoch: read.terminalEpoch,
		readThrough: read.turns,
	};
}

/** A row's agent key (`agentKey`). */
function cardKey(view: HomeRow): string | undefined {
	const source = view.row.source;
	return source.kind === "hub" ? agentKey(source) : undefined;
}

/** The mark for the row whose agent key (`agentKey`) is `key`. */
export function readMarkTargetOf(
	rows: readonly HomeRow[],
	key: string,
): ReadMarkTarget | undefined {
	const view = rows.find((row) => cardKey(row) === key);
	return view && readMarkTarget(view);
}

/** The computer's answer to a mark (`hub_mark_agent_read`). */
export interface ReadMarkOutcome {
	readonly applied: boolean;
	/** The count's mark as the computer holds it now. */
	readonly readThrough: number | null;
	/** Why it was not applied: `agent_unknown`, `invalid_request` or
	 * `unavailable`, or a word a newer computer adds. */
	readonly code: string | null;
}

/** Raise the mark on its computer (`MarkAgentReadV1`). */
function sendReadMark({
	hubId,
	agentId,
	terminalEpoch,
	readThrough,
}: ReadMarkTarget): Promise<ReadMarkOutcome> {
	return invoke<ReadMarkOutcome>("hub_mark_agent_read", {
		id: hubId,
		input: { agentId, terminalEpoch, readThrough },
	});
}

/** Refusals asking again cannot change: the computer keeps no mark of the agent. */
const FINAL_REFUSALS: ReadonlySet<string> = new Set(["agent_unknown", "invalid_request"]);

/** The marks this phone writes, and what it sent. */
export interface ReadMarkWriter {
	/** Raise `target` on its computer. */
	write(target: ReadMarkTarget | undefined): void;
	/** Every mark this phone sent, by count (`readMarkKey`), as far as it or
	 * its computer's answer reads. */
	sent(): SentReadMarks;
}

/** Sends a mark only past what its computer said it holds, once while it is
 * on its way, and never again for an agent the computer keeps no mark of. A
 * failed send is sent again the next time the person sees the agent. */
export function createReadMarkWriter(
	send: (target: ReadMarkTarget) => Promise<ReadMarkOutcome> = sendReadMark,
): ReadMarkWriter {
	/** What each computer said it holds, by hub, agent and count. */
	const held = new Map<string, number>();
	/** What the person read here, by count: the computer's next catalog
	 * carries it, and until then it counts here. */
	const sent = new Map<string, number>();
	/** The agents a computer keeps no mark of, by hub and agent. */
	const refused = new Set<string>();
	const sending = new Set<string>();
	const write = (target: ReadMarkTarget | undefined) => {
		if (!target) return;
		const agent = JSON.stringify([target.hubId, target.agentId]);
		const count = readMarkKey(target.hubId, target.agentId, target.terminalEpoch);
		sent.set(count, Math.max(sent.get(count) ?? -1, target.readThrough));
		const key = `${count}\u0000${target.readThrough}`;
		if (refused.has(agent) || (held.get(count) ?? -1) >= target.readThrough || sending.has(key)) {
			return;
		}
		sending.add(key);
		void send(target)
			.then((outcome) => {
				// The computer may hold more (another screen read further) or less
				// (it holds a mark to the turns finished): either way it was told.
				if (outcome.applied) {
					const answered = outcome.readThrough ?? -1;
					held.set(count, Math.max(held.get(count) ?? -1, target.readThrough, answered));
					sent.set(count, Math.max(sent.get(count) ?? -1, answered));
				} else if (outcome.code && FINAL_REFUSALS.has(outcome.code)) {
					refused.add(agent);
				}
			})
			.catch(() => undefined)
			.finally(() => sending.delete(key));
	};
	return { write, sent: () => sent };
}

/** This phone's seen record (`seenResults.ts`) and the marks it raises. */
export interface SharedSeenResults extends SeenResultsRecord {
	/**
	 * The marks this phone sent (`ReadMarkWriter.sent`), after raising each
	 * one its own record says the person saw here and the row's mark does not
	 * read yet. That covers a result that landed while they watched its
	 * agent, which no catalog showed then, and a result they saw before a
	 * failed send or a relaunch.
	 */
	readMarks(): SentReadMarks;
}

/** This phone's seen record (`seenResults.ts`), telling each agent's
 * computer what the person saw, by the rows home lists now.
 * `heldAgent` names the agents on a full Host's account (`heldAgentKey`). */
export function createSharedSeenResults(
	rows: () => readonly HomeRow[],
	heldAgent?: (hubId: string, sessionId: string) => string | undefined,
): SharedSeenResults {
	const marks = createReadMarkWriter();
	const record = createSeenResults(
		localStorage,
		Date.now,
		document,
		(key) => marks.write(readMarkTargetOf(rows(), key)),
		heldAgent,
	);
	return {
		...record,
		readMarks() {
			if (document.visibilityState === "hidden") return marks.sent();
			const seen = record.current();
			for (const view of rows()) {
				const key = cardKey(view);
				const target = readMarkTarget(view);
				if (key && target && view.activityAt !== undefined && seenHere(seen, key, view))
					marks.write(target);
			}
			return marks.sent();
		},
	};
}
