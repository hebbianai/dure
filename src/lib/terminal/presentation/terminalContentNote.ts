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

const changes = new Map<string, ReturnType<typeof setTimeout>>();

function setNote(surfaceId: string, note: TerminalContentNote | undefined) {
	useTerminalContentNotes.setState((state) => {
		const bySurface = new Map(state.bySurface);
		if (note) bySurface.set(surfaceId, note);
		else bySurface.delete(surfaceId);
		return { bySurface };
	});
}

/** Called for every frame a pane receives. */
export function observeTerminalContent(
	surfaceId: string,
	reduced: boolean,
): void {
	const noted = useTerminalContentNotes.getState().bySurface.has(surfaceId);
	const change = changes.get(surfaceId);
	if (noted === reduced) {
		if (change === undefined) return;
		clearTimeout(change);
		changes.delete(surfaceId);
		return;
	}
	if (change !== undefined) return;
	changes.set(
		surfaceId,
		setTimeout(
			() => {
				changes.delete(surfaceId);
				setNote(surfaceId, reduced ? { dismissed: false } : undefined);
			},
			reduced ? SHOWN_AFTER_MS : GONE_AFTER_MS,
		),
	);
}

/** Closes the line until the state comes back. */
export function dismissTerminalContentNote(surfaceId: string): void {
	if (useTerminalContentNotes.getState().bySurface.has(surfaceId)) {
		setNote(surfaceId, { dismissed: true });
	}
}

export function useTerminalContentNote(surfaceId: string): boolean {
	return useTerminalContentNotes(
		({ bySurface }) => bySurface.get(surfaceId)?.dismissed === false,
	);
}
