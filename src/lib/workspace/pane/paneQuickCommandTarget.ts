import { type QuickCommand, QuickCommandInputError } from "./quickCommands";

export type PaneQuickCommandTarget = (
	command: QuickCommand,
	/** `keepFocus` leaves the keyboard where the person has it by now. */
	options?: { readonly keepFocus?: boolean },
) => Promise<void>;
const targets = new Map<string, PaneQuickCommandTarget>();
const awaited = new Map<string, Set<() => void>>();

/** Window-local routing shared by pane header and content menus. The mounted
 * input surface retains all attachment/epoch and input-capability authority. */
export function registerPaneQuickCommandTarget(
	surfaceId: string,
	target: PaneQuickCommandTarget,
) {
	if (targets.has(surfaceId))
		throw new Error(`Duplicate pane input surface: ${surfaceId}`);
	targets.set(surfaceId, target);
	for (const arrived of awaited.get(surfaceId) ?? []) arrived();
	return () => {
		if (targets.get(surfaceId) === target) targets.delete(surfaceId);
	};
}

/** A menu captures its destination when opened; never re-resolve after selection. */
export function capturePaneQuickCommandTarget(
	surfaceId: string,
): PaneQuickCommandTarget | undefined {
	const target = targets.get(surfaceId);
	if (!target) return undefined;
	return (command, options) => {
		if (targets.get(surfaceId) !== target)
			return Promise.reject(
				new QuickCommandInputError("workspace.quickCommands.unavailable"),
			);
		return options ? target(command, options) : target(command);
	};
}

/** The destination of a pane that was just opened, once its terminal takes
 * input. Undefined if it does not in time, or if `cancelled` fires first. */
export function waitForPaneQuickCommandTarget(
	surfaceId: string,
	cancelled?: AbortSignal,
	timeoutMs = 10_000,
): Promise<PaneQuickCommandTarget | undefined> {
	const ready = capturePaneQuickCommandTarget(surfaceId);
	if (ready) return Promise.resolve(ready);
	return new Promise((resolve) => {
		const waiting = awaited.get(surfaceId) ?? new Set();
		awaited.set(surfaceId, waiting);
		const settle = () => {
			clearTimeout(timer);
			cancelled?.removeEventListener("abort", settle);
			waiting.delete(settle);
			if (waiting.size === 0) awaited.delete(surfaceId);
			resolve(capturePaneQuickCommandTarget(surfaceId));
		};
		const timer = setTimeout(settle, timeoutMs);
		waiting.add(settle);
		cancelled?.addEventListener("abort", settle);
	});
}
