import {
	installTerminalRecoveryFocusTracking,
	terminalRecoveryFocusTracker,
} from "@/lib/terminal/terminalRecoveryFocus";

export interface PaneContentFocusHandle {
	readonly group: { readonly element: HTMLElement };
	getWindow(): Window;
}

export interface PaneContentFocusRequest {
	readonly generation: symbol;
	readonly focusRevision: number;
	readonly requestedAt: number;
	/** The caret to put back, for focus the pane's input had and lost to a
	 * cover; otherwise it goes to the end. */
	readonly selection?: readonly [start: number, end: number];
}

const requests = new WeakMap<object, PaneContentFocusRequest>();
const retries = new WeakMap<object, Set<() => void>>();

/** Retains one exact content-focus capability across a late React mount. */
export function beginPaneContentFocus(
	handle: PaneContentFocusHandle,
	selection?: readonly [start: number, end: number],
): PaneContentFocusRequest {
	installTerminalRecoveryFocusTracking(handle.getWindow().document);
	const request = {
		generation: Symbol("pane-content-focus"),
		focusRevision: terminalRecoveryFocusTracker.snapshot(),
		requestedAt: performance.now(),
		...(selection ? { selection } : {}),
	};
	requests.set(handle, request);
	return request;
}

/** Calls `attempt` when the pane's content may take a retained request that
 * it couldn't before; returns the unsubscribe. */
export function onPaneContentFocusRetry(
	handle: PaneContentFocusHandle,
	attempt: () => void,
): () => void {
	const attempts = retries.get(handle) ?? new Set();
	retries.set(handle, attempts);
	attempts.add(attempt);
	return () => {
		attempts.delete(attempt);
	};
}

/** The pane's content can take focus again, as when a cover over it goes:
 * its input tries the retained request now, not at its next render. */
export function retryPaneContentFocus(handle: PaneContentFocusHandle): void {
	for (const attempt of [...(retries.get(handle) ?? [])]) attempt();
}

export function currentPaneContentFocus(
	handle: PaneContentFocusHandle,
): PaneContentFocusRequest | undefined {
	return requests.get(handle);
}

/**
 * Dockview may focus its exact group element when the pane component has not
 * mounted yet. Advance only across that expected focus event; an outside input
 * remains a newer owner and invalidates the request.
 */
export function settlePaneContentFocus(
	handle: PaneContentFocusHandle,
	expected: PaneContentFocusRequest,
): void {
	if (requests.get(handle) !== expected) return;
	const ownerDocument = handle.getWindow().document;
	if (ownerDocument.activeElement !== handle.group.element) return;
	requests.set(handle, {
		...expected,
		focusRevision: terminalRecoveryFocusTracker.snapshot(),
	});
}

export function consumePaneContentFocus(
	handle: PaneContentFocusHandle,
	expected: PaneContentFocusRequest,
): boolean {
	if (requests.get(handle) !== expected) return false;
	requests.delete(handle);
	return true;
}

export function cancelPaneContentFocus(
	handle: PaneContentFocusHandle,
	expected?: PaneContentFocusRequest,
): void {
	if (expected !== undefined && requests.get(handle) !== expected) return;
	requests.delete(handle);
}
