import { describe, expect, it, vi } from "vitest";
import { whenFirstShown } from "./foregroundStart";

function fakePage(initial: DocumentVisibilityState) {
	let visibilityState = initial;
	const listeners = new Set<() => void>();
	return {
		get visibilityState() {
			return visibilityState;
		},
		addEventListener(type: string, listener: EventListenerOrEventListenerObject) {
			if (type === "visibilitychange" && typeof listener === "function") {
				listeners.add(listener as () => void);
			}
		},
		removeEventListener(type: string, listener: EventListenerOrEventListenerObject) {
			if (type === "visibilitychange" && typeof listener === "function") {
				listeners.delete(listener as () => void);
			}
		},
		show(next: DocumentVisibilityState) {
			visibilityState = next;
			for (const listener of [...listeners]) listener();
		},
		listenerCount: () => listeners.size,
	};
}

describe("whenFirstShown", () => {
	it("runs immediately when already visible", () => {
		const page = fakePage("visible");
		const start = vi.fn();
		const stop = whenFirstShown(start, page);
		expect(start).toHaveBeenCalledTimes(1);
		expect(page.listenerCount()).toBe(0);
		stop();
	});

	it("waits while hidden, runs once when visible, and cleans up on dispose", () => {
		const page = fakePage("hidden");
		const start = vi.fn();
		const stop = whenFirstShown(start, page);
		expect(start).not.toHaveBeenCalled();
		expect(page.listenerCount()).toBe(1);

		// Spurious hidden visibilitychange does not start it.
		page.show("hidden");
		expect(start).not.toHaveBeenCalled();

		// First visible transition runs it once and removes the listener.
		page.show("visible");
		expect(start).toHaveBeenCalledTimes(1);
		expect(page.listenerCount()).toBe(0);

		page.show("hidden");
		page.show("visible");
		expect(start).toHaveBeenCalledTimes(1);
		stop();
	});

	it("cancels before ever becoming visible when disposed", () => {
		const page = fakePage("hidden");
		const start = vi.fn();
		const stop = whenFirstShown(start, page);
		stop();
		expect(page.listenerCount()).toBe(0);
		page.show("visible");
		expect(start).not.toHaveBeenCalled();
	});
});
