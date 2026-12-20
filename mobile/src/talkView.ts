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
 * the computer did not take goes back into the field, and what is in the field
 * stays there when the person leaves. One whose confirmation was lost keeps
 * its name, so sent again it arrives once; before other words go out in its
 * place, the conversation is read to see whether it arrived.
 */

import "./talkView.css";
import { readHostAnswer, readHostReply, type TeamMessagePage, type TeamRange } from "@/lib/team/client/contract";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { type MessageWindow, withNewest, withPage } from "@/lib/team/client/workspaceState";
import { recentAgent } from "@/lib/team/recentConversations";
import type { TeamMessage } from "@/lib/team/teamModel";
import { type TimelineRow, timelineRows } from "@/lib/team/timelineRows";
import { CLOCK, dayLabelIn, formatMomentIn, momentLabelIn } from "@/lib/ui/clockMoment";
import type { CopyText } from "./chatCodeBlock";
import { createChatFrame, type LogRow } from "./chatFrame";
import type { ImageCache } from "./chatImages";
import { createChatImages } from "./chatImagesView";
import { messageRow, queuedLook, withMeta } from "./chatMessageRow";
import { element, loader } from "./dom";
import { currentLanguage, t } from "./i18n";
import { newActionId } from "./launch";
import { type PersonalCommand, type PersonalOutcome, type PersonalQuery, readPersonal } from "./personalCommands";
import { type Answer, before, type Draft, type Kept } from "./personalKept";
import { createTalkFiles, type TalkFilesOptions } from "./talkFiles";
import { drawParts, partsAround, type TextPart } from "./textParts";

/** How many messages one read asks for. */
const PAGE = 50;

export interface TalkViewOptions {
	/** The conversation, as the list had it when it was opened. */
	readonly row: TeamRecentConversation;
	/** What the person calls the computer that keeps it. */
	readonly computer: string;
	readonly query: (query: PersonalQuery) => Promise<PersonalOutcome>;
	readonly command: (command: PersonalCommand) => Promise<PersonalOutcome>;
	/** What was read of it last, from before. */
	readonly kept?: Kept;
	readonly keep: (kept: Kept) => void;
	/** What the person left in the field, kept while the conversation is closed. */
	readonly draft: { readonly read: () => Draft | undefined; readonly write: (draft: Draft) => void };
	/** What a code block's copy button calls. */
	readonly copyText: CopyText;
	/** Shows a file in the phone's own viewer. */
	readonly showFile: TalkFilesOptions["show"];
	/** Where the pictures seen are kept, past this conversation's screen. */
	readonly pictures?: ImageCache;
	/** How a picture shown large takes the platform's Back. */
	readonly holdBack?: (close: () => void) => () => void;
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

const UNREACHABLE = "talk.refused.unreachable";
const UNCONFIRMED = "talk.refused.unconfirmed";

/** Reasons that leave open whether an answer was taken. */
const UNSURE: ReadonlySet<string | undefined> = new Set(["computer.unavailable", "computer.unknown"]);

/** Why an answer was not taken, in words. An answer the phone could not send
 * at all has no reason. */
const REFUSED_TEXT: ReadonlyMap<string | undefined, string> = new Map([
	[undefined, UNREACHABLE],
	...[...UNSURE].map((reason) => [reason, UNCONFIRMED] as const),
	["invalid_body.too_long", "talk.refused.tooLong"],
]);

/** Why the agent did not get an answer, in words. */
const UNDELIVERED_TEXT: ReadonlyMap<string | undefined, string> = new Map([
	["removed", "talk.undelivered.removed"],
	["inbox_full", "talk.undelivered.full"],
	["limit", "talk.undelivered.limit"],
]);

/** What was typed after the answer, or `undefined` where it isn't there as it was sent. */
const after = (answer: string, typed: string) =>
	typed.trim() === answer ? "" : typed.startsWith(`${answer}\n`) ? typed.slice(answer.length + 1) : undefined;

export function createTalkView(options: TalkViewOptions): TalkController {
	const { row, computer } = options;
	const now = options.now ?? Date.now;
	const answerId = options.answerId ?? newActionId;
	const agent = recentAgent(row);
	const agentName = agent?.name ?? t("talk.agent");
	const others = new Set(row.with.map((party) => party.principal));
	const readPage = (answer: unknown): TeamMessagePage | undefined => {
		const read = readHostAnswer(answer, (message) => (others.has(message.author) ? "agent" : "local"));
		if (!("answer" in read) || read.answer !== "messages") return undefined;
		// A conversation with one agent has no threads: a reply is one more message.
		return { ...read, messages: read.messages.map(({ threadRoot: _, ...message }) => message) };
	};

	const keptPage = options.kept && readPage(options.kept.answer);
	let pages: MessageWindow | undefined = keptPage && withNewest(undefined, keptPage);
	let readAtMs = pages && options.kept?.readAtMs;
	/** The last read did not go through. */
	let stale = false;
	/** The read under way, and the one asked for meanwhile. */
	let reading: Promise<void> | undefined;
	let next: Promise<void> | undefined;
	let loadingOlder = false;
	const left = options.draft.read();
	/** The last answer that isn't known to have arrived. */
	let answer = left?.answer;
	/** The answer on its way. */
	let sending: Answer | undefined;
	/** Answers the computer took, until a read shows them. */
	let posted: readonly Answer[] = [];
	/** What the composer's line says, as a locale key. */
	let problem = answer && UNCONFIRMED;
	/** How far the computer knows the person read. */
	let readThrough = row.lastReadSeq;
	let marking = false;
	let visible = false;
	let disposed = false;

	const older = element("button", "agent-chat__older", t("agentChat.older"));
	older.type = "button";
	/** Stands for the composer where the agent takes no more messages. */
	const closed = agent?.here === false ? element("div", "chat__closed talk__closed") : undefined;
	const frame = createChatFrame({
		className: "talk",
		top: older,
		...(closed ? { closed } : {}),
		refresh: () => void refresh(),
	});
	const { input, send, note, outgoing, status } = frame;
	const files = createTalkFiles({
		conversation: row.conversation,
		computer,
		query: options.query,
		show: options.showFile,
		changed: () => frame.followEnd(),
	});
	const images = createChatImages({
		ask: files.ask,
		cache: options.pictures,
		root: frame.scroll,
		holdBack: options.holdBack,
		unshown: files.unshown,
	});
	input.placeholder = t("chat.composer.placeholder");
	send.setAttribute("aria-label", t("chat.composer.send"));
	input.value = left?.text ?? "";

	/** The computer has this answer, whether or not it got to say so. */
	const arrived = (one: Answer | undefined) =>
		one !== undefined && pages?.messages.some((message) => message.clientId === one.clientId) === true;

	/** Keeps the field as the person would find it again. */
	function keepField(): void {
		const text = sending ? before(sending.text, input.value) : input.value;
		options.draft.write({ text, ...(answer ? { answer } : {}) });
	}

	/** What stands under a message: the time after the last of several said
	 * together, and what became of the person's words. */
	function caption(message: TeamMessage, last: boolean): readonly TextPart[] {
		const delivery = message.deliveries?.[0];
		const state =
			delivery?.state === "waiting"
				? "talk.waiting"
				: delivery?.state === "undelivered"
					? (UNDELIVERED_TEXT.get(delivery.reason) ?? "talk.undelivered.other")
					: undefined;
		if (!last && !state) return [];
		const time = formatMomentIn(currentLanguage(), "clock", CLOCK, message.createdAtMs);
		return state ? [{ text: `${time} · ` }, ...partsAround(state, "agent", agentName)] : [{ text: time }];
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
						const pictures = files.pictures(message);
						const drawn = messageRow(
							role,
							gone ? t("talk.deleted") : message.body,
							false,
							options.copyText,
							pictures.length > 0 ? images.render(row.conversation, pictures) : undefined,
							files.others(message),
						);
						if (item.grouped) drawn.classList.add("talk__row--grouped");
						if (undelivered) drawn.classList.add("talk__row--undelivered");
						if (meta.length === 0) return drawn;
						const line = element("span");
						line.append(...drawParts(meta));
						return withMeta(drawn, line);
					},
				};
			}
			default:
				return undefined;
		}
	}

	function paint(): void {
		const messages = pages?.messages ?? [];
		older.hidden = pages?.older !== true;
		older.disabled = loadingOlder;
		const person = messages.find((message) => !others.has(message.author))?.author ?? "";
		const rows = timelineRows(messages, [], {
			kind: "conversation",
			lastReadSeq: row.lastReadSeq,
			viewer: person,
		});
		frame.keepPlace(() => {
			frame.showRows(rows.flatMap((item, index) => logRow(item, rows[index + 1]) ?? []));
			images.prune();
		});
		const mine = (one: Answer) => messageRow("user", one.text, false, options.copyText);
		outgoing.replaceChildren(
			...posted.filter((one) => !arrived(one)).map(mine),
			...(sending && !arrived(sending)
				? [queuedLook(mine(sending), loader(12), element("span", undefined, t("chat.queue.sending")))]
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
		const old = stale && readAtMs !== undefined ? staleText(computer, readAtMs, now()) : undefined;
		if (closed) {
			const said = [t("talk.gone", { agent: agentName }), ...(old ? [old] : [])];
			closed.replaceChildren(...said.map((line) => element("p", undefined, line)));
		} else frame.showHint(old);
	}

	function paintComposer(): void {
		frame.fitInput();
		send.disabled = sending !== undefined || input.value.trim() === "";
		note.hidden = problem === undefined;
		// The line under this one says already that the computer can't be reached.
		const said = problem === UNREACHABLE && stale && pages ? "talk.refused.unsent" : problem;
		note.textContent = said ? t(said, { computer }) : "";
	}

	/** One read at a time; those asked meanwhile are one more after it. */
	function refresh(): Promise<void> {
		if (!reading) {
			reading = readNewest().finally(() => {
				reading = undefined;
			});
			return reading;
		}
		next ??= reading.then(() => {
			next = undefined;
			return refresh();
		});
		return next;
	}

	async function readNewest(): Promise<void> {
		if (disposed) return;
		const taken = posted;
		const read = await ask("latest");
		if (disposed) return;
		stale = read === undefined;
		if (read) {
			pages = withNewest(pages, read.page);
			posted = posted.filter((one) => !taken.includes(one));
			readAtMs = now();
			options.keep({ readAtMs, answer: read.answer });
			if (!sending && arrived(answer)) settle();
		}
		paint();
		void markRead();
	}

	async function ask(range: TeamRange): Promise<{ page: TeamMessagePage; answer: unknown } | undefined> {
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
		if (answer) input.value = after(answer.text, input.value) ?? input.value;
		answer = undefined;
		problem = undefined;
		keepField();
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

	/** What may go out in place of an answer whose confirmation was lost: the
	 * words, or what was added to that answer where it had arrived. If neither
	 * is certain, why not, as a locale key. */
	async function inPlaceOf(unconfirmed: Answer, text: string): Promise<{ text: string } | { problem: string }> {
		await refresh();
		if (stale) return { problem: UNREACHABLE };
		answer = undefined;
		if (!arrived(unconfirmed)) return { text };
		const added = after(unconfirmed.text, text)?.trim();
		return added ? { text: added } : { problem: "talk.refused.arrived" };
	}

	/** The words go back into the field, before what was typed since. */
	function giveBack(text: string, why: string): void {
		sending = undefined;
		input.value = before(text, input.value);
		problem = why;
		if (arrived(answer)) settle();
		keepField();
		paint();
	}

	async function sendAnswer(): Promise<void> {
		const typed = input.value.trim();
		if (sending || typed === "") return;
		const again = answer?.text === typed ? answer : undefined;
		const name = again?.clientId ?? answerId();
		sending = { text: typed, clientId: name };
		problem = undefined;
		input.value = "";
		frame.pin();
		paint();
		if (answer && !again) {
			// Until it is known, a person who leaves finds the words and the old name.
			keepField();
			const may = await inPlaceOf(answer, typed);
			if (disposed) return;
			if ("problem" in may) return giveBack(typed, may.problem);
			sending = { text: may.text, clientId: name };
			paint();
		}
		const sent = sending;
		const seq = newestSaid();
		answer = sent;
		// An app that ends before the computer's word finds the answer here.
		keepField();
		const outcome = await told({
			do: "post",
			conversation: row.conversation,
			body: sent.text,
			clientId: name,
			...(seq > 0 ? { readThrough: seq } : {}),
		});
		if (disposed) {
			// The conversation may be open again: only this answer is taken out, and
			// one that wasn't taken was left in the field already.
			const field = options.draft.read();
			if (outcome === "done" && field?.answer?.clientId === name)
				options.draft.write({ text: after(sent.text, field.text) ?? field.text });
			return;
		}
		if (outcome === "done") {
			sending = undefined;
			answer = undefined;
			posted = [...posted, sent];
			readThrough = Math.max(readThrough, seq);
			keepField();
			paint();
		} else {
			// Not sent at all: only an earlier try can have arrived.
			answer = UNSURE.has(outcome.refused) ? sent : again;
			giveBack(sent.text, REFUSED_TEXT.get(outcome.refused) ?? "talk.refused.other");
		}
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
		// A read that landed meanwhile may begin elsewhere: the two would leave a gap.
		if (read && pages?.messages[0]?.seq === first) pages = withPage(pages, { before: first }, read.page);
		paint();
	});
	send.addEventListener("click", () => void sendAnswer());
	input.addEventListener("input", () => {
		if (input.value.trim() === "") problem = undefined;
		// The system may end an app in the background without a word.
		keepField();
		paintComposer();
	});

	paint();

	return {
		mount(container) {
			frame.mount(container);
		},
		setVisible(shown) {
			if (visible === shown) return;
			visible = shown;
			if (visible) void refresh();
			else frame.release();
		},
		told() {
			if (visible) void refresh();
		},
		dispose() {
			if (disposed) return;
			disposed = true;
			files.dispose();
			images.dispose();
			keepField();
		},
	};
}

/** Why these words may be old: their computer can't be reached, and since when. */
export function staleText(computer: string, readAtMs: number, nowMs: number): string {
	return t("talk.stale", { computer, time: momentLabelIn(currentLanguage(), readAtMs, nowMs) });
}
