// The new Work screen (#2651) is off in 0.2.x (#2863): this one value turns
// it on in an installed app, until 0.3.0 makes it the only Work screen and
// this file goes with the old one.
import { useSyncExternalStore } from "react";

const KEY = "dure-preview-work";

const listeners = new Set<() => void>();

function read(): boolean {
	try {
		return globalThis.localStorage?.getItem(KEY) === "on";
	} catch {
		return false;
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

/** Turns the new screen on or off in every window of this app; returns
 * whether it is on now. */
export function turnWorkPreview(): boolean {
	try {
		if (read()) globalThis.localStorage?.removeItem(KEY);
		else globalThis.localStorage?.setItem(KEY, "on");
	} catch {
		// Kept nowhere: it stays as it was.
	}
	told();
	return on;
}
