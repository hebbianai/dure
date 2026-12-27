import { useCallback, useEffect, useRef, useState } from "react";
import {
	mirrorAttach,
	mirrorChoose,
	mirrorChoosing,
	mirrorDetach,
	mirrorLeaves,
	mirrorSend,
	mirrorSending,
	mirrorShown,
	mirrorState,
	mirrorUnanswered,
	mirrorWrite,
	type QuickMirror,
	quickMirror,
} from "@/lib/quickMessage/quickMessageMirror";
import type { QuickFileAdded, QuickMessageAsk, QuickMessageState } from "@/lib/quickMessage/quickMessageProtocol";

/** How long typing gathers before its words go to the main window, counted
 * from the first key that has not gone: a person who types without a pause
 * is followed all the same, this far behind at most. */
const WRITE_MS = 100;

/** What the box shows and does: its words, as typed, and the main window's
 * state, as taken. It lives above what a language change draws again, so
 * neither words, files nor the count of edits start over.
 *
 * While the main window has not answered a showing, what the person does
 * to the draft is kept here and told to nobody: the words and a Send in the
 * mirror, files and what was taken away in a list. Its answer says whether
 * they go (`mirrorState`). Words typed for one just chosen wait the same
 * way for the answer to the choice, which says what that one's draft holds;
 * where the person turns from that one first, they go after whatever it
 * holds (`leave`). */
export interface QuickMessageSession {
	/** This run of the box. */
	me: string;
	mirror: QuickMirror;
	/** The main window's last state taken; none until it answered. */
	state: QuickMessageState | undefined;
	/** The mirror now, between renders. */
	latest(): QuickMirror;
	/** The box comes up for its showing `opening`: it takes keys at once, on
	 * what the last showing left. */
	shown(opening: number): void;
	/** Takes a state the main window sent, unless it is older than one taken. */
	receive(state: QuickMessageState): void;
	/** Whether the words shown are on their way, between renders. */
	sending(): boolean;
	write(body: string): void;
	/** Sends what was typed and not sent yet, as the person turns from the
	 * one shown: the box hides, or they choose another. */
	leave(): void;
	choose(id: string): void;
	send(): void;
	/** The ids the box gave the files, in their order; none where it took
	 * none. */
	attach(files: readonly Omit<QuickFileAdded, "id">[]): string[];
	detach(id: string): void;
	tell(ask: QuickMessageAsk): void;
	hide(): void;
}

export function useQuickMessageMirror({
	me,
	tell,
	hide,
}: {
	me: string;
	tell(ask: QuickMessageAsk): void;
	/** Hides the box; what was typed went first. */
	hide(): void;
}): QuickMessageSession {
	const [mirror, setMirror] = useState(() => quickMirror(me));
	const [state, setState] = useState<QuickMessageState>();
	const latest = useRef(mirror);
	const taken = useRef<QuickMessageState>(undefined);
	const port = useRef({ tell, hide });
	port.current = { tell, hide };
	const update = useCallback((next: QuickMirror) => {
		latest.current = next;
		setMirror(next);
	}, []);

	const pending = useRef<ReturnType<typeof setTimeout>>(undefined);
	const settle = () => {
		clearTimeout(pending.current);
		pending.current = undefined;
	};
	const flush = useCallback(() => {
		if (pending.current === undefined) return;
		settle();
		const { seq, to, body } = latest.current;
		if (to !== null) port.current.tell({ kind: "write", seq, to, body });
	}, []);
	useEffect(() => flush, [flush]);
	const leave = useCallback(
		(forAnother = false) => {
			flush();
			// Typed for one just chosen, whose draft the main window has not told.
			const left = mirrorLeaves(latest.current, forAnother);
			if (!left.ask) return;
			update(left.mirror);
			port.current.tell(left.ask);
		},
		[flush, update],
	);
	/** Files added or taken away, a reply or a notice closed, before the
	 * main window answered the showing: in order, to go once it has. */
	const held = useRef<QuickMessageAsk[]>([]);
	/** Tells the main window what changes the draft, or keeps it while the
	 * showing is unanswered. */
	const change = (ask: QuickMessageAsk) => {
		if (mirrorUnanswered(latest.current)) held.current.push(ask);
		else port.current.tell(ask);
	};

	const receive = useCallback(
		(next: QuickMessageState) => {
			// One verdict for the whole state: none of an older one is shown.
			const verdict = mirrorState(latest.current, next);
			if (!verdict) return;
			update(verdict.mirror);
			taken.current = next;
			setState(next);
			// The answer to a showing: what was kept goes, in order and before
			// the words, where the draft is what the box showed; else none does.
			const kept = held.current;
			held.current = [];
			if (verdict.first === "same") for (const ask of kept) port.current.tell(ask);
			// What it tells again carries the words: none wait to go after it.
			if (verdict.asks.length > 0) settle();
			for (const ask of verdict.asks) port.current.tell(ask);
		},
		[update],
	);

	return {
		me,
		mirror,
		state,
		latest: () => latest.current,
		shown: (opening) => {
			// Words typed in a showing that was answered go first, as its own,
			// also where the page never saw the box hide. Nothing kept in one
			// that was not goes in this one by itself.
			leave();
			held.current = [];
			const next = mirrorShown(latest.current, taken.current, opening);
			update(next.mirror);
			taken.current = next.state;
			setState(next.state);
		},
		receive,
		sending: () => mirrorSending(latest.current, taken.current),
		write: (body) => {
			update(mirrorWrite(latest.current, body));
			// Unanswered, the words wait in the mirror for the showing's answer,
			// or for the answer to a choice.
			if (mirrorUnanswered(latest.current) || mirrorChoosing(latest.current)) return;
			// One timer for the words that have not gone, never started over
			// by the next key: what goes is what the field holds then.
			pending.current ??= setTimeout(flush, WRITE_MS);
		},
		leave: () => leave(),
		choose: (id) => {
			leave(true);
			// What was kept was for the one shown before.
			held.current = [];
			const next = mirrorChoose(latest.current, id);
			update(next);
			port.current.tell({ kind: "choose", seq: next.seq, id });
		},
		send: () => {
			const { to, body } = latest.current;
			if (to === null) return;
			// The Send carries the words: what was typed goes with it.
			settle();
			const next = mirrorSend(latest.current);
			update(next);
			// Unanswered, the Send waits in the mirror too.
			if (!mirrorUnanswered(next)) port.current.tell({ kind: "send", seq: next.seq, to, body });
		},
		attach: (files) => {
			const { to } = latest.current;
			if (to === null || files.length === 0) return [];
			flush();
			const { mirror: next, seq, ids } = mirrorAttach(latest.current, files);
			update(next);
			change({
				kind: "attach",
				seq,
				to,
				files: files.map((file, at) => ({ ...file, id: ids[at] ?? `${me}:${seq}:${at}` })),
			});
			return ids;
		},
		detach: (id) => {
			const { to } = latest.current;
			if (to === null) return;
			update(mirrorDetach(latest.current, id));
			change({ kind: "detach", to, id });
		},
		tell: (ask) => {
			if (ask.kind === "unquote" || ask.kind === "dismiss") {
				flush();
				change(ask);
				return;
			}
			// Dure comes forward for it, and the box hides.
			leave();
			port.current.tell(ask);
		},
		hide: () => {
			leave();
			port.current.hide();
		},
	};
}
