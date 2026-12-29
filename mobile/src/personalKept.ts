/**
 * What this phone keeps of what agents said, so that a computer that can't be
 * reached still shows its last words, with when they were read (#2824): the
 * list of every computer, and the conversations opened last. With them stays
 * what the person wrote and didn't get sent. All are bounded, and "Forget"
 * clears them with the rest of the store (`phoneForget.ts`).
 *
 * What is kept of a computer is its own answer, read again by whoever shows it.
 */

import { recentKey } from "@/lib/team/recentConversations";
import { noChoices, type WorkListChoices } from "@/lib/work/workSections";
import type { ComposerItem } from "./composerPictures";
import { placeOf } from "./personalPlaces";

/** An answer as the computer gave it, and when. */
export interface Kept {
	readonly readAtMs: number;
	readonly answer: unknown;
}

interface KeptTalk extends Kept {
	readonly hubId: string;
	readonly conversation: string;
}

/** An answer under its name: sent again with it, it posts once. */
export interface Answer {
	readonly text: string;
	readonly clientId: string;
	/** The files it carries, by what they were sent as (`ComposerItem.id`). */
	readonly files?: readonly string[];
	/** The message it replies to, when it targets one (#4837). */
	readonly replyTo?: number;
}

/** What the person left in a conversation's field. */
export interface Draft {
	readonly text: string;
	/** Alert replies wait separately from the agent's ordinary draft. */
	readonly replies?: readonly Unsent[];
	/** The answer in it that a computer never confirmed. */
	readonly answer?: Answer;
	/** The files in it, for as long as the app runs: the store has no room. */
	readonly items?: readonly ComposerItem[];
	/** The files it had when the app ended, by their IDs. */
	readonly filesLost?: readonly string[];
	/** The message the person chose to reply to (#4837). */
	readonly replyTo?: number;
}

/** An answer that was not sent from where it was typed (Rust `UnsentAnswer`). */
export interface Unsent {
	readonly text: string;
	readonly uncertain?: boolean;
	readonly conversationChanged?: boolean;
	readonly interactionSessionId?: string;
	/** Preserve the press and its original words through edits and undo. */
	readonly edited?: string;
	/** Its name, where it may have arrived after all. */
	readonly clientId?: string;
}

/** An answer given back stands before what was typed since. */
export const before = (answer: string, typed: string) =>
	answer === "" ? typed : typed.trim() === "" ? answer : `${answer}\n${typed}`;

interface KeptDraft extends Omit<Draft, "items" | "filesLost"> {
	readonly hubId: string;
	readonly conversation: string;
	/** The files with it, whose bytes only `leftItems` has. */
	readonly files?: readonly string[];
}

const HIDDEN_KEY = "dure.phone.work.hidden.v1";
const MOST_HIDDEN = 256;
const LISTS_KEY = "dure.phone.personal.v1";
const TALKS_KEY = "dure.phone.personal.talks.v1";
const DRAFTS_KEY = "dure.phone.personal.drafts.v1";
/** How many drafts are kept: those left last. */
const MOST_DRAFTS = 50;
/** How many conversations are kept: those opened last. */
const MOST_TALKS = 10;
/** How much of one is kept: its newest messages, in characters. */
const MOST_CHARS = 64 * 1024;

const isKept = (value: unknown): value is Kept =>
	typeof value === "object" && value !== null && Number.isSafeInteger((value as Partial<Kept>).readAtMs);

function load(storage: Storage, key: string): unknown {
	try {
		return JSON.parse(storage.getItem(key) ?? "null");
	} catch {
		return null;
	}
}

function save(storage: Storage, key: string, value: unknown): void {
	try {
		storage.setItem(key, JSON.stringify(value));
	} catch {
		// A full or blocked store: what was read now still shows.
	}
}

/** Only hidden rows are kept. Forget clears them with the other phone stores. */
function boundedHidden(value: unknown): WorkListChoices["hidden"] {
	if (!value || typeof value !== "object" || Array.isArray(value)) return {};
	return Object.fromEntries(Object.entries(value)
		.filter((pair): pair is [string, string] => typeof pair[1] === "string")
		.slice(-MOST_HIDDEN));
}

export function keptWorkChoices(storage: Storage): WorkListChoices {
	return { ...noChoices, hidden: boundedHidden(load(storage, HIDDEN_KEY)) };
}

export function keepWorkChoices(storage: Storage, choices: WorkListChoices): void {
	save(storage, HIDDEN_KEY, boundedHidden(choices.hidden));
}

/** The files left in a field, by its conversation. Only a draft that is kept has any. */
const leftItems = new Map<string, readonly ComposerItem[]>();

function saveDrafts(storage: Storage, drafts: readonly KeptDraft[]): void {
	save(storage, DRAFTS_KEY, drafts);
	const kept = new Set(drafts.map((each) => recentKey(each.hubId, each.conversation)));
	for (const key of leftItems.keys()) if (!kept.has(key)) leftItems.delete(key);
}

/** This phone forgets everything: the files go from memory too. */
export const forgetLeftItems = (): void => leftItems.clear();

/** Each computer's list, by its ID. */
export function keptLists(storage: Storage): ReadonlyMap<string, Kept> {
	const lists = load(storage, LISTS_KEY);
	return new Map(
		Object.entries(typeof lists === "object" && lists !== null ? lists : {}).filter(
			(entry): entry is [string, Kept] => isKept(entry[1]),
		),
	);
}

/** Keeps these lists and no other. A conversation goes with its computer's list,
 * and what the person wrote once its computer isn't `paired`. */
export function keepLists(
	storage: Storage,
	lists: ReadonlyMap<string, Kept>,
	paired: ReadonlySet<string>,
): void {
	save(storage, LISTS_KEY, Object.fromEntries(lists));
	const talks = keptTalks(storage);
	const listed = talks.filter((talk) => lists.has(talk.hubId));
	if (listed.length < talks.length) save(storage, TALKS_KEY, listed);
	const drafts = keptDrafts(storage);
	// A server draft can predate its first list. Its computer holds the pairing.
	const left = drafts.filter((draft) => paired.has(placeOf(draft.hubId).hubId));
	if (left.length < drafts.length) saveDrafts(storage, left);
}

/** Nothing is kept of a computer whose list isn't: it was unpaired, though a
 * conversation of it may still be open. */
const isKnown = (storage: Storage, hubId: string) => keptLists(storage).has(hubId);

/** Last opened first. */
function keptTalks(storage: Storage): readonly KeptTalk[] {
	const talks = load(storage, TALKS_KEY);
	return Array.isArray(talks) ? talks.filter((talk): talk is KeptTalk => isKept(talk)) : [];
}

export function keptTalk(storage: Storage, hubId: string, conversation: string): Kept | undefined {
	return keptTalks(storage).find((talk) => talk.hubId === hubId && talk.conversation === conversation);
}

export function keepTalk(storage: Storage, hubId: string, conversation: string, kept: Kept): void {
	if (!isKnown(storage, hubId)) return;
	const others = keptTalks(storage).filter(
		(talk) => talk.hubId !== hubId || talk.conversation !== conversation,
	);
	const talk: KeptTalk = { hubId, conversation, readAtMs: kept.readAtMs, answer: newest(kept.answer) };
	save(storage, TALKS_KEY, [talk, ...others].slice(0, MOST_TALKS));
}

/** Left last first. */
function keptDrafts(storage: Storage): readonly KeptDraft[] {
	const drafts = load(storage, DRAFTS_KEY);
	return Array.isArray(drafts) ? drafts.filter(isDraft) : [];
}

const isSeq = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value) && value > 0;

function isDraft(value: unknown): value is KeptDraft {
	const { hubId, text, answer, files, replyTo, replies } = (value ?? {}) as Partial<KeptDraft>;
	return (
		typeof hubId === "string" &&
		typeof text === "string" &&
		(replies === undefined || (Array.isArray(replies) && replies.every((reply) =>
			typeof reply?.text === "string" &&
			(reply.uncertain === undefined || typeof reply.uncertain === "boolean") &&
			(reply.conversationChanged === undefined || typeof reply.conversationChanged === "boolean") &&
			(reply.edited === undefined || typeof reply.edited === "string") &&
			(reply.clientId === undefined || typeof reply.clientId === "string") &&
			(reply.interactionSessionId === undefined || typeof reply.interactionSessionId === "string")))) &&
		(files === undefined || Array.isArray(files)) &&
		(replyTo === undefined || isSeq(replyTo)) &&
		(answer === undefined ||
			(typeof answer?.text === "string" &&
				typeof answer.clientId === "string" &&
				(answer.files === undefined || Array.isArray(answer.files)) &&
				(answer.replyTo === undefined || isSeq(answer.replyTo))))
	);
}

/** Conversations with a send the computer has not confirmed. */
export function unconfirmedTalks(storage: Storage): ReadonlySet<string> {
	return new Set(keptDrafts(storage).filter((draft) => draft.answer).map((draft) => recentKey(draft.hubId, draft.conversation)));
}

/** What the person left in this conversation's field. */
export function keptDraft(storage: Storage, hubId: string, conversation: string): Draft | undefined {
	const kept = keptDrafts(storage).find((each) => each.hubId === hubId && each.conversation === conversation);
	if (!kept) return undefined;
	const { text, answer, files, replyTo } = kept;
	const items = leftItems.get(recentKey(hubId, conversation));
	return {
		text,
		...(answer ? { answer } : {}),
		...(kept.replies ? { replies: kept.replies } : {}),
		...(replyTo !== undefined ? { replyTo } : {}),
		...(items ? { items } : files ? { filesLost: files } : {}),
	};
}

/** A paired place can open a conversation before its first list lands, and a
 * server can be missing from its computer's listing for a while. What is kept
 * can always be changed, or a sent text would come back as unsent: unpairing
 * removes it (`keepLists`). Check again on each write: unpairing can leave a
 * conversation open. */
export function keepDraft(
	storage: Storage, hubId: string, conversation: string, draft: Draft, paired?: (id: string) => boolean,
): void {
	if (
		isKnown(storage, hubId) || paired?.(hubId) || paired?.(placeOf(hubId).hubId) ||
		keptDraft(storage, hubId, conversation)
	) writeDraft(storage, hubId, conversation, draft);
}

function writeDraft(storage: Storage, hubId: string, conversation: string, draft: Draft): void {
	const drafts = keptDrafts(storage);
	const others = drafts.filter((each) => each.hubId !== hubId || each.conversation !== conversation);
	const { items = [], filesLost = [] } = draft;
	const files = [...filesLost, ...items.map(({ id }) => id)];
	const key = recentKey(hubId, conversation);
	if (items.length > 0) leftItems.set(key, items);
	else leftItems.delete(key);
	const empty = !draft.replies?.length && draft.text.trim() === "" && items.length === 0 && draft.replyTo === undefined && draft.answer === undefined;
	if (empty && others.length === drafts.length) return;
	const kept: KeptDraft = {
		hubId,
		conversation,
		text: draft.text,
		...(draft.replies?.length ? { replies: draft.replies } : {}),
		...(draft.answer ? { answer: draft.answer } : {}),
		...(draft.replyTo !== undefined ? { replyTo: draft.replyTo } : {}),
		...(files.length > 0 ? { files } : {}),
	};
	saveDrafts(storage, empty ? others : [kept, ...others].slice(0, MOST_DRAFTS));
}

/** Agent boxes share the draft store and its pairing lifetime. Their keys
 * cannot be conversation IDs, even before a computer has listed the agent. */
const AGENT = "\0agent:";
export const agentBox = (id: string) => AGENT + id;
export interface ReplyKey {
	readonly hubId: string;
	readonly agentId: string;
}

export function agentDraft({ hubId, agentId }: ReplyKey) {
	const box = agentBox(agentId);
	return {
		read: () => keptDraft(localStorage, hubId, box),
		write: (draft: Draft) => keepDraft(localStorage, hubId, box, draft),
	};
}

/**
 * Puts an answer that was not sent before what is in the field. An unconfirmed
 * one that is there already stays first: it is found by how the field begins.
 *
 * Its computer is paired, though this phone may have no list of it yet: the
 * first thing an agent there says can be answered on its alert.
 */
export function putBack(storage: Storage, hubId: string, conversation: string, unsent: Unsent): void {
	const left = keptDraft(storage, hubId, conversation);
	const { text, clientId } = unsent;
	if (conversation.startsWith(AGENT)) {
		const waiting = left?.replies ?? [];
		if (clientId && waiting.some((other) => other.clientId === clientId)) return;
		writeDraft(storage, hubId, conversation, { text: left?.text ?? "", replies: [...waiting, unsent] });
		return;
	}
	const draft: Draft = left?.answer
		? { text: before(left.text, text) }
		: { text: before(text, left?.text ?? ""), ...(clientId === undefined ? {} : { answer: { text, clientId } }) };
	writeDraft(storage, hubId, conversation, { ...left, ...draft });
}

/** The answer with as many of its newest messages as are kept. */
function newest(answer: unknown): unknown {
	const page = (answer as { with?: { messages?: unknown } } | null)?.with;
	const messages = page?.messages;
	if (!Array.isArray(messages)) return answer;
	let first = messages.length;
	for (let room = MOST_CHARS; first > 0; first -= 1) {
		room -= JSON.stringify(messages[first - 1]).length;
		if (room < 0) break;
	}
	if (first === 0) return answer;
	return { ...(answer as object), with: { ...page, messages: messages.slice(first), more: true } };
}
