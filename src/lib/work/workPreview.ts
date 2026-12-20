// The new Work screen (#2651) is on from 0.3.0 (#2863). For one version this
// value is the way back to the old one, until 0.3.1 removes it and this file
// with it. "on", as 0.2.x kept it, stays on.
import { useSyncExternalStore } from "react";

const KEY = "dure-preview-work";

const listeners = new Set<() => void>();

const OFF = "off";

function read(): boolean {
	try {
		return globalThis.localStorage?.getItem(KEY) !== OFF;
	} catch {
		return true;
	}
}

let on = read();

function told() {
	on = read();
	for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
	if (listeners.size === 0) {
		globalThis.addEventListener?.("storage", onStorage);
		// Another window may have turned it while nobody here listened.
		on = read();
	}
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
		if (listeners.size === 0) globalThis.removeEventListener?.("storage", onStorage);
	};
}

/** Another window turned it. */
function onStorage(event: StorageEvent) {
	if (event.key === KEY || event.key === null) told();
}

/** Whether Work shows the new screen. */
export function workPreviewOn(): boolean {
	return on;
}

export function useWorkPreview(): boolean {
	return useSyncExternalStore(subscribe, workPreviewOn);
}

/** Turns the new screen off or on again in every window of this app;
 * returns whether it is on now. */
export function turnWorkPreview(): boolean {
	try {
		if (read()) globalThis.localStorage?.setItem(KEY, OFF);
		else globalThis.localStorage?.removeItem(KEY);
	} catch {
		// Kept nowhere: it stays as it was.
	}
	told();
	return on;
}
