// The quick message box's words (#3098): typed here at once, kept by the
// main window. The box shows what the person types without waiting for the
// main window, and takes the main window's words only once it has applied
// every edit the box sent: an older echo never takes back what was typed
// since.
import type { QuickMessageAsk, QuickMessageState, QuickStateRef } from "@/lib/quickMessage/quickMessageProtocol";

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

export interface QuickMirror {
	/** This run of the box. */
	me: string;
	/** The box's last edit, counted from one; none sent yet is 0. */
	seq: number;
	/** The choice or the Send the main window has not applied yet, or the
	 * showing it has not answered: until it has, the words shown are not the
	 * recipient's, are on their way, or are what an earlier showing left. */
	awaits: { seq: number; for: "choice" | "send" | "showing" } | null;
	/** The run of the main window last heard, and its last state's number. */
	host?: string;
	rev: number;
	/** The state the words shown were taken from: what the person does is
	 * done on it. Not a later one only heard while they typed. */
	on: number;
	/** The recipient shown, and the words. */
	to: string | null;
	body: string;
	files: QuickMirrorFile[];
}

/** What the box takes of a state: its mirror, and what it tells the main
 * window again. */
export interface QuickMirrorVerdict {
	mirror: QuickMirror;
	asks: QuickMessageAsk[];
}

export function quickMirror(me: string): QuickMirror {
	return { me, seq: 0, awaits: null, rev: 0, on: 0, to: null, body: "", files: [] };
}

/** The mirror once the box is shown again: what it holds is what the last
 * showing left, and the main window's draft may have changed since. None of
 * it is the person's to change or send until the main window answers this
 * showing (`mirrorState`). */
export function mirrorShown(mirror: QuickMirror): QuickMirror {
	return { ...mirror, awaits: { seq: mirror.seq, for: "showing" } };
}

/** Whether the box still shows what an earlier showing left. */
export function mirrorStale(mirror: QuickMirror): boolean {
	return mirror.awaits?.for === "showing";
}

/** The state the box's words were taken from, as it tells the main window
 * with what the person does. */
export function mirrorOn(mirror: QuickMirror): QuickStateRef {
	return { host: mirror.host ?? "", rev: mirror.on };
}

/** The box once `state` came, or undefined when the state is no newer than
 * one taken from the same main window: then none of it is shown. The first
 * state of a showing is shown as it is: nothing an earlier showing left is
 * kept, written or sent again. After it the words and the recipient follow
 * the main window's only once it applied the box's last edit; until then
 * they stay as typed. After that the box shows the draft as the main window
 * holds it, also where that draft took none of the box's last words (a send
 * of it on its way, a draft between windows): words typed before the box
 * saw that are dropped, so nothing typed over an older draft is written
 * later over what it became. Only words whose recipient is gone stay, with
 * nobody chosen. */
export function mirrorState(mirror: QuickMirror, state: QuickMessageState): QuickMirrorVerdict | undefined {
	if (state.host === mirror.host && state.rev <= mirror.rev) return undefined;
	const next = { ...mirror, host: state.host, rev: state.rev };
	const shown = { ...next, awaits: null, on: state.rev, to: state.chosen, body: state.draft?.body ?? "" };
	if (mirrorStale(mirror)) return { mirror: { ...shown, files: [] }, asks: [] };
	if (mirror.host !== undefined && state.host !== mirror.host) return restarted(next, state);
	// A file the main window answered for is in its draft, or was refused.
	const answered = state.applied.from === mirror.me ? state.applied.seq : 0;
	const files = mirror.files.filter((file) => file.seq > answered);
	if (mirror.seq > 0 && answered < mirror.seq) return { mirror: { ...next, files }, asks: [] };
	// Words of this box that had nobody to be kept for, theirs gone: they are
	// only here, and stay shown with nobody to go to until the person picks
	// someone, whose own draft the box shows then.
	if (state.applied.from === mirror.me && state.applied.unwritten && state.chosen === null) {
		return { mirror: { ...next, files, awaits: null, to: null }, asks: [] };
	}
	return { mirror: { ...shown, files }, asks: [] };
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

/** Whether the box waits for the main window to apply a choice or a Send:
 * the field takes no words meanwhile. */
export function mirrorWaits(mirror: QuickMirror): boolean {
	return mirror.awaits !== null;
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

/** The mirror after the person typed `body`: the edit's number to send. */
export function mirrorWrite(mirror: QuickMirror, body: string): QuickMirror {
	return { ...mirror, seq: mirror.seq + 1, body };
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
