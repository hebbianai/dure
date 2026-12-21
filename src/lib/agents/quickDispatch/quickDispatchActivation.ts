// Existing New entrypoints request the one Work composer. The event carries
// only an optional draft; useWorkNewStore owns its window presentation.

const ACTIVATION_EVENT = "dure:quick-dispatch-activate";

export interface QuickDispatchPrefill {
	projectId: string;
	promptText: string;
	typedName: string;
}

/** Ask the launcher to open the compose surface — what ⌘N does. */
export function requestQuickDispatch(prefill?: QuickDispatchPrefill): void {
	window.dispatchEvent(
		new CustomEvent<QuickDispatchPrefill | undefined>(ACTIVATION_EVENT, {
			detail: prefill,
		}),
	);
}

export function onQuickDispatchRequest(
	callback: (prefill?: QuickDispatchPrefill) => void,
): () => void {
	const handler = (event: Event) =>
		callback((event as CustomEvent<QuickDispatchPrefill | undefined>).detail);
	window.addEventListener(ACTIVATION_EVENT, handler);
	return () => window.removeEventListener(ACTIVATION_EVENT, handler);
}
