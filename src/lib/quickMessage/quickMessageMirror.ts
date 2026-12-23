// The quick message box's words (#3098): typed here at once, kept by the
// main window. The box shows what the person types without waiting for the
// main window, and takes the main window's words only once it has applied
// every edit the box sent: an older echo never takes back what was typed
// since. Shown again, it takes keys at once too, and tells the main window
// what they changed only once that has said what the draft is now. So it
// does for the one just chosen: what is typed before the main window said
// what that one's draft holds goes after it, once it has, or as the person
// turns from that one first.
import {
	type QuickMessageAsk,
	type QuickMessageState,
	type QuickStateRef,
	quickWordsAfter,
} from "@/lib/quickMessage/quickMessageProtocol";

/** A file the box added that the main window has not answered for yet:
 * shown at once, by the box's own id, which the main window keeps. */
export interface QuickMirrorFile {
	id: string;
	fileName: string;
	mediaType: string;
	bytes: number;
	/** The attach that brought it. */
	seq: number;
}

/** A showing of the box the main window has not answered yet. */
interface QuickUnanswered {
	/** The showing, as the box counts them. */
	opening: number;
	/** The box's last edit when it came up: later ones were done in it. */
	seq: number;
	/** What the box showed then of the one it writes to (`shownAs`). */
	was: string;
	/** It came up for one just chosen, whose draft the main window had not
	 * told it: an empty field, which is nothing of that draft to compare. */
	unseen?: true;
}

export interface QuickMirror {
	/** This run of the box. */
	me: string;
	/** The box's last edit, counted from one; none sent yet is 0. Words typed
	 * for one just chosen are no edit until they are told (`mirrorWrite`). */
	seq: number;
	/** The choice or the Send the main window has not applied yet. Until it
	 * applied a choice, the box does not know the chosen one's draft: words
	 * typed meanwhile stay here, told to nobody, and no Send goes
	 * (`mirrorState`, `mirrorLeaves`). Until it applied a Send, the words are
	 * on their way. */
	awaits: { seq: number; for: "choice" | "send" } | null;
	/** The run of the main window last heard, and its last state's number. */
	host?: string;
	rev: number;
	/** The state the words shown were taken from: what the person does is
	 * done on it. Not a later one only heard while they typed. */
	on: number;
	/** The box's edits up to this one are not waited for any more: a showing's
	 * first state took their place. */
	settled: number;
	/** The showing the main window has not answered yet: the box takes keys
	 * at once, on what it showed when it came up, and tells the main window
	 * nothing that changes a draft until its first state for this showing
	 * says whether the draft is still that (`mirrorState`). */
	unanswered: QuickUnanswered | null;
	/** The recipient shown, and the words. */
	to: string | null;
	body: string;
	files: QuickMirrorFile[];
}

/** What the box takes of a state: its mirror, and what it tells the main
 * window again. `first` where the state answered a showing: whether it
 * shows `same` as the box did when it came up, so that what the person did
 * since stands, or `other`, and none of that does. Where they chose someone
 * in that showing, what they did since was done for that one, and stands. */
export interface QuickMirrorVerdict {
	mirror: QuickMirror;
	asks: QuickMessageAsk[];
	first?: "same" | "other";
}

export function quickMirror(me: string): QuickMirror {
	return { me, seq: 0, awaits: null, rev: 0, on: 0, settled: 0, unanswered: null, to: null, body: "", files: [] };
}

/** What a box shows of the one it writes to, to tell whether a state shows
 * the same: whom, the words, the files and the reply. */
function shownAs(
	to: string | null,
	body: string,
	files: readonly { id: string; fileName: string; bytes: number }[],
	quote: unknown,
): string {
	return JSON.stringify([to, body, files.map((file) => [file.id, file.fileName, file.bytes]), quote ?? null]);
}

/** The box as it comes up for its showing `opening`, and the state it shows
 * until the main window answers that showing. The words are what the last
 * showing left, and the person types on them at once.
 *
 * Words that were on their way when the box was last shown are shown as
 * gone: the main window hides the box once they went, and the box hears no
 * more of them. A choice of then counts as made; one the main window had
 * not answered leaves the field empty, of a draft the box has not seen
 * (`unseen`). Where the showing before was never answered, what was typed
 * in it is still only here: it stays, on what the box showed when that one
 * began; a Send or a file of then is not kept. */
export function mirrorShown(
	mirror: QuickMirror,
	state: QuickMessageState | undefined,
	opening: number,
): { mirror: QuickMirror; state: QuickMessageState | undefined } {
	const before = mirror.unanswered;
	const unseen = mirrorChoosing(mirror) ? ({ unseen: true } as const) : {};
	if (before) {
		const files = mirror.files.filter((file) => file.seq <= before.seq);
		return { mirror: { ...mirror, awaits: null, files, unanswered: { ...before, opening, ...unseen } }, state };
	}
	const theirs = mirror.to !== null && state?.chosen === mirror.to ? state.draft : null;
	if (mirrorSending(mirror, state)) {
		const was = shownAs(mirror.to, "", [], undefined);
		return {
			mirror: { ...mirror, awaits: null, body: "", files: [], unanswered: { opening, seq: mirror.seq, was } },
			state: state && theirs ? { ...state, draft: { body: "", files: [], sending: false } } : state,
		};
	}
	const was = shownAs(mirror.to, mirror.body, mirrorFiles(mirror, theirs?.files ?? []), theirs?.quote);
	return { mirror: { ...mirror, awaits: null, unanswered: { opening, seq: mirror.seq, was, ...unseen } }, state };
}

/** Whether the main window has not answered this showing of the box yet. */
export function mirrorUnanswered(mirror: QuickMirror): boolean {
	return mirror.unanswered !== null;
}

/** Whether the person typed, sent or added a file in a showing the main
 * window has not answered yet. */
export function mirrorTypedUnanswered(mirror: QuickMirror): boolean {
	return mirror.unanswered !== null && mirror.seq > mirror.unanswered.seq;
}

/** The state the box's words were taken from, as it tells the main window
 * with what the person does. */
export function mirrorOn(mirror: QuickMirror): QuickStateRef {
	return { host: mirror.host ?? "", rev: mirror.on };
}

/** The box once `state` came, or undefined when none of it is shown: it is
 * no newer than one taken from the same main window, or the box waits for
 * the answer to its showing and this is not it (a state still on its way
 * from the showing before is not what the person types on).
 *
 * The answer to a showing shows either what the box showed when it came up
 * (whom, the words, the files, the reply), and then what the person typed
 * or sent since stands and goes to the main window now, as done on that
 * state; or something else, and then the box shows the state as it is:
 * nothing typed on what an earlier showing left is written over a draft
 * that changed since, and no Send of it goes. Where the box came up for one
 * just chosen, it showed nothing of that one's draft to compare: what was
 * typed on its empty field goes after the draft the answer tells, and an
 * Enter of then sends nothing, the person not having seen those words.
 *
 * Words typed while a choice waited for its answer were typed on a field
 * shown empty. The answer says what the chosen one's draft holds: they go
 * after that, on a line of their own, and are told to the main window now,
 * as typed on that state. Where the choice was not taken, the box shows
 * the state as it is, and waits for none of those words.
 *
 * After that the words and the recipient follow the main window's only once
 * it applied the box's last edit; until then they stay as typed, unless it
 * says it wrote none of an edit's words for another's change. Then the
 * box shows the draft as the main window holds it, also where that draft
 * took none of the box's last words (a send of it on its way, a draft
 * between windows, words another put there since the state they were typed
 * on): words typed before the box saw that are dropped, so nothing typed
 * over an older draft is written later over what it became.
 * Only words whose recipient is gone stay, with nobody chosen. */
export function mirrorState(mirror: QuickMirror, state: QuickMessageState): QuickMirrorVerdict | undefined {
	if (state.host === mirror.host && state.rev <= mirror.rev) return undefined;
	const showing = mirror.unanswered;
	if (showing && !(state.opening?.from === mirror.me && state.opening.count === showing.opening)) return undefined;
	const next = { ...mirror, host: state.host, rev: state.rev, unanswered: null, settled: showing?.seq ?? mirror.settled };
	// A choice made before the answer came is the main window's to answer
	// like any other: the words shown next are the chosen one's. A file added
	// since the choice was added for that one, on no words of an older state:
	// it goes now, as done on this one.
	if (showing && mirror.awaits?.for === "choice") {
		return { ...followed(mirror, { ...next, on: state.rev }, state), first: "same" };
	}
	if (showing) {
		const shown = { ...next, awaits: null, on: state.rev, to: state.chosen, body: state.draft?.body ?? "" };
		const draft = state.draft;
		const { to, body } = mirror;
		if (showing.unseen) {
			if (to === null || state.chosen !== to) {
				return { mirror: { ...shown, files: [], settled: mirror.seq }, asks: [], first: "other" };
			}
			// A file added since was added for that one, and goes now.
			const files = mirror.files.filter((file) => file.seq > showing.seq);
			if (!body.trim()) return { mirror: { ...shown, files, settled: mirror.seq }, asks: [], first: "same" };
			const told = quickWordsAfter(draft?.body ?? "", body);
			// Numbered anew: what goes now is the last thing the box did.
			const seq = mirror.seq + 1;
			return {
				mirror: { ...next, awaits: null, on: state.rev, seq, body: told, files },
				asks: [{ kind: "write", seq, to, body: told }],
				first: "same",
			};
		}
		const same = showing.was === shownAs(state.chosen, draft?.body ?? "", draft?.files ?? [], draft?.quote);
		if (!same || mirror.seq === showing.seq || to === null) {
			return { mirror: { ...shown, files: [], settled: mirror.seq }, asks: [], first: same ? "same" : "other" };
		}
		// Numbered anew: what goes now is the last thing the box did.
		const seq = mirror.seq + 1;
		const kept = { ...next, on: state.rev, seq, files: mirror.files.filter((file) => file.seq > showing.seq) };
		if (mirror.awaits) {
			const awaits = { seq, for: "send" as const };
			return { mirror: { ...kept, awaits }, asks: [{ kind: "send", seq, to, body }], first: "same" };
		}
		return { mirror: kept, asks: [{ kind: "write", seq, to, body }], first: "same" };
	}
	return followed(mirror, next, state);
}

/** The box once a state came that answers no showing's words: `next` is the
 * mirror with that state heard (`mirrorState`). */
function followed(mirror: QuickMirror, next: QuickMirror, state: QuickMessageState): QuickMirrorVerdict {
	if (mirror.host !== undefined && state.host !== mirror.host) return restarted(next, state);
	const shown = { ...next, awaits: null, on: state.rev, to: state.chosen, body: state.draft?.body ?? "" };
	// A file the main window answered for is in its draft, or was refused.
	const answered = state.applied.from === mirror.me ? state.applied.seq : 0;
	const files = mirror.files.filter((file) => file.seq > answered);
	// Words typed for the one just chosen, whose draft this state is the
	// first to tell.
	if (mirror.awaits?.for === "choice" && answered >= mirror.awaits.seq && mirror.body.trim() !== "") {
		const { to } = mirror;
		if (to === null || state.chosen !== to) return { mirror: { ...shown, files }, asks: [] };
		const body = quickWordsAfter(state.draft?.body ?? "", mirror.body);
		// Numbered now that they are told: the last thing the box did.
		const seq = mirror.seq + 1;
		return {
			mirror: { ...next, awaits: null, on: state.rev, seq, body, files },
			asks: [{ kind: "write", seq, to, body }],
		};
	}
	// The main window wrote none of an edit's words, another having changed
	// the draft since the state they were typed on. The box takes the draft
	// as it stands at once, not when the person next pauses: it loses what
	// was typed in that instant, and no more. What it told before this is
	// refused the same way, and is not waited for. Not while a choice or a
	// Send waits: its answer says what the box shows. Nor where the one the
	// words were for is no longer chosen: those typed since have nobody to
	// go to, which their own answer says.
	if (state.applied.refused && !mirror.awaits && state.chosen === mirror.to && answered > next.settled) {
		return { mirror: { ...shown, files, settled: mirror.seq }, asks: [] };
	}
	if (mirror.seq > next.settled && answered < mirror.seq) return { mirror: { ...next, files }, asks: [] };
	// A refusal shown from here on (a Send's) is done with. Every state says
	// it again until the main window hears the next edit, and none of them
	// takes the draft over what is typed meanwhile.
	const settled = state.applied.refused ? Math.max(next.settled, answered) : next.settled;
	// Words of this box that had nobody to be kept for, theirs gone: they are
	// only here, and stay shown with nobody to go to until the person picks
	// someone, whose own draft the box shows then.
	if (state.applied.from === mirror.me && state.applied.unwritten && state.chosen === null) {
		return { mirror: { ...next, files, awaits: null, to: null }, asks: [] };
	}
	return { mirror: { ...shown, files, settled }, asks: [] };
}

/** A main window that started again while the box was shown lost its draft
 * with it: the words the box shows are the only copy. They stay, and go to
 * the new one for the recipient shown while it is still listed; a Send it
 * never answered is not sent again by itself. Only a box with no words
 * takes the new one's. */
function restarted(next: QuickMirror, state: QuickMessageState): QuickMirrorVerdict {
	// Given to the new one on the state that showed it is new.
	const kept = { ...next, awaits: null, on: state.rev, files: [] };
	if (!next.body.trim()) return { mirror: { ...kept, to: state.chosen, body: state.draft?.body ?? "" }, asks: [] };
	const to = next.to;
	const listed = to !== null && state.recipients.some((each) => each.id === to && each.kind !== "opensInDure");
	// Words with nobody to go to: shown until the person picks someone.
	if (!listed) return { mirror: { ...kept, to: null }, asks: [] };
	const choose = next.seq + 1;
	const write = choose + 1;
	return {
		mirror: { ...kept, seq: write },
		asks: [
			{ kind: "choose", seq: choose, id: to },
			{ kind: "write", seq: write, to, body: next.body },
		],
	};
}

/** Whether the box waits for the main window to apply a choice or a Send,
 * or to say what the draft of one chosen before this showing holds: no Send
 * goes meanwhile. */
export function mirrorWaits(mirror: QuickMirror): boolean {
	return mirror.awaits !== null || mirror.unanswered?.unseen === true;
}

/** Whether the main window has not said yet what the draft of the one just
 * chosen holds: words typed meanwhile are told to nobody until it has. */
export function mirrorChoosing(mirror: QuickMirror): boolean {
	return mirror.awaits?.for === "choice";
}

/** Whether a Send of the box is on its way to the main window. */
export function mirrorAwaitsSend(mirror: QuickMirror): boolean {
	return mirror.awaits?.for === "send";
}

/** Whether the words shown are on their way: a Send the main window has not
 * applied yet, or the main window sending the draft the box shows. */
export function mirrorSending(mirror: QuickMirror, state: QuickMessageState | undefined): boolean {
	if (mirrorAwaitsSend(mirror)) return true;
	return mirror.to !== null && state?.chosen === mirror.to && state.draft?.sending === true;
}

/** The mirror after the person typed `body`: the edit's number to send.
 * Words for one just chosen are told to nobody yet, and are no edit the main
 * window could answer: they take no number until they go. */
export function mirrorWrite(mirror: QuickMirror, body: string): QuickMirror {
	if (mirrorChoosing(mirror)) return { ...mirror, body };
	return { ...mirror, seq: mirror.seq + 1, body };
}

/** The mirror as the person turns from the one just chosen before the main
 * window said what that one's draft holds (the box hides, or they choose
 * another), and the write that takes along the words typed for that one:
 * they go after whatever the draft holds (`after`), which takes nothing of
 * it away. The field is empty again, as after the choice, and shows next
 * that draft with them.
 *
 * A box shown again for that one holds the same kind of words, typed on an
 * empty field of a draft it has not seen. Hidden, it keeps them for its
 * next showing; where the person chooses another (`forAnother`), they go
 * the same way. */
export function mirrorLeaves(
	mirror: QuickMirror,
	forAnother = false,
): {
	mirror: QuickMirror;
	ask?: Extract<QuickMessageAsk, { kind: "write" }>;
} {
	const { to, body } = mirror;
	const unseen = forAnother && mirror.unanswered?.unseen === true;
	if (!(mirrorChoosing(mirror) || unseen) || to === null || !body.trim()) return { mirror };
	const seq = mirror.seq + 1;
	return {
		mirror: { ...mirror, seq, awaits: { seq, for: "choice" }, body: "" },
		ask: { kind: "write", seq, to, body, after: true },
	};
}

/** The mirror after the person chose `to`: its words and files come from
 * the main window. */
export function mirrorChoose(mirror: QuickMirror, to: string): QuickMirror {
	const seq = mirror.seq + 1;
	return { ...mirror, seq, awaits: { seq, for: "choice" }, to, body: "", files: [] };
}

/** The mirror after Send: the words wait for the main window's answer. */
export function mirrorSend(mirror: QuickMirror): QuickMirror {
	const seq = mirror.seq + 1;
	return { ...mirror, seq, awaits: { seq, for: "send" } };
}

/** The mirror after the person added `added`, shown at once: the attach's
 * number and the ids the box gives the files. */
export function mirrorAttach(
	mirror: QuickMirror,
	added: readonly Omit<QuickMirrorFile, "id" | "seq">[],
): { mirror: QuickMirror; seq: number; ids: string[] } {
	const seq = mirror.seq + 1;
	const files = added.map(({ fileName, mediaType, bytes }, at) => ({
		id: `${mirror.me}:${seq}:${at}`,
		fileName,
		mediaType,
		bytes,
		seq,
	}));
	return { mirror: { ...mirror, seq, files: [...mirror.files, ...files] }, seq, ids: files.map((file) => file.id) };
}

/** The mirror after the person took away the file `id`. */
export function mirrorDetach(mirror: QuickMirror, id: string): QuickMirror {
	return { ...mirror, files: mirror.files.filter((file) => file.id !== id) };
}

/** The files the box shows: the main window's, then those the box added
 * that it has not answered for yet. */
export function mirrorFiles<File extends { id: string }>(
	mirror: QuickMirror,
	files: readonly File[],
): (File | QuickMirrorFile)[] {
	const held = new Set(files.map((file) => file.id));
	return [...files, ...mirror.files.filter((file) => !held.has(file.id))];
}
