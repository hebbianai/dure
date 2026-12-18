/**
 * The last answer of each agent home lists as recently finished, read from
 * the computer that runs it, where that agent keeps it:
 *
 * - **A terminal agent's** is its transcript's `final_response`: the
 *   computer's own reader marks it, and only while the agent's latest turn is
 *   complete. It is asked with `limit: 0`, which carries that answer and the
 *   cursor and no messages, and with the previous cursor, so a turn that has
 *   not moved is answered `unchanged` without the computer reading the
 *   transcript.
 * - **A chat-owned agent's** is in its timeline's newest page, the one its
 *   chat opens with (`finalAnswer`). It has no transcript to read.
 *
 * Conversations stay out of the catalog on purpose (reading one scans a
 * provider file), so this asks only for as many agents as home has cards for,
 * and once per finished turn: again only when the row's activity or process
 * moves. An agent whose turn left no answer gives its place to the next one.
 */

import { AGENT_CHAT_PAGE, finalAnswer } from "./agentChat";
import { type FinishedCard, RECENTLY_FINISHED_LIMIT } from "./homeProjection";
import type { ConversationCursor, ipc } from "./ipc";
import { chatBlocks, type ChatInline } from "./chatMarkdown";

/** Longer first lines are cut here; the card shows one line anyway. */
const MAX_LINE_CHARS = 280;

export interface FinalResponseReader {
	/**
	 * Home has these finished agents, newest first: read their answers, once
	 * per turn, until its cards are filled. An agent no longer listed is
	 * forgotten, so when it finishes again its card waits for the new answer
	 * instead of showing the last one.
	 */
	observe(cards: readonly FinishedCard[]): void;
	/** The first line of each listed agent's answer, by card key, as far as read. */
	lines(): Readonly<Record<string, string>>;
	dispose(): void;
}

/** The requests a computer answers for an agent's last words with. */
type AnswerRequests = Pick<typeof ipc, "hubConversationTranscript" | "hubAgentChatTimeline">;

/** What one read found: the last answer, none when the turn left none, and
 * the cursor to read on from. */
interface AnswerRead {
	readonly text?: string;
	readonly cursor?: ConversationCursor;
}

/** The refusals of a computer that could not look just now, not of an agent
 * without an answer. */
const ASK_AGAIN: ReadonlySet<string> = new Set(["unavailable", "probe_timeout"]);

/** A refused read: no answer, unless the computer is to be asked again. */
function refusedRead(code: string | null | undefined): AnswerRead {
	if (code && ASK_AGAIN.has(code)) throw new Error(code);
	return {};
}

/** Read what `source`'s agent last answered. Undefined when the computer had
 * nothing new to say, so what is known stands. Rejects when the read was lost
 * or the computer could not look just now: it is to be asked again. */
async function readAnswer(
	computer: AnswerRequests,
	{ hubId, session }: FinishedCard["source"],
	cursor: ConversationCursor | undefined,
): Promise<AnswerRead | undefined> {
	if (session.agent_chat === true) {
		const target = { boxId: session.box_id, agentId: session.session_id };
		const answer = await computer.hubAgentChatTimeline(hubId, target, undefined, AGENT_CHAT_PAGE);
		if (answer.outcome === "timeline" && answer.timeline)
			return { text: finalAnswer(answer.timeline) };
		return answer.outcome === "refused" ? refusedRead(answer.code) : undefined;
	}
	const target = {
		boxId: session.box_id,
		workspaceId: session.workspace_id,
		sessionId: session.session_id,
	};
	const answer = await computer.hubConversationTranscript(hubId, target, cursor, 0);
	if (answer.outcome === "transcript")
		return { text: answer.final_response ?? undefined, cursor: answer.cursor ?? undefined };
	return answer.outcome === "refused" ? refusedRead(answer.code) : undefined;
}

interface Entry {
	/** The agent as home last listed it: a read asks for this one. */
	card: FinishedCard;
	/** That row's activity and process, which a read answers for. */
	observed: string;
	/** What was `observed` when the last answered read went out. A row that
	 * moved since, or whose read was lost, is asked again. */
	answered?: string;
	cursor?: ConversationCursor;
	line?: string;
	reading: boolean;
}

/** @param changed is told, after a read lands, that `lines()` changed. */
export function createFinalResponseReader(options: {
	readonly computer: AnswerRequests;
	readonly changed: () => void;
}): FinalResponseReader {
	const entries = new Map<string, Entry>();
	let disposed = false;

	const lines = (): Record<string, string> => {
		const known: Record<string, string> = {};
		for (const [key, entry] of entries) if (entry.line) known[key] = entry.line;
		return known;
	};

	function read(entry: Entry): void {
		const { key, source } = entry.card;
		const { observed } = entry;
		entry.reading = true;
		void readAnswer(options.computer, source, entry.cursor).then(
			(answer) => {
				if (disposed || entries.get(key) !== entry) return;
				entry.reading = false;
				entry.answered = observed;
				const before = entry.line;
				if (answer) {
					// Read there, if the agent is still that computer's card.
					entry.cursor =
						entry.card.source.hubId === source.hubId ? answer.cursor : undefined;
					entry.line = answer.text ? answerLine(answer.text) : undefined;
				}
				fillPlaces();
				if (entry.line !== before) options.changed();
			},
			() => {
				if (disposed || entries.get(key) !== entry) return;
				// The next look at home asks again.
				entry.reading = false;
				entry.answered = undefined;
			},
		);
	}

	/** Read the newest listed agents until home's cards are spoken for: by an
	 * answer, or by a read still out. Entries stand in the listed order. */
	function fillPlaces(): void {
		let places = RECENTLY_FINISHED_LIMIT;
		for (const entry of entries.values()) {
			if (places === 0) return;
			if (!entry.reading && entry.answered !== entry.observed) read(entry);
			if (entry.reading || entry.line) places -= 1;
		}
	}

	return {
		observe(cards) {
			if (disposed) return;
			const listed = cards.map((card): Entry => {
				const observed = JSON.stringify([
					card.view.activityAt,
					card.source.session.terminal_epoch,
				]);
				const known = entries.get(card.key);
				if (!known) return { card, observed, reading: false };
				// Another computer lists the agent now: its answer stays, and
				// where that computer was read to says nothing to this one.
				if (known.card.source.hubId !== card.source.hubId) known.cursor = undefined;
				return Object.assign(known, { card, observed });
			});
			entries.clear();
			for (const entry of listed) entries.set(entry.card.key, entry);
			fillPlaces();
		},
		lines,
		dispose() {
			disposed = true;
			entries.clear();
		},
	};
}

/**
 * The first line of an answer as plain text: its first paragraph's first
 * line, its first list item, or its first code line, through the chat's own
 * reading of the agent's markdown, so a heading's `#` or a `**` never shows.
 */
export function answerLine(text: string): string | undefined {
	const plain = (inline: readonly ChatInline[]) =>
		inline.map((span) => span.text).join("");
	for (const block of chatBlocks(text)) {
		const source =
			block.kind === "paragraph"
				? plain(block.inline)
				: block.kind === "list"
					? block.items.map(plain).join("\n")
					: block.text;
		const line = source
			.split("\n")
			.map((candidate) => candidate.replace(/\s+/g, " ").trim())
			.find(Boolean);
		if (line) return [...line].slice(0, MAX_LINE_CHARS).join("");
	}
	return undefined;
}
