export interface RevealableSecondaryWindow {
	show(): Promise<void>;
	unminimize(): Promise<void>;
	setFocus(): Promise<void>;
}

export interface CreatedSecondaryWindow extends RevealableSecondaryWindow {
	once<T>(
		event: string,
		handler: (event: { payload: T }) => void,
	): Promise<() => void>;
}

export const SECONDARY_WINDOW_EVENT_TIMEOUT_MS = 1_000;
export const SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS = 1_000;
export const SECONDARY_WINDOW_REVEAL_TIMEOUT_MS = 1_500;
export const SECONDARY_WINDOW_CLOSE_TIMEOUT_MS = 1_500;
/** How long an opening waits for its window in all: to look for it, for its
 *  creation and to show it (`secondaryWindowOpening`). One limit for the
 *  three: on a busy machine an answer can take seconds, and with a short
 *  limit for each, an opening that was only slow failed (#3635). The limits
 *  above are what a step gets when it is asked outside an opening, such as
 *  the last steps of a window that closes. */
export const SECONDARY_WINDOW_OPEN_TIMEOUT_MS = 10_000;

export class SecondaryWindowOperationTimeout extends Error {
	constructor(operation: string) {
		super(`${operation} timed out`);
		this.name = "SecondaryWindowOperationTimeout";
	}
}

export function withSecondaryWindowTimeout<T>(
	operation: string,
	promise: Promise<T>,
	timeoutMs: number,
): Promise<T> {
	return new Promise<T>((resolve, reject) => {
		const timer = setTimeout(
			() => reject(new SecondaryWindowOperationTimeout(operation)),
			timeoutMs,
		);
		void promise.then(
			(value) => {
				clearTimeout(timer);
				resolve(value);
			},
			(error) => {
				clearTimeout(timer);
				reject(error);
			},
		);
	});
}

/** Bounds a stable-label lookup before callers decide whether to create. */
export function lookupSecondaryWindow<T>(
	find: () => Promise<T | null>,
	timeoutMs = SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS,
): Promise<T | null> {
	return withSecondaryWindowTimeout(
		"secondary window lookup",
		find(),
		timeoutMs,
	);
}

/** Looks for a window by its stable label until it is there, the time is up,
 *  or `over` says the answer is no longer wanted. */
export async function pollForWindow<T>(
	find: () => Promise<T | null>,
	timeoutMs: number,
	everyMs = 50,
	over: () => boolean = () => false,
): Promise<T | null> {
	const deadline = Date.now() + timeoutMs;
	while (!over() && Date.now() < deadline) {
		const remainingMs = Math.max(1, deadline - Date.now());
		const found = await lookupSecondaryWindow(find, remainingMs);
		if (found) return found;
		const delayMs = Math.min(everyMs, Math.max(0, deadline - Date.now()));
		if (delayMs > 0) {
			await new Promise((resolve) => setTimeout(resolve, delayMs));
		}
	}
	return null;
}

/** Waits for creation, then recovers a missed Tauri event by stable label.
 *  Within `timeoutMs` in all: once the event has been waited for, the window
 *  is looked for by its label for the rest of that time, and an event that
 *  still arrives ends the wait at once. */
export async function waitForSecondaryWindowCreation<T extends CreatedSecondaryWindow>(
	window: T,
	find: () => Promise<T | null>,
	timeoutMs = SECONDARY_WINDOW_EVENT_TIMEOUT_MS +
		SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS,
): Promise<T> {
	const deadline = Date.now() + timeoutMs;
	let over = false;
	let settle: (() => void) | undefined;
	let fail: ((error: unknown) => void) | undefined;
	const created = new Promise<void>((resolve, reject) => {
		settle = resolve;
		fail = reject;
	});
	const createdUnlisten = window.once("tauri://created", () => settle?.());
	const errorUnlisten = window.once<unknown>("tauri://error", (event) =>
		fail?.(event.payload),
	);
	try {
		await withSecondaryWindowTimeout(
			"secondary window creation",
			created,
			Math.min(SECONDARY_WINDOW_EVENT_TIMEOUT_MS, timeoutMs),
		);
		return window;
	} catch (error) {
		if (!(error instanceof SecondaryWindowOperationTimeout)) throw error;
		const recovered = await Promise.race([
			pollForWindow(find, Math.max(1, deadline - Date.now()), 200, () => over),
			created.then(
				() => window,
				// A creation also fails when a window with its label is there
				// already: then that window is the answer.
				async (failure) => {
					const there = await find().catch(() => null);
					if (there) return there;
					throw failure;
				},
			),
		]);
		if (recovered) return recovered;
		throw error;
	} finally {
		over = true;
		void createdUnlisten.then((unlisten) => unlisten()).catch(() => {});
		void errorUnlisten.then((unlisten) => unlisten()).catch(() => {});
	}
}

/** Reveals a helper window without letting a lost native callback block retries. */
export async function revealSecondaryWindow(
	window: RevealableSecondaryWindow,
	timeoutMs = SECONDARY_WINDOW_REVEAL_TIMEOUT_MS,
): Promise<void> {
	let active = true;
	const reveal = (async () => {
		await window.show();
		if (!active) return;
		await window.unminimize();
		if (!active) return;
		await window.setFocus();
	})();
	try {
		await withSecondaryWindowTimeout(
			"secondary window reveal",
			reveal,
			timeoutMs,
		);
	} finally {
		active = false;
	}
}

/** The steps of one opening. Each waits no longer than what is left of the
 *  opening's one limit. */
export function secondaryWindowOpening() {
	const deadline = Date.now() + SECONDARY_WINDOW_OPEN_TIMEOUT_MS;
	const left = () => Math.max(1, deadline - Date.now());
	return {
		lookup: <T>(find: () => Promise<T | null>) =>
			lookupSecondaryWindow(find, left()),
		creation: <T extends CreatedSecondaryWindow>(
			window: T,
			find: () => Promise<T | null>,
		) => waitForSecondaryWindowCreation(window, find, left()),
		reveal: (window: RevealableSecondaryWindow) =>
			revealSecondaryWindow(window, left()),
	};
}
