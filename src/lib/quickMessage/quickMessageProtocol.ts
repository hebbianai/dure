// What the quick message box (#3098) and the main window say to each other.
// The main window holds the one draft and the one Send (quickMessageHost.ts)
// and tells the box what to show; the box tells it what the person did. Both
// sides read what the other sent here, and drop what does not read as one.
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import type { MessageQuote } from "@/lib/team/messageQuote";
import type { TeamNotice } from "@/lib/team/teamModel";
import type { Provider } from "@/types";

/** The floating window's label, as the native side makes it. */
export const QUICK_MESSAGE_WINDOW = "quick-message";
/** The main window to the box: what it shows now. */
export const QUICK_MESSAGE_STATE_EVENT = "quick-message:state";
/** The box to the main window: what the person did. */
export const QUICK_MESSAGE_INTENT_EVENT = "quick-message:intent";
/** The native side to the box: it was shown, by its shortcut or by the app. */
export const QUICK_MESSAGE_SHOWN_EVENT = "quick-message:shown";
/** The native side to the box, on macOS: it hid. There a page is told that it
 * is not seen while its window is only covered. */
export const QUICK_MESSAGE_HIDDEN_EVENT = "quick-message:hidden";
/** The native side to the box, on macOS: the person came into it or left
 * it. There the box's window is a panel, whose own word on the focus is not
 * to be relied on. */
export const QUICK_MESSAGE_IN_BOX_EVENT = "quick-message:in-box";

/** How the box writes to an agent, as Work's screen decides it
 * (workRowBox): into their conversation (`message`), with the first words
 * that open it (`first`), as a prompt through the agent's own composer,
 * which the main window runs for it (`prompt`: a terminal agent's, or a
 * Chat agent's), or not at all: Work shows that agent no composer, or one
 * the box can't run (`opensInDure`). */
export type QuickRecipientKind = "message" | "first" | "prompt" | "opensInDure";

/** One of Work's rows, as the box's picker lists it. */
export interface QuickRecipient {
	/** Work's row key. */
	id: string;
	name: string;
	/** What tells it from another of the same name, in words. */
	detail?: string;
	provider?: Provider;
	waits: boolean;
	kind: QuickRecipientKind;
	/** Files can go with its messages. */
	files: boolean;
}

/** A file in the draft, by the main window's id for it: its bytes stay
 * there. */
interface QuickFile {
	id: string;
	fileName: string;
	mediaType: string;
	bytes: number;
}

/** The message the draft answers, as its box shows it. */
export type QuickQuote = { is: "words"; name: string; words: string } | { is: Exclude<MessageQuote["is"], "words"> };

/** The chosen recipient's draft. */
export interface QuickDraft {
	body: string;
	files: QuickFile[];
	sending: boolean;
	notice?: TeamNotice;
	quote?: QuickQuote;
	/** A `prompt` recipient's composer takes no prompt for now: Send is off,
	 * the draft stays, and Send comes back by itself. In the composer's own
	 * words; empty where it says so elsewhere, or has not said yet. */
	held?: string;
	/** The words `held` is said of, where it is said of the words alone (they
	 * name what is not sent as a message): other words the person types in
	 * the box go to the composer with a Send, and it answers for those. */
	heldForWords?: string;
	/** What that composer says of a send, or of files, that failed. */
	failure?: QuickFailure;
	/** That composer's draft takes no edit for now (it is on its way between
	 * this window and another): the box's field is read-only and Send is
	 * off, as the composer's are, with no words for it. */
	readOnly?: true;
	/** What only Dure can do for this recipient now, in words: the box shows
	 * that one line with a button that opens Dure on the recipient
	 * (`openInDure`). Send is on or off by `held`, as without it: on while the
	 * agent waits for an approval or an answer, off where the composer takes
	 * nothing until Dure has acted. */
	inDure?: string;
}

/** A failure as the agent's composer words it (ActionErrorPresentation):
 * the sentence, the backend's own token and words for it, and when. `over`
 * once what failed it is past, and sending again gets through. */
export interface QuickFailure {
	message: string;
	detail?: string;
	cause?: string;
	atMs?: number;
	over?: true;
}

/** One showing of the box: the box's run, and its count of the times it
 * was shown. */
export interface QuickOpening {
	from: string;
	count: number;
}

export interface QuickMessageState {
	/** The main window's run of the host: a new one starts `rev` again. */
	host: string;
	/** Counts up with every state one host sends. */
	rev: number;
	/** The showing of the box the host last heard open, as the box named it:
	 * the first state that names a showing is that showing's answer, and one
	 * still on its way from the showing before is not. None where the host
	 * heard no box open. */
	opening?: QuickOpening;
	recipients: QuickRecipient[];
	/** None until the person picks one, or while the one picked is gone. */
	chosen: string | null;
	draft: QuickDraft | null;
	/** The latest edit of the box (`from`, `seq`) the host heard: words the
	 * box wrote since are not in `draft` yet, and `draft` is what stands after
	 * it, also where it took none of that edit's words (`readOnly`, or a send
	 * of it on its way). `unwritten` where those words had nobody to be kept
	 * for, the one they were for no longer chosen: only the box has them.
	 * `refused` where none were written because another changed the draft's
	 * words since the state they were typed on: the box takes the draft as it
	 * stands at once, though the person typed on. */
	applied: { from: string; seq: number; unwritten?: true; refused?: true };
}

/** A file the box read in, with its bytes, by the box's own id for it: the
 * main window keeps that id, so the box shows the file at once and knows it
 * again when the main window's draft has it. */
export interface QuickFileAdded {
	id: string;
	fileName: string;
	mediaType: string;
	bytes: number;
	dataB64: string;
}

/** One state of the main window: its run, and the state's number. */
export interface QuickStateRef {
	host: string;
	rev: number;
}

/** What the person did in the box. `from` names the box's run; `seq` counts
 * its edits, in order; `to` is the recipient the box showed when it was
 * done, so nothing lands in another's draft. `on` is the state the box had
 * taken its words from when it was done: what was done on a state from
 * before the box was last shown, or on another main window's, was done to
 * what the box still showed of then, and changes no draft. Nor do words
 * typed on a state from before another than the box changed the draft's
 * words: written, they would take that change away. A write `after` is of
 * words typed for one just chosen, before the box was told what that one's
 * draft holds: they go after whatever it holds, on a line of their own,
 * which takes nothing away whatever state they were typed on. `opening`
 * counts the box's showings: it says that it opened once more while a
 * showing goes unanswered, with the same number. */
export type QuickMessageIntent = { from: string; on: QuickStateRef } & (
	| { kind: "opened"; opening: number }
	| { kind: "closed" }
	| { kind: "choose"; seq: number; id: string }
	| { kind: "write"; seq: number; to: string; body: string; after?: true }
	| { kind: "send"; seq: number; to: string; body: string }
	| { kind: "attach"; seq: number; to: string; files: QuickFileAdded[] }
	| { kind: "detach"; to: string; id: string }
	| { kind: "unquote"; to: string }
	| { kind: "dismiss"; to: string }
	| { kind: "openInDure"; id: string }
	| { kind: "newAgent" }
);

/** Words typed without sight of a draft, put after what it holds, on a line
 * of their own. */
export function quickWordsAfter(held: string, typed: string): string {
	if (held === "") return typed;
	return `${held}${held.endsWith("\n") ? "" : "\n"}${typed}`;
}

type Unnamed<Intent> = Intent extends unknown ? Omit<Intent, "from" | "on"> : never;
/** What the box asks, before it names its run and the state it asks on. */
export type QuickMessageAsk = Unnamed<QuickMessageIntent>;

type Fields = Record<string, unknown>;

const fields = (value: unknown): Fields | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Fields) : undefined;
const text = (value: unknown): value is string => typeof value === "string";
const count = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
const optionalCount = (value: unknown) => value === undefined || count(value);
const KINDS: ReadonlySet<string> = new Set<QuickRecipientKind>(["message", "first", "prompt", "opensInDure"]);
const GONE: ReadonlySet<string> = new Set(["deleted", "removed", "earlier"]);

/** Each of `values` that reads, or nothing when one does not. */
function every<T>(values: unknown, read: (value: unknown) => T | undefined): T[] | undefined {
	if (!Array.isArray(values)) return undefined;
	const read_ = values.map(read);
	return read_.every((each) => each !== undefined) ? (read_ as T[]) : undefined;
}

function readRecipient(value: unknown): QuickRecipient | undefined {
	const row = fields(value);
	if (!row || !text(row.id) || !text(row.name) || typeof row.waits !== "boolean") return undefined;
	if (!text(row.kind) || !KINDS.has(row.kind) || typeof row.files !== "boolean") return undefined;
	if (row.detail !== undefined && !text(row.detail)) return undefined;
	const provider = PROVIDER_IDS.includes(row.provider as Provider) ? (row.provider as Provider) : undefined;
	return {
		id: row.id,
		name: row.name,
		...(row.detail === undefined ? {} : { detail: row.detail }),
		...(provider ? { provider } : {}),
		waits: row.waits,
		kind: row.kind as QuickRecipientKind,
		files: row.files,
	};
}

function readFile(value: unknown): QuickFile | undefined {
	const file = fields(value);
	if (!file || !text(file.id) || !text(file.fileName) || !text(file.mediaType) || !count(file.bytes)) return undefined;
	return { id: file.id, fileName: file.fileName, mediaType: file.mediaType, bytes: file.bytes };
}

function readNotice(value: unknown): TeamNotice | undefined {
	const notice = fields(value);
	if (!notice || !text(notice.reason)) return undefined;
	if (!optionalCount(notice.untilMs) || !optionalCount(notice.retryAfterMs) || !optionalCount(notice.count)) {
		return undefined;
	}
	return {
		reason: notice.reason,
		...(notice.untilMs === undefined ? {} : { untilMs: notice.untilMs as number }),
		...(notice.retryAfterMs === undefined ? {} : { retryAfterMs: notice.retryAfterMs as number }),
		...(notice.count === undefined ? {} : { count: notice.count as number }),
	};
}

function readQuote(value: unknown): QuickQuote | undefined {
	const quote = fields(value);
	if (!quote || !text(quote.is)) return undefined;
	if (quote.is === "words") {
		return text(quote.name) && text(quote.words) ? { is: "words", name: quote.name, words: quote.words } : undefined;
	}
	return GONE.has(quote.is) ? { is: quote.is as Exclude<MessageQuote["is"], "words"> } : undefined;
}

function readFailure(value: unknown): QuickFailure | undefined {
	const failure = fields(value);
	if (!failure || !text(failure.message) || !optionalCount(failure.atMs)) return undefined;
	if (failure.detail !== undefined && !text(failure.detail)) return undefined;
	if (failure.cause !== undefined && !text(failure.cause)) return undefined;
	if (failure.over !== undefined && failure.over !== true) return undefined;
	return {
		message: failure.message,
		...(failure.detail === undefined ? {} : { detail: failure.detail }),
		...(failure.cause === undefined ? {} : { cause: failure.cause }),
		...(failure.atMs === undefined ? {} : { atMs: failure.atMs as number }),
		...(failure.over ? { over: true as const } : {}),
	};
}

function readDraft(value: unknown): QuickDraft | undefined {
	const draft = fields(value);
	if (!draft || !text(draft.body) || typeof draft.sending !== "boolean") return undefined;
	const files = every(draft.files, readFile);
	if (!files) return undefined;
	const notice = draft.notice === undefined ? undefined : readNotice(draft.notice);
	const quote = draft.quote === undefined ? undefined : readQuote(draft.quote);
	if ((draft.notice !== undefined && !notice) || (draft.quote !== undefined && !quote)) return undefined;
	if (draft.held !== undefined && !text(draft.held)) return undefined;
	if (draft.heldForWords !== undefined && !text(draft.heldForWords)) return undefined;
	const failure = draft.failure === undefined ? undefined : readFailure(draft.failure);
	if (draft.failure !== undefined && !failure) return undefined;
	if (draft.readOnly !== undefined && draft.readOnly !== true) return undefined;
	if (draft.inDure !== undefined && !text(draft.inDure)) return undefined;
	return {
		body: draft.body,
		files,
		sending: draft.sending,
		...(notice ? { notice } : {}),
		...(quote ? { quote } : {}),
		...(draft.held === undefined ? {} : { held: draft.held }),
		// Of no hold, it says nothing.
		...(draft.held !== undefined && draft.heldForWords !== undefined ? { heldForWords: draft.heldForWords } : {}),
		...(failure ? { failure } : {}),
		...(draft.readOnly ? { readOnly: true as const } : {}),
		// A line with no words is no line: the button says nothing alone.
		...(draft.inDure ? { inDure: draft.inDure } : {}),
	};
}

/** The main window's state as the box takes it, or nothing. */
export function readQuickMessageState(value: unknown): QuickMessageState | undefined {
	const state = fields(value);
	if (!state || !text(state.host) || !count(state.rev)) return undefined;
	const recipients = every(state.recipients, readRecipient);
	const applied = fields(state.applied);
	if (!recipients || !applied || !text(applied.from) || !count(applied.seq)) return undefined;
	if (applied.unwritten !== undefined && applied.unwritten !== true) return undefined;
	if (applied.refused !== undefined && applied.refused !== true) return undefined;
	if (state.chosen !== null && !text(state.chosen)) return undefined;
	const draft = state.draft === null ? null : readDraft(state.draft);
	if (draft === undefined) return undefined;
	const opening = state.opening === undefined ? undefined : fields(state.opening);
	if (state.opening !== undefined && (!opening || !text(opening.from) || !count(opening.count))) return undefined;
	return {
		host: state.host,
		rev: state.rev,
		...(opening ? { opening: { from: opening.from as string, count: opening.count as number } } : {}),
		recipients,
		chosen: state.chosen,
		draft,
		applied: {
			from: applied.from,
			seq: applied.seq,
			...(applied.unwritten ? { unwritten: true as const } : {}),
			...(applied.refused ? { refused: true as const } : {}),
		},
	};
}

function readAdded(value: unknown): QuickFileAdded | undefined {
	const file = fields(value);
	if (!file || !text(file.id) || !text(file.fileName) || !text(file.mediaType) || !count(file.bytes)) return undefined;
	if (!text(file.dataB64)) return undefined;
	return { id: file.id, fileName: file.fileName, mediaType: file.mediaType, bytes: file.bytes, dataB64: file.dataB64 };
}

/** Whether the person is in the box, as the native side says it on macOS. */
export function readQuickMessageInBox(value: unknown): boolean | undefined {
	const said = fields(value);
	return typeof said?.inBox === "boolean" ? said.inBox : undefined;
}

/** What the box asked, as the main window takes it, or nothing. */
export function readQuickMessageIntent(value: unknown): QuickMessageIntent | undefined {
	const intent = fields(value);
	if (!intent || !text(intent.from) || !text(intent.kind)) return undefined;
	const seen = fields(intent.on);
	if (!seen || !text(seen.host) || !count(seen.rev)) return undefined;
	const { from } = intent;
	const on = { host: seen.host, rev: seen.rev };
	switch (intent.kind) {
		case "opened":
			return count(intent.opening) ? { from, on, kind: "opened", opening: intent.opening } : undefined;
		case "closed":
		case "newAgent":
			return { from, on, kind: intent.kind };
		case "choose":
			return count(intent.seq) && text(intent.id)
				? { from, on, kind: "choose", seq: intent.seq, id: intent.id }
				: undefined;
		case "write":
		case "send": {
			if (!count(intent.seq) || !text(intent.to) || !text(intent.body)) return undefined;
			const words = { from, on, seq: intent.seq, to: intent.to, body: intent.body };
			if (intent.kind === "send" || intent.after === undefined) return { ...words, kind: intent.kind };
			// Words to go after a draft are not written in its place: one that
			// does not say plainly which it is, is dropped.
			return intent.after === true ? { ...words, kind: "write", after: true } : undefined;
		}
		case "attach": {
			const files = every(intent.files, readAdded);
			return count(intent.seq) && text(intent.to) && files
				? { from, on, kind: "attach", seq: intent.seq, to: intent.to, files }
				: undefined;
		}
		case "detach":
			return text(intent.to) && text(intent.id)
				? { from, on, kind: "detach", to: intent.to, id: intent.id }
				: undefined;
		case "unquote":
		case "dismiss":
			return text(intent.to) ? { from, on, kind: intent.kind, to: intent.to } : undefined;
		case "openInDure":
			return text(intent.id) ? { from, on, kind: "openInDure", id: intent.id } : undefined;
		default:
			return undefined;
	}
}
