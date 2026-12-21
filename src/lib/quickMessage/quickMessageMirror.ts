// The quick message box's words (#3098): typed here at once, kept by the
// main window. The box shows what the person types without waiting for the
// main window, and takes the main window's words only once it has applied
// every edit the box sent: an older echo never takes back what was typed
// since.
import type { QuickMessageState } from "@/lib/quickMessage/quickMessageProtocol";

export interface QuickMirror {
	/** This run of the box. */
	me: string;
	/** The box's last edit, counted from one; none sent yet is 0. */
	seq: number;
	/** The edit that chose the recipient shown, or sent: until the main
	 * window applied it, the words are not the recipient's. */
	awaits: number;
	/** The run of the main window last heard, and its last state's number. */
	host?: string;
	rev: number;
	/** The recipient shown, and the words. */
	to: string | null;
	body: string;
}

export function quickMirror(me: string): QuickMirror {
	return { me, seq: 0, awaits: 0, rev: 0, to: null, body: "" };
}

/** The main window applied the box's edits up to `seq`, or forgot them: a
 * main window that started again holds none of them. */
function caughtUp(mirror: QuickMirror, state: QuickMessageState, seq: number): boolean {
	if (seq === 0 || (mirror.host !== undefined && state.host !== mirror.host)) return true;
	return state.applied.from === mirror.me && state.applied.seq >= seq;
}

/** The mirror once `state` came: undefined when it is older than one
 * taken already. The words and the recipient follow the main window's only
 * when it applied the box's last edit; until then they stay as typed. */
export function mirrorState(mirror: QuickMirror, state: QuickMessageState): QuickMirror | undefined {
	if (state.host === mirror.host && state.rev <= mirror.rev) return undefined;
	const next = { ...mirror, host: state.host, rev: state.rev };
	if (!caughtUp(mirror, state, mirror.seq)) return next;
	return { ...next, awaits: 0, to: state.chosen, body: state.draft?.body ?? "" };
}

/** Whether the box waits for the main window to apply a choice or a Send:
 * the field takes no words meanwhile. */
export function mirrorWaits(mirror: QuickMirror): boolean {
	return mirror.awaits > 0;
}

/** The mirror after the person typed `body`: the edit's number to send. */
export function mirrorWrite(mirror: QuickMirror, body: string): QuickMirror {
	return { ...mirror, seq: mirror.seq + 1, body };
}

/** The mirror after the person chose `to`: its words come from the main
 * window. */
export function mirrorChoose(mirror: QuickMirror, to: string): QuickMirror {
	const seq = mirror.seq + 1;
	return { ...mirror, seq, awaits: seq, to, body: "" };
}

/** The mirror after Send: the words wait for the main window's answer. */
export function mirrorSend(mirror: QuickMirror): QuickMirror {
	const seq = mirror.seq + 1;
	return { ...mirror, seq, awaits: seq };
}
