import { DELIVERY_WAITING, followDeliveryWait, hasDeliveryWait, hasUnansweredReceipt, visibleReceipt } from "@/lib/team/deliveryWait";
/**
 * A conversation with one agent (#2824): what it said to the person with
 * `dure notify`, the person's answers, and what became of each.
 *
 * It stands on the chats' own frame (`chatFrame.ts`) and reads when it is
 * first shown and each time its computer tells of a change (`told`, from the
 * one watch `personalInbox.ts` holds). Pending delivery and receipts follow
 * the shared delivery timer. While the computer can't be reached, the last
 * messages stay on screen with the time they were read.
 *
 * An answer is taken or refused at once. Nothing is queued on the phone: one
 * the computer did not take goes back into the field, and what is in the field
 * stays there when the person leaves. One whose confirmation was lost keeps
 * its name, so sent again it arrives once; before other words go out in its
 * place, the conversation is read to see whether it arrived.
 *
 * Files go before the answer that carries them (`talkUploads.ts`). Until then
 * the person can stop it, and like one refused it goes back into the field.
 */

import "./talkView.css";
import { programReport } from "@/lib/agents/programStatus";
import { followWorkingMinutes, type LiveTurn, setWorkingTime, stateWords, workingWords } from "./workingTurn";
import { secretGiven } from "@/lib/team/askCard";
import { readHostAnswer, readHostReply, type TeamMessagePage, type TeamRange } from "@/lib/team/client/contract";
import { MAX_FILE_BYTES } from "@/lib/team/client/workspaceFiles";
import { questionApart } from "@/lib/team/messageContent";
import { isSentSecret, type TeamMessage } from "@/lib/team/teamModel";
import { type MessageWindow, withNewest, withPage } from "@/lib/team/client/workspaceState";
import { type TimelineRow, timelineRows } from "@/lib/team/timelineRows";
import { CLOCK, dayLabelIn, formatMomentIn, momentLabelIn } from "@/lib/ui/clockMoment";
import type { CopyText } from "./chatCodeBlock";
import { composerProblemText } from "./chatCopy";
import { createChatFrame, type LogRow } from "./chatFrame";
import type { ImageCache } from "./chatImages";
import { createChatImages } from "./chatImagesView";
import { messageRow, queuedLook, withMeta } from "./chatMessageRow";
import { type ComposerItem, type ComposerProblem, createComposerPictures, pictureStrip } from "./composerPictures";
import { element, loader } from "./dom";
import { currentLanguage, t } from "./i18n";
import { newActionId } from "./actionId";
import type { Launch } from "./homeListing";
import { launchRow } from "./launchLine";
import { keepReadingCards } from "./requestCardsScroll";
import { type PersonalCommand, type PersonalOutcome, type PersonalQuery, type PersonalTalk, readPersonal, talkAgent, UNSURE } from "./personalCommands";
import { type Answer, before, type Draft, type Kept } from "./personalKept";
import { talkOpenButton } from "./talkAsk";
import { type CaptionLine, createTalkDelivery } from "./talkDelivery";
import { createTalkFiles, type TalkFilesOptions } from "./talkFiles";
import { createTalkQuestions, type QuestionDraft, type Unanswered } from "./talkQuestion";
import { createSecretCards, type SecretPort } from "./secretCards";
import { createTalkUploads } from "./talkUploads";

/** How many messages one read asks for. */
const PAGE = 50;
/** How many files an answer carries (the core's `MAX_ATTACHMENTS`). */
const MOST_FILES = 10;

export interface TalkViewOptions {
	/** The conversation, as the list had it when it was opened. */
	readonly row: PersonalTalk["row"];
	/** What the person calls the computer that keeps it. */
	readonly computer: string;
	/** Whether files go with an answer, and open from a message: not yet on a
	 *  server's conversation. */
	readonly files?: boolean;
	readonly secrets?: SecretPort;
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
	/** Names an answer (`actionId.newActionId`). */
	readonly answerId?: () => string;
	/** Why an agent's question isn't answered here with its choices or
	 * fields now; none where its computer takes them. Asked again on `asked`. */
	readonly unanswered?: () => Unanswered | undefined;
	/** What the person did on its questions' cards, kept past this screen. */
	readonly questionDrafts?: Map<number, QuestionDraft>;
	/** The account Dure chose for the agent, said under the message that started it. */
	readonly launch?: Launch;
	/** What the agent asks the person now, drawn above the box (#3113), or
	 * nothing. Asked again on `asked`. */
	readonly asks?: () => HTMLElement | undefined;
	/** Resolve the agent's terminal from the current listing, including at tap time. */
	readonly terminal?: () => (() => void) | undefined;
}

export interface TalkController {
	giveFirst?(): void;
	mount(container: HTMLElement): void;
	/** Reads, and marks as read, only while shown. */
	setVisible(visible: boolean): void;
	/** Its computer told of a change, or can be reached again, or no longer. */
	told(): void;
	/** The terminal or the agent's request may have changed. */
	listed(): void;
	/** What its agent asks, or whether its computer takes answers, may have
	 * changed (`asks`, `unanswered`). */
	asked(): void;
	/** Whether its agent works now, as home's row for it says. */
	agentWorks(works: boolean | LiveTurn): void;
	/** Settles once the answers on their way went, or didn't. None: none is. */
	sent(): Promise<void> | undefined;
	dispose(): void;
}

const UNREACHABLE = "talk.refused.unreachable";
const UNCONFIRMED = "talk.refused.unconfirmed";
const FILES_LOST = "talk.filesLost";

/** Why an answer was not taken, in words. An answer the phone could not send
 * at all has no reason. */
const REFUSED_TEXT: ReadonlyMap<string | undefined, string> = new Map([
	[undefined, UNREACHABLE],
	...[...UNSURE].map((reason) => [reason, UNCONFIRMED] as const),
	["invalid_body.too_long", "talk.refused.tooLong"],
]);

/** What was typed after the answer, or `undefined` where it isn't there as it was sent. */
function after(answer: string, typed: string): string | undefined {
	if (answer === "") return typed;
	if (typed.trim() === answer) return "";
	return typed.startsWith(`${answer}\n`) ? typed.slice(answer.length + 1) : undefined;
}

/** What an answer says, and the files it carries. */
interface Said {
	readonly text: string;
	readonly items: readonly ComposerItem[];
}

/** One on its way, under its name. */
interface Sending extends Said {
	readonly answer: Answer;
}

const idsOf = (items: readonly ComposerItem[]) => items.map(({ id }) => id);

function named(clientId: string, { text, items }: Said): Sending {
	const files = items.length > 0 ? { files: idsOf(items) } : {};
	return { text, items, answer: { text, clientId, ...files } };
}

/** Whether the field holds that answer still, words and files. */
const isSame = (answer: Answer | undefined, { text, items }: Said) =>
	answer?.text === text && (answer.files ?? []).join() === idsOf(items).join();

export function createTalkView(options: TalkViewOptions): TalkController {
	const { row, computer } = options;
	const now = options.now ?? Date.now;
	const answerId = options.answerId ?? newActionId;
	const agent = talkAgent(row);
	const agentName = agent?.name ?? t("talk.agent");
	const others = new Set(row.with.map((party) => party.principal));
	/** Replies in a thread, by their ids. A phone's post can't name a thread. */
	const threaded = new Set<string>();
	const readPage = (answer: unknown): TeamMessagePage | undefined => {
		const read = readHostAnswer(answer, (message) => (others.has(message.author) ? "agent" : "local"));
		if (!("answer" in read) || read.answer !== "messages") return undefined;
		for (const { id, threadRoot } of read.messages) if (threadRoot !== undefined) threaded.add(id);
		// A conversation with one agent has no threads: a reply is one more message.
		return { ...read, messages: read.messages.map(({ threadRoot: _, ...message }) => message) };
	};

	const keptPage = options.kept && readPage(options.kept.answer);
	let pages: MessageWindow | undefined = keptPage && withNewest(undefined, keptPage);
	let readAtMs = pages && options.kept?.readAtMs;
	/** The last read did not go through. */
	let stale = false;
	/** Its agent works now. */
	let works: boolean | LiveTurn = false;
	let drawnTurn: LiveTurn | undefined;
	let stopMinutes: (() => void) | undefined;
	/** The read under way, and the one asked for meanwhile. */
	let reading: Promise<void> | undefined;
	let next: Promise<void> | undefined;
	let loadingOlder = false;
	const left = options.draft.read();
	/** The last answer that isn't known to have arrived. */
	let answer = left?.answer;
	/** The answer on its way. */
	let sending: Sending | undefined;
	let sent: Promise<void> | undefined;
	/** Ends the files on their way for it. */
	let uploading: AbortController | undefined;
	/** Answers the computer took, until a read shows them. */
	let posted: readonly Sending[] = [];
	/** What the composer's line says: a locale key, or why a file was not added. */
	let problem: string | { readonly added: ComposerProblem } | undefined = answer && UNCONFIRMED;
	/** The files the field held when the app ended, until others are attached or
	 * the person sends it without. */
	let lost = left?.filesLost ?? [];
	/** How far the computer knows the person read. */
	let readThrough = row.lastReadSeq ?? 0;
	let marking = false;
	let visible = false;
	let disposed = false;
	let stopDeliveryWait: (() => void) | undefined;
	function followWait(): void {
		const waiting = visible && !disposed && (hasDeliveryWait(pages?.messages ?? []) || hasUnansweredReceipt(pages?.messages ?? []));
		if (!waiting) {
			stopDeliveryWait?.();
			stopDeliveryWait = undefined;
		} else {
			stopDeliveryWait ??= followDeliveryWait(() => refresh(true), () => document.visibilityState !== "hidden");
		}
	}

	const older = element("button", "agent-chat__older", t("agentChat.older"));
	older.type = "button";
	/** Stands for the composer where the agent takes no more messages. */
	const closed = agent?.here === false ? element("div", "chat__closed talk__closed") : undefined;
	const picker = createComposerPictures({
		offered: options.files !== false,
		files: { most: MOST_FILES, maxBytes: MAX_FILE_BYTES },
		changed: () => edited(),
		refused: (added) => {
			problem = { added };
			paintComposer();
		},
	});
	const uploads = createTalkUploads(options.command, row.conversation);
	/** What the agent asks the person, between the messages and the box. */
	const asks = element("ul", "talk__asks");
	asks.hidden = true;
	const secrets = options.secrets && createSecretCards(options.secrets, computer, refreshCard, () => frame.followEnd());
	let offered = secrets?.available();
	const frame = createChatFrame({
		className: "talk",
		top: older,
		aboveComposer: secrets ? [asks, secrets.receipts, secrets.note] : [asks],
		composerTray: picker.tray,
		...(picker.attach ? { composerLeading: [picker.attach] } : {}),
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
		copyText: options.copyText,
	});
	const questions = createTalkQuestions({
		computer,
		unanswered: options.unanswered ?? (() => undefined),
		...(options.questionDrafts ? { drafts: options.questionDrafts } : {}),
		answerId,
		changed: () => frame.followEnd(),
		send: async (seq, value, clientId) => {
			const outcome = await told({ do: "post", conversation: row.conversation, body: "", clientId, answers: { seq, value } });
			void refresh();
			return outcome;
		},
	});
	const delivery = createTalkDelivery({
		parties: row.with,
		agentName,
		stands: (clientId) => stands(clientId),
		conversation: row.conversation,
		files: options.files === false ? undefined : files,
		uploads,
		mayWrite: ({ id, author }) => !closed && !others.has(author) && !threaded.has(id),
		told,
		went: (clientId, said) => {
			posted = [...posted, named(clientId, said)];
			if (!disposed) paint();
		},
		refresh: () => void refresh(),
		refusedKey: (reason) => REFUSED_TEXT.get(reason) ?? "talk.refused.other",
		words: refusedWords,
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
	picker.listen(input);
	/** The line under an answer on its way: how far it is, and the way to stop
	 * it. Changed in place, so a tap meets the button it began on. */
	const progress = element("span");
	const stop = element("button", "chat__meta-link", t("chat.queue.cancel"));
	stop.type = "button";
	stop.addEventListener("click", () => uploading?.abort());

	/** The computer has this answer, whether or not it got to say so. */
	const arrived = (one: Answer | undefined) =>
		one !== undefined && pages?.messages.some((message) => message.clientId === one.clientId) === true;

	/** The person's message stands in the conversation under this name, whichever
	 * device sent it, or the computer took it and the next read shows it. */
	const stands = (clientId: string) =>
		posted.some(({ answer }) => answer.clientId === clientId) ||
		pages?.messages.some((message) => message.clientId === clientId && !others.has(message.author)) === true;

	/** Keeps the field as the person would find it again. */
	function keepField(): void {
		const text = sending ? before(sending.text, input.value) : input.value;
		const items = [...(sending?.items ?? []), ...picker.items];
		options.draft.write({
			text,
			...(answer ? { answer } : {}),
			...(items.length > 0 ? { items } : {}),
			...(lost.length > 0 ? { filesLost: lost } : {}),
		});
	}

	/** The person changed what the field holds. */
	function edited(): void {
		const attached = picker.items.length > 0;
		const empty = input.value.trim() === "" && !attached;
		// Why a file was not added stays: the field may hold nothing for it.
		if (empty && typeof problem === "string") problem = undefined;
		if (empty || attached) lost = [];
		// The system may end an app in the background without a word.
		keepField();
		paintComposer();
	}

	/** What stands under a message, including the time after a run of messages. */
	function caption(
		message: TeamMessage,
		last: boolean,
		next?: TeamMessage,
	): { lines: readonly CaptionLine[]; waiting: boolean } {
		const compacting = typeof works === "object" && works.compactingSinceMs !== undefined ? agent?.principal : undefined;
		const lines = delivery.lines(message, compacting);
		const status = visibleReceipt(message);
		const continues =
			next?.author === message.author &&
			next.deletedAtMs === undefined &&
			visibleReceipt(next) === status;
		const receipt =
			status !== undefined &&
			!others.has(message.author) &&
			message.deletedAtMs === undefined &&
			!continues;
		const stamp = [];
		if (receipt) stamp.push(t(`talk.receipt.${status}`));
		if (last || receipt)
			stamp.push(
				formatMomentIn(currentLanguage(), "clock", CLOCK, message.createdAtMs),
			);
		if (stamp.length > 0) lines.push({ parts: [{ text: stamp.join(" · ") }] });
		const waiting = !!agent && !closed && !others.has(message.author) && message.deletedAtMs === undefined &&
			!!message.notDelivered?.some((hold) => hold.agent === agent.principal && hold.reason === DELIVERY_WAITING);
		return { lines, waiting };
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
				const meta = caption(message, !(next?.kind === "message" && next.grouped),
					next?.kind === "message" ? next.message : undefined);
				const settled = questions.settled(message, pages?.messages);
				const role = others.has(message.author) ? "agent" : "user";
				const open = message.ask?.state === "open";
				const asked = message.ask?.response?.kind === "secretElsewhere" &&
					((role === "agent" && open) || message.ask.state === "answered");
				const sent = role === "user" && isSentSecret(message);
				const secret = offered && (asked || sent) ? secrets : undefined;
				return {
					key: JSON.stringify([message, meta.lines, settled, !!secret]),
					draw: () => {
						const gone = message.deletedAtMs !== undefined;
						const pictures = files.pictures(message);
						const body = sent && message.editedAtMs === undefined
							? (secret ? "" : t("talk.secret.value"))
							: message.body;
						// Text, files, question, choices.
						const apart = !gone && role === "agent" && message.ask?.response && message.attachments?.length
							? questionApart(body)
							: { words: body, question: "" };
						const drawn = messageRow(
							role,
							gone ? t("talk.deleted") : secret && asked ? t(open ? "talk.secret.asked" : "talk.secret.value") : apart.words,
							false,
							options.copyText,
							pictures.length > 0 ? images.render(row.conversation, pictures) : undefined,
							files.others(message),
							undefined,
							apart.question,
						);
						if (item.grouped) drawn.classList.add("talk__row--grouped");
						const question = gone || secretGiven(settled) === false ? undefined : secret?.card(message.seq, open, sent) ??
							(role === "agent" ? questions.card(message, settled) : undefined);
						if (question) drawn.append(question);
						if (meta.lines.length === 0) return drawn;
						const caption = element("div", "chat__meta-text");
						caption.append(...meta.lines.map((line) => delivery.draw(line, message)));
						if (meta.waiting) caption.dataset.terminalWait = "";
						return withMeta(drawn, caption);
					},
				};
			}
			default:
				return undefined;
		}
	}

	/** Rows stand in timeline order. Change just the action under the newest
	 * wait, keeping the rows, their selection and the scroll anchor intact. */
	function paintTerminal(): void {
		const waits = frame.list.querySelectorAll<HTMLElement>("[data-terminal-wait]");
		const newest = waits[waits.length - 1];
		const target = newest && !stale && options.terminal?.() ? newest : undefined;
		const previous = frame.list.querySelector(".talk__terminal");
		if (previous?.previousElementSibling === target) return;
		previous?.remove();
		if (!target) return;
		const button = talkOpenButton(() => {
			if (!visible || disposed || !frame.list.contains(button)) return;
			const open = options.terminal?.();
			open?.();
		});
		button.classList.add("talk__terminal");
		target.after(button);
	}

	function paintRows(): void {
		const messages = pages?.messages ?? [];
		older.hidden = pages?.older !== true;
		older.disabled = loadingOlder;
		const person = messages.find((message) => !others.has(message.author))?.author ?? "";
		const rows = timelineRows(messages, [], {
			kind: "conversation",
			// Only a known position can put a New line among these messages.
			lastReadSeq: row.lastReadSeq ?? Number.POSITIVE_INFINITY,
			viewer: person,
		});
		frame.keepPlace(() => {
			frame.showRows(rows.flatMap((item, index) => [logRow(item, rows[index + 1]) ?? [], launchRow(item, options.launch, now()) ?? []].flat()));
			paintTerminal();
			images.prune();
		});
	}

	function paint(): void {
		paintRows();
		const mine = ({ text, items }: Said) => {
			const pictures = items.flatMap((item) => ("picture" in item ? [item.picture] : []));
			const others = items.flatMap((item) => ("file" in item ? [{ name: item.name, label: item.name }] : []));
			return messageRow("user", text, false, options.copyText, pictureStrip(pictures), others);
		};
		if (!uploading) progress.textContent = t("chat.queue.sending");
		outgoing.replaceChildren(
			...posted.filter((one) => !arrived(one.answer)).map(mine),
			...(sending && !arrived(sending.answer)
				? [queuedLook(mine(sending), loader(12), progress, ...(uploading ? [stop] : []))]
				: []),
		);
		delivery.repaint();
		paintStatus();
		paintComposer();
		frame.followEnd();
	}

	function showReport(report: string | undefined) {
		const previous = status.querySelector(".talk__report");
		const message = programReport(report);
		if (!message) return previous?.remove();
		const text = ` · ${t("agents.row.programQuote", { message })}`;
		if (!previous) status.append(element("span", "talk__report", text));
		else if (previous.textContent !== text) previous.textContent = text;
	}

	function paintStatus(): void {
		const turn = pages && !stale && typeof works === "object" ? works : undefined;
		if (turn) {
			// The status is a live region. Leave its loader and unchanged words
			// mounted when a different row or just the program's report changed.
			const words = status.querySelector<HTMLElement>(".working-turn");
			if (!drawnTurn || !words || drawnTurn.compactingSinceMs !== turn.compactingSinceMs) {
				status.replaceChildren(...(turn.progressUnconfirmed ? [] : [loader(12)]), workingWords(turn));
			} else {
				if (drawnTurn.progressUnconfirmed !== turn.progressUnconfirmed) {
					if (turn.progressUnconfirmed) status.querySelector(".dure-loader")?.remove();
					else status.prepend(loader(12));
					if (words.firstChild && turn.compactingSinceMs === undefined) words.firstChild.nodeValue = stateWords("working", turn);
				}
				if (drawnTurn.workingSinceMs !== turn.workingSinceMs || drawnTurn.turnClock !== turn.turnClock)
					setWorkingTime(words, turn);
			}
			if (!drawnTurn || drawnTurn.programReport !== turn.programReport) showReport(turn.programReport);
		} else {
			const parts: Node[] = [];
			if (!pages) {
				if (!stale) parts.push(loader(12));
				const said = stale ? t("talk.unreachable", { computer }) : t("chat.loading");
				parts.push(element("span", undefined, said));
			} else if (works === true && !stale) {
				parts.push(loader(12), element("span", undefined, t("chat.status.working")));
			}
			status.replaceChildren(...parts);
		}
		drawnTurn = turn;
		stopMinutes?.();
		stopMinutes = visible && !disposed && turn?.turnClock ? followWorkingMinutes(status) : undefined;
		status.hidden = status.childElementCount === 0;
		const old = stale && readAtMs !== undefined ? staleText(computer, readAtMs, now()) : undefined;
		if (closed) {
			const said = [t("talk.gone", { agent: agentName }), ...(old ? [old] : [])];
			closed.replaceChildren(...said.map((line) => element("p", undefined, line)));
		} else frame.showHint(old);
	}

	/** Why an answer didn't go, in words. */
	function refusedWords(key: string): string {
		// The line over the field says already that the computer can't be reached.
		return t(key === UNREACHABLE && stale && pages ? "talk.refused.unsent" : key, { computer });
	}

	function paintComposer(): void {
		frame.fitInput();
		const empty = input.value.trim() === "" && picker.items.length === 0;
		send.disabled = sending !== undefined || picker.preparing || empty;
		note.hidden = problem === undefined && lost.length === 0;
		if (typeof problem === "object") {
			note.textContent = composerProblemText(problem.added);
			return;
		}
		// Sent again as it is now, it would go without them.
		const line = lost.length > 0 ? FILES_LOST : problem;
		note.textContent = line ? refusedWords(line) : "";
	}

	/** One read at a time; those asked meanwhile are one more after it. */
	function refresh(deliveryWait = false): Promise<void> {
		if (!reading) {
			reading = readNewest(deliveryWait).finally(() => {
				reading = undefined;
			});
			return reading;
		}
		next ??= reading.then(() => {
			next = undefined;
			return refresh(deliveryWait);
		});
		return next;
	}

	async function refreshCard(seq?: number): Promise<void> {
		await refresh();
		if (stale && visible && seq !== undefined) void secrets?.read(seq);
		// An answer can be on a page older than the newest 50. Re-read
		// that card without replacing the newest page or its progress.
		if (disposed || seq === undefined || !pages?.messages.slice(0, -PAGE).some((message) => message.seq === seq)) return;
		const range = { after: seq - 1 };
		const read = await ask(range);
		if (disposed || !read || !pages || !pages.messages.some((message) => message.seq === seq)) return;
		const updated = withPage(pages, range, read.page);
		pages = { ...pages, messages: updated.messages };
		paint();
		if (visible) void secrets?.read();
	}

	async function readNewest(deliveryWait: boolean): Promise<void> {
		if (disposed) return;
		const taken = posted;
		// An older loaded page can still show a wait after newer messages arrive.
		// Follow that page, one bounded read at a time.
		const waiting = deliveryWait && pages?.messages.find((message) => hasDeliveryWait([message]) || hasUnansweredReceipt([message]));
		const range = waiting ? { after: waiting.seq - 1 } : "latest";
		const read = await ask(range);
		if (disposed) return;
		stale = read === undefined;
		if (read) {
			pages = range === "latest" ? withNewest(pages, read.page) : withPage(pages, range, read.page);
			if (range === "latest") {
				posted = posted.filter((one) => !taken.includes(one));
				readAtMs = now();
				options.keep({ readAtMs, answer: read.answer });
			}
			if (!sending && arrived(answer)) settle();
		}
		paint();
		if (visible && read) void secrets?.read();
		followWait();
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
		if (answer) {
			const { text, files = [] } = answer;
			input.value = after(text, input.value) ?? input.value;
			picker.remove(files);
			lost = lost.filter((id) => !files.includes(id));
		}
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

	/** What may go out in place of an answer whose confirmation was lost: what
	 * the field holds, or what was added to that answer where it had arrived. If
	 * neither is certain, why not, as a locale key. */
	async function inPlaceOf(unconfirmed: Answer, said: Said): Promise<Said & { readonly why?: string }> {
		await refresh();
		if (stale) return { ...said, why: UNREACHABLE };
		answer = undefined;
		if (!arrived(unconfirmed)) return said;
		const items = said.items.filter(({ id }) => !unconfirmed.files?.includes(id));
		const added = after(unconfirmed.text, said.text)?.trim();
		// It had files, and only others are here: they may be the same, attached again.
		const anew = unconfirmed.files !== undefined && items.length > 0 && items.length === said.items.length;
		const something = added !== undefined && !anew && (added !== "" || items.length > 0);
		return { text: added ?? said.text, items, ...(something ? {} : { why: "talk.refused.arrived" }) };
	}

	/** It goes back into the field, before what was typed and attached since. */
	function giveBack({ text, items }: Said, why: string | undefined): void {
		sending = undefined;
		uploading = undefined;
		input.value = before(text, input.value);
		picker.restore(items);
		problem = why;
		if (arrived(answer)) settle();
		keepField();
		paint();
	}

	/** The ids an answer carries its files by. Not all of them went: why, as a
	 * locale key, or none where the person stopped it. */
	async function bring(
		items: readonly ComposerItem[],
	): Promise<{ readonly attachments: readonly string[] } | { readonly problem: string | undefined }> {
		const own = new AbortController();
		uploading = own;
		const show = (share: number) => {
			progress.textContent = t("talk.sending", { percent: Math.floor(share * 100) });
		};
		show(0);
		paint();
		try {
			return await uploads.send(items, { signal: own.signal, onProgress: show });
		} catch {
			return { problem: undefined };
		}
	}

	async function sendAnswer(): Promise<void> {
		const said: Said = { text: input.value.trim(), items: picker.items };
		const { length } = said.items;
		if (sending || picker.preparing || (said.text === "" && length === 0)) return;
		if (length > MOST_FILES) {
			problem = { added: "many" };
			return paintComposer();
		}
		const again = isSame(answer, said) ? answer : undefined;
		const name = again?.clientId ?? answerId();
		sending = named(name, said);
		problem = undefined;
		lost = [];
		input.value = "";
		picker.clear();
		frame.pin();
		paint();
		// Until more is known, a person who leaves finds it all here, and an
		// earlier answer's name.
		keepField();
		if (answer && !again) {
			const { why, ...may } = await inPlaceOf(answer, said);
			if (disposed) return;
			if (why) return giveBack(may, why);
			sending = named(name, may);
			paint();
		}
		const own = sending;
		let attachments: readonly string[] = [];
		if (own.items.length > 0) {
			const brought = await bring(own.items);
			if (disposed) return;
			// No answer went out with them: only an earlier try can have arrived.
			if ("problem" in brought) return giveBack(own, brought.problem);
			uploading = undefined;
			({ attachments } = brought);
			paint();
		}
		const seq = newestSaid();
		answer = own.answer;
		// An app that ends before the computer's word finds the answer here.
		keepField();
		const outcome = await told({
			do: "post",
			conversation: row.conversation,
			body: own.text,
			clientId: name,
			...(seq > 0 ? { readThrough: seq } : {}),
			...(attachments.length > 0 ? { attachments } : {}),
		});
		if (disposed) {
			// The conversation may be open again: only this answer is taken out, and
			// one that wasn't taken was left in the field already.
			const field = options.draft.read();
			if (outcome === "done" && field?.answer?.clientId === name) {
				const { text, items = [] } = field;
				const since = items.filter(({ id }) => !own.answer.files?.includes(id));
				options.draft.write({ text: after(own.text, text) ?? text, ...(since.length > 0 ? { items: since } : {}) });
			}
			return;
		}
		if (outcome === "done") {
			sending = undefined;
			answer = undefined;
			posted = [...posted, own];
			readThrough = Math.max(readThrough, seq);
			keepField();
			paint();
		} else {
			const unsure = UNSURE.has(outcome.refused);
			if (outcome.refused === "unknown_attachment") uploads.forget();
			// Not sent at all: only an earlier try can have arrived.
			answer = unsure ? own.answer : again;
			giveBack(own, REFUSED_TEXT.get(outcome.refused) ?? "talk.refused.other");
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
		if (read) void secrets?.read();
	});
	send.addEventListener("click", () => {
		if (sent) return;
		sent = sendAnswer().finally(() => {
			sent = undefined;
		});
	});
	input.addEventListener("input", edited);

	input.value = left?.text ?? "";
	picker.restore(left?.items ?? []);
	paint();
	paintAsks();

	/** Draws what the agent asks again only where it changed, so a button
	 * under the finger, or under a screen reader's focus, stays the one there. */
	function paintAsks(): void {
		const card = options.asks?.();
		if (card?.outerHTML === asks.firstElementChild?.outerHTML) return;
		keepReadingCards(asks, () => {
			asks.replaceChildren(...(card ? [card] : []));
			asks.hidden = !card;
		});
	}

	return {
		giveFirst: () => secrets?.giveFirst(),
		mount(container) {
			frame.mount(container);
		},
		setVisible(shown) {
			if (visible === shown) return;
			visible = shown;
			paintStatus();
			if (visible) void refresh();
			else {
				secrets?.leave();
				frame.release();
			}
			followWait();
		},
		told() {
			if (visible) void refresh();
		},
		listed() {
			if (!visible) return;
			paintAsks();
			frame.keepPlace(paintTerminal);
			frame.followEnd();
		},
		asked() {
			paintAsks();
			if (offered !== secrets?.available()) {
				offered = secrets?.available();
				paint();
				if (visible && offered) void secrets?.read();
			}
			questions.recheck();
		},
		agentWorks(now) {
			if (works === now) return;
			if (typeof works === "object" && typeof now === "object" &&
				works.compactingSinceMs === now.compactingSinceMs && works.workingSinceMs === now.workingSinceMs && works.progressUnconfirmed === now.progressUnconfirmed &&
				works.programReport === now.programReport) {
				if (works.turnClock !== now.turnClock) {
					works = now;
					if (drawnTurn) paintStatus();
				}
				return;
			}
			const wasCompacting = typeof works === "object" && works.compactingSinceMs !== undefined;
			works = now;
			if (wasCompacting !== (typeof works === "object" && works.compactingSinceMs !== undefined) &&
				hasDeliveryWait(pages?.messages ?? [])) paintRows();
			paintStatus();
			frame.followEnd();
		},
		sent: () => {
			const going = [sent, questions.pending(), secrets?.pending(), delivery.pending()].filter((one) => one !== undefined);
			return going.length > 0 ? Promise.all(going).then(() => undefined) : undefined;
		},
		dispose() {
			if (disposed) return;
			disposed = true;
			stopMinutes?.();
			followWait();
			secrets?.dispose();
			files.dispose();
			images.dispose();
			keepField();
			uploading?.abort();
			// A picture still being made ready then has no field to go into.
			picker.clear();
		},
	};
}

/** Why these words may be old: their computer can't be reached, and since when. */
function staleText(computer: string, readAtMs: number, nowMs: number): string {
	return t("talk.stale", { computer, time: momentLabelIn(currentLanguage(), readAtMs, nowMs) });
}
