import { useCallback, useEffect, useRef, useState } from "react";
import {
	mirrorAttach,
	mirrorChoose,
	mirrorDetach,
	mirrorSend,
	mirrorSending,
	mirrorShown,
	mirrorState,
	mirrorWrite,
	type QuickMirror,
	quickMirror,
} from "@/lib/quickMessage/quickMessageMirror";
import type { QuickFileAdded, QuickMessageAsk, QuickMessageState } from "@/lib/quickMessage/quickMessageProtocol";

/** How long typing gathers before its words go to the main window. */
const WRITE_MS = 100;

/** What the box shows and does: its words, as typed, and the main window's
 * state, as taken. It lives above what a language change draws again, so
 * neither words, files nor the count of edits start over. */
export interface QuickMessageSession {
	/** This run of the box. */
	me: string;
	mirror: QuickMirror;
	/** The main window's last state taken; none until it answered. */
	state: QuickMessageState | undefined;
	/** The mirror now, between renders. */
	latest(): QuickMirror;
	/** The box is shown again: what it holds is what the last showing left,
	 * and takes no words until the main window answers. */
	shown(): void;
	/** Takes a state the main window sent, unless it is older than one taken. */
	receive(state: QuickMessageState): void;
	/** Whether the words shown are on their way, between renders. */
	sending(): boolean;
	write(body: string): void;
	/** Sends what was typed and not sent yet. */
	flush(): void;
	choose(id: string): void;
	send(): void;
	attach(files: readonly Omit<QuickFileAdded, "id">[]): void;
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

	const receive = useCallback(
		(next: QuickMessageState) => {
			// One verdict for the whole state: none of an older one is shown.
			const verdict = mirrorState(latest.current, next);
			if (!verdict) return;
			update(verdict.mirror);
			taken.current = next;
			setState(next);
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
		shown: () => update(mirrorShown(latest.current)),
		receive,
		sending: () => mirrorSending(latest.current, taken.current),
		write: (body) => {
			update(mirrorWrite(latest.current, body));
			clearTimeout(pending.current);
			pending.current = setTimeout(flush, WRITE_MS);
		},
		flush,
		choose: (id) => {
			flush();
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
			port.current.tell({ kind: "send", seq: next.seq, to, body });
		},
		attach: (files) => {
			const { to } = latest.current;
			if (to === null || files.length === 0) return;
			flush();
			const { mirror: next, seq, ids } = mirrorAttach(latest.current, files);
			update(next);
			port.current.tell({
				kind: "attach",
				seq,
				to,
				files: files.map((file, at) => ({ ...file, id: ids[at] ?? `${me}:${seq}:${at}` })),
			});
		},
		detach: (id) => {
			const { to } = latest.current;
			if (to === null) return;
			update(mirrorDetach(latest.current, id));
			port.current.tell({ kind: "detach", to, id });
		},
		tell: (ask) => {
			flush();
			port.current.tell(ask);
		},
		hide: () => {
			flush();
			port.current.hide();
		},
	};
}
