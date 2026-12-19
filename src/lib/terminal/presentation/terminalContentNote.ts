import { create } from "zustand";

/** Frames that leave out links or colors, because the screen has more of them
 * than a view may carry. The pane says so in one line, while it is so. */

/** A busy program changes its screen many times a second. The line waits until
 * one state has lasted, so it neither flashes nor comes back right after it
 * was closed. */
const SHOWN_AFTER_MS = 1_000;
const GONE_AFTER_MS = 3_000;

interface TerminalContentNote {
	readonly dismissed: boolean;
}

const useTerminalContentNotes = create<{
	readonly bySurface: ReadonlyMap<string, TerminalContentNote>;
}>(() => ({ bySurface: new Map() }));

/** The terminal a surface shows, and the change its frames ask for. */
interface ObservedTerminal {
	readonly terminalEpoch: string;
	change?: ReturnType<typeof setTimeout>;
}

const observed = new Map<string, ObservedTerminal>();

function setNote(surfaceId: string, note: TerminalContentNote | undefined) {
	useTerminalContentNotes.setState((state) => {
		const bySurface = new Map(state.bySurface);
		if (note) bySurface.set(surfaceId, note);
		else bySurface.delete(surfaceId);
		return { bySurface };
	});
}

const hasNote = (surfaceId: string) =>
	useTerminalContentNotes.getState().bySurface.has(surfaceId);

/** Called for every frame a pane receives. */
export function observeTerminalContent(
	surfaceId: string,
	terminalEpoch: string,
	reduced: boolean,
): void {
	let terminal = observed.get(surfaceId);
	if (terminal?.terminalEpoch !== terminalEpoch) {
		clearTimeout(terminal?.change);
		if (hasNote(surfaceId)) setNote(surfaceId, undefined);
		terminal = { terminalEpoch };
		observed.set(surfaceId, terminal);
	}
	if (hasNote(surfaceId) === reduced) {
		clearTimeout(terminal.change);
		terminal.change = undefined;
		return;
	}
	const current = terminal;
	current.change ??= setTimeout(
		() => {
			current.change = undefined;
			setNote(surfaceId, reduced ? { dismissed: false } : undefined);
		},
		reduced ? SHOWN_AFTER_MS : GONE_AFTER_MS,
	);
}

/** The terminal has ended, or its view is lost: no frame says any more how the
 * screen is shown. A line someone closed stays closed if the view comes back. */
export function endTerminalContent(surfaceId: string): void {
	const terminal = observed.get(surfaceId);
	if (!terminal) return;
	clearTimeout(terminal.change);
	terminal.change = undefined;
	const note = useTerminalContentNotes.getState().bySurface.get(surfaceId);
	if (note?.dismissed === false) setNote(surfaceId, undefined);
}

/** Closes the line until the state comes back. */
export function dismissTerminalContentNote(surfaceId: string): void {
	if (hasNote(surfaceId)) setNote(surfaceId, { dismissed: true });
}

export function useTerminalContentNote(surfaceId: string): boolean {
	return useTerminalContentNotes(
		({ bySurface }) => bySurface.get(surfaceId)?.dismissed === false,
	);
}
