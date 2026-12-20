/**
 * A conversation with one agent (#2824): what it said to the person with
 * `dure notify`, the person's answers, and what became of each.
 *
 * It stands on the chats' own frame (`chatFrame.ts`) and reads when it is
 * first shown and each time its computer tells of a change (`told`, from the
 * one watch `personalInbox.ts` holds); it polls nothing. What was read last is
 * shown at once, and stays, with when that was, while the computer can't be
 * reached.
 *
 * An answer is taken or refused at once. Nothing is queued on the phone: one
 * the computer did not take goes back into the field. Sent again it keeps its
 * name, so an answer whose confirmation was lost arrives once.
 */

import "./talkView.css";
import { type ConversationPages, withLatest, withOlder } from "@/lib/team/conversationPages";
import { readHostAnswer, readHostReply, type TeamRange } from "@/lib/team/client/contract";
import type { TeamRecentRow } from "@/lib/team/client/recentAnswer";
import { recentAgent } from "@/lib/team/recentConversations";
import type { TeamMessage } from "@/lib/team/teamModel";
import { type TimelineRow, timelineRows } from "@/lib/team/timelineRows";
import { CLOCK, dayLabelIn, formatMomentIn, momentLabelIn } from "@/lib/ui/clockMoment";
import type { CopyText } from "./chatCodeBlock";
import { createChatFrame, type LogRow } from "./chatFrame";
import { messageRow, queuedLook, withMeta } from "./chatMessageRow";
import { element, loader } from "./dom";
import { currentLanguage, t } from "./i18n";
import { newActionId } from "./launch";
import { type PersonalCommand, type PersonalOutcome, type PersonalQuery, readPersonal } from "./personalCommands";
import type { Kept } from "./personalKept";

/** How many messages one read asks for. */
const PAGE = 50;

export interface TalkViewOptions {
	/** The conversation, as the list had it when it was opened. */
	readonly row: TeamRecentRow;
	/** What the person calls the computer that keeps it. */
	readonly computer: string;
	readonly query: (query: PersonalQuery) => Promise<PersonalOutcome>;
	readonly command: (command: PersonalCommand) => Promise<PersonalOutcome>;
	/** What was read of it last, from before. */
	readonly kept?: Kept;
	readonly keep: (kept: Kept) => void;
	/** What a code block's copy button calls. */
	readonly copyText: CopyText;
	readonly now?: () => number;
	/** Names an answer (`launch.newActionId`). */
	readonly answerId?: () => string;
}

export interface TalkController {
	mount(container: HTMLElement): void;
	/** Reads, and marks as read, only while shown. */
	setVisible(visible: boolean): void;
	/** Its computer told of a change, or can be reached again, or no longer. */
	told(): void;
	dispose(): void;
}

/** The last answer the computer has not confirmed. */
interface Answer {
	readonly text: string;
	readonly clientId: string;
}

const UNREACHABLE = "talk.refused.unreachable";

/** Why an answer was not taken, in words. An answer the phone could not send
 * at all has no reason. */
const REFUSED_TEXT: ReadonlyMap<string | undefined, string> = new Map([
	[undefined, UNREACHABLE],
	["computer.unavailable", "talk.refused.unconfirmed"],
	["computer.unknown", "talk.refused.unconfirmed"],
	["invalid_body.too_long", "talk.refused.tooLong"],
]);

/** Why the agent did not get an answer, in words. */
const UNDELIVERED_TEXT: ReadonlyMap<string | undefined, string> = new Map([
	["removed", "talk.undelivered.removed"],
	["inbox_full", "talk.undelivered.full"],
	["limit", "talk.undelivered.limit"],
]);

export function createTalkView(options: TalkViewOptions): TalkController {
	const { row, computer } = options;
	const now = options.now ?? Date.now;
	const answerId = options.answerId ?? newActionId;
	const agent = recentAgent(row);
	const agentName = agent?.name ?? t("talk.agent");
	const others = new Set(row.with.map((party) => party.principal));
	const readPage = (answer: unknown): ConversationPages | undefined => {
		const read = readHostAnswer(answer, (message) => (others.has(message.author) ? "agent" : "local"));
		return "answer" in read && read.answer === "messages" ? read : undefined;
	};

	let pages = options.kept && readPage(options.kept.answer);
	let readAtMs = pages && options.kept?.readAtMs;
	/** The last read did not go through. */
	let stale = false;
	let reading = false;
	let again = false;
	let loadingOlder = false;
	let answer: Answer | undefined;
	let sending = false;
	/** What the composer's line says, as a locale key. */
	let problem: string | undefined;
	/** How far the computer knows the person read. */
	let readThrough = row.lastReadSeq;
	let marking = false;
	let visible = false;
	let disposed = false;

	const older = element("button", "agent-chat__older", t("agentChat.older"));
	older.type = "button";
	const frame = createChatFrame({
		className: "talk",
		top: older,
		...(agent?.gone ? { closed: element("p", "chat__closed", t("talk.gone", { agent: agentName })) } : {}),
		refresh: () => void refresh(),
	});
	const { input, send, note, outgoing, status } = frame;
	input.placeholder = t("chat.composer.placeholder");
	send.setAttribute("aria-label", t("chat.composer.send"));

	/** The computer has the answer, whether or not it got to say so. */
	const arrived = () =>
		answer !== undefined && pages?.messages.some((message) => message.clientId === answer?.clientId) === true;

	/** What stands under a message: the time after the last of several said
	 * together, and what became of the person's words. */
	function caption(message: TeamMessage, last: boolean): string {
		const delivery = message.deliveries?.[0];
		const state =
			delivery?.state === "waiting"
				? t("talk.waiting", { agent: agentName })
				: delivery?.state === "undelivered"
					? t(UNDELIVERED_TEXT.get(delivery.reason) ?? "talk.undelivered.other", { agent: agentName })
					: undefined;
		const time = last || state ? formatMomentIn(currentLanguage(), "clock", CLOCK, message.createdAtMs) : undefined;
		return [time, state].filter((part) => part !== undefined).join(" · ");
	}

	function logRow(item: TimelineRow, next: TimelineRow | undefined): LogRow | undefined {
		switch (item.kind) {
			case "day": {
				const label = dayLabelIn(currentLanguage(), item.dayStartMs, now(), {
					today: t("talk.day.today"),
					yesterday: t("talk.day.yesterday"),
				});
				return { key: `${item.key}:${label}`, draw: () => element("p", "talk__line", label) };
			}
			case "unread":
				return { key: item.key, draw: () => element("p", "talk__line talk__line--new", t("talk.new")) };
			case "message": {
				const { message } = item;
				const meta = caption(message, !(next?.kind === "message" && next.grouped));
				const undelivered = message.deliveries?.[0]?.state === "undelivered";
				return {
					key: JSON.stringify([message, meta]),
					draw: () => {
						const role = others.has(message.author) ? "agent" : "user";
						const gone = message.deletedAtMs !== undefined;
						const files = (message.attachments ?? []).map(({ name }) => ({ name, label: name }));
						const drawn = messageRow(
							role,
							gone ? t("talk.deleted") : message.body,
							false,
							options.copyText,
							undefined,
							files,
						);
						if (item.grouped) drawn.classList.add("talk__row--grouped");
						if (undelivered) drawn.classList.add("talk__row--undelivered");
						return meta ? withMeta(drawn, meta) : drawn;
					},
				};
			}
			default:
				return undefined;
		}
	}

	function paint(): void {
		const messages = pages?.messages ?? [];
		older.hidden = pages?.more !== true;
		older.disabled = loadingOlder;
		const person = messages.find((message) => !others.has(message.author))?.author ?? "";
		const rows = timelineRows(messages, [], {
			kind: "conversation",
			lastReadSeq: row.lastReadSeq,
			viewer: person,
		});
		frame.keepPlace(() =>
			frame.showRows(rows.flatMap((item, index) => logRow(item, rows[index + 1]) ?? [])),
		);
		outgoing.replaceChildren(
			...(sending && answer && !arrived()
				? [
						queuedLook(
							messageRow("user", answer.text, false, options.copyText),
							loader(12),
							element("span", undefined, t("chat.queue.sending")),
						),
					]
				: []),
		);
		paintStatus();
		paintComposer();
		frame.followEnd();
	}

	function paintStatus(): void {
		const parts: Node[] = [];
		if (!pages) {
			if (!stale) parts.push(loader(12));
			const said = stale ? t("talk.unreachable", { computer }) : t("chat.loading");
			parts.push(element("span", undefined, said));
		}
		status.replaceChildren(...parts);
		status.hidden = parts.length === 0;
		frame.showHint(stale && readAtMs !== undefined ? staleText(computer, readAtMs, now()) : undefined);
	}

	function paintComposer(): void {
		frame.fitInput();
		send.disabled = sending || input.value.trim() === "";
		note.hidden = problem === undefined;
		// The line under this one says already that the computer can't be reached.
		const said = problem === UNREACHABLE && stale && pages ? "talk.refused.unsent" : problem;
		note.textContent = said ? t(said, { computer }) : "";
	}

	/** One read at a time; one asked meanwhile runs after it. */
	async function refresh(): Promise<void> {
		if (disposed) return;
		if (reading) {
			again = true;
			return;
		}
		reading = true;
		const read = await ask("latest");
		reading = false;
		if (disposed) return;
		stale = read === undefined;
		if (read) {
			pages = withLatest(pages, read.page);
			readAtMs = now();
			options.keep({ readAtMs, answer: read.answer });
			if (arrived() && !sending) settle();
		}
		paint();
		void markRead();
		if (again) {
			again = false;
			void refresh();
		}
	}

	async function ask(range: TeamRange): Promise<{ page: ConversationPages; answer: unknown } | undefined> {
		try {
			const outcome = await options.query({
				read: "timeline",
				conversation: row.conversation,
				range,
				limit: PAGE,
			});
			const said = readPersonal<unknown>(outcome, (document) => document.answer);
			const page = readPage(said);
			return page && { page, answer: said };
		} catch {
			return undefined;
		}
	}

	/** The answer that was not confirmed is there after all. */
	function settle(): void {
		if (answer && input.value.trim() === answer.text) input.value = "";
		answer = undefined;
		problem = undefined;
	}

	/** The newest message of the agent, as far as it was read. */
	const newestSaid = () =>
		(pages?.messages ?? []).reduce((seq, message) => (others.has(message.author) ? message.seq : seq), 0);

	/** What is on screen was read. One that fails is told with the next read. */
	async function markRead(): Promise<void> {
		const seq = newestSaid();
		if (!visible || marking || stale || document.visibilityState === "hidden" || seq <= readThrough) return;
		marking = true;
		if ((await told({ do: "mark_read", conversation: row.conversation, seq })) === "done") readThrough = seq;
		marking = false;
	}

	/** What became of a command: done, or why not (no reason: not sent). */
	async function told(command: PersonalCommand): Promise<"done" | { readonly refused: string | undefined }> {
		try {
			const reply = readPersonal(await options.command(command), (document) => readHostReply(document.reply));
			return "refused" in reply ? { refused: reply.refused.reason } : "done";
		} catch {
			return { refused: undefined };
		}
	}

	async function sendAnswer(): Promise<void> {
		const text = input.value.trim();
		if (sending || text === "") return;
		if (answer?.text !== text) answer = { text, clientId: answerId() };
		const { clientId } = answer;
		const seq = newestSaid();
		sending = true;
		problem = undefined;
		input.value = "";
		frame.pin();
		paint();
		const outcome = await told({
			do: "post",
			conversation: row.conversation,
			body: text,
			clientId,
			...(seq > 0 ? { readThrough: seq } : {}),
		});
		sending = false;
		if (disposed) return;
		if (outcome === "done") {
			readThrough = Math.max(readThrough, seq);
			answer = undefined;
		} else if (arrived()) {
			settle();
		} else {
			problem = REFUSED_TEXT.get(outcome.refused) ?? "talk.refused.other";
			input.value = input.value.trim() === "" ? text : `${text}\n${input.value}`;
		}
		paint();
		void refresh();
	}

	older.addEventListener("click", async () => {
		const first = pages?.messages[0]?.seq;
		if (first === undefined || loadingOlder) return;
		loadingOlder = true;
		older.disabled = true;
		const read = await ask({ before: first });
		loadingOlder = false;
		if (disposed) return;
		if (read && pages) pages = withOlder(pages, read.page);
		paint();
	});
	send.addEventListener("click", () => void sendAnswer());
	input.addEventListener("input", paintComposer);

	paint();

	return {
		mount(container) {
			frame.mount(container);
		},
		setVisible(next) {
			if (visible === next) return;
			visible = next;
			if (visible) void refresh();
			else frame.release();
		},
		told() {
			if (visible) void refresh();
		},
		dispose() {
			disposed = true;
		},
	};
}

/** Why these words may be old: their computer can't be reached, and since when. */
export function staleText(computer: string, readAtMs: number, nowMs: number): string {
	return t("talk.stale", { computer, time: momentLabelIn(currentLanguage(), readAtMs, nowMs) });
}
