// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { mainWindowMirrorBus } from "@/test/mainWindowMirrorBus";
import {
	createMainWindowMirror,
	MAIN_WINDOW_MIRROR_COALESCE_MS,
	MAIN_WINDOW_MIRROR_REPEAT_MS,
	withdrawMainWindowFacts,
} from "./mainWindowMirror";

/** One number the main window knows; 0 vouches for nothing. */
function numberFact() {
	let value = 0;
	let held: number | undefined;
	const listeners = new Set<() => void>();
	const mirror = createMainWindowMirror<number>({
		event: "dure://test/number",
		read: () => value,
		subscribe: (onChange) => {
			listeners.add(onChange);
			return () => void listeners.delete(onChange);
		},
		same: Object.is,
		vouches: (fact) => fact > 0,
		withdrawn: () => 0,
		parse: (payload) => (typeof payload === "number" ? payload : undefined),
		hold: () => ({
			apply: (fact) => {
				held = fact;
			},
			releaseAll: () => {
				held = undefined;
			},
		}),
	});
	return {
		mirror,
		listeners,
		held: () => held,
		set(next: number) {
			value = next;
			for (const listener of listeners) listener();
		},
	};
}

const caughtUp = async () => {};
const coalesced = () =>
	vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_COALESCE_MS);

beforeEach(() => {
	vi.useFakeTimers();
});
afterEach(() => {
	vi.useRealTimers();
});

it("tells the other windows again what did not reach them", async () => {
	const bus = mainWindowMirrorBus<number>();
	const fact = numberFact();
	const stop = fact.mirror.publish(bus.transport);
	const stopFollowing = fact.mirror.follow(caughtUp, bus.transport);
	fact.set(1);
	await coalesced();
	expect(fact.held()).toBe(1);

	const emit = vi.spyOn(bus.transport, "emitFact");
	emit.mockRejectedValueOnce(new Error("window closing"));
	fact.set(0);
	await coalesced();
	expect(fact.held()).toBe(1);
	// The fact ended, so only the failed publication is left to repeat.
	await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_REPEAT_MS + 400);
	expect(fact.held()).toBe(0);
	const reached = emit.mock.calls.length;
	await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_REPEAT_MS * 3);
	expect(emit).toHaveBeenCalledTimes(reached);
	stopFollowing();
	stop();
});

it("leaves nothing behind on either side once it stops", async () => {
	const bus = mainWindowMirrorBus<number>();
	const fact = numberFact();
	const stop = fact.mirror.publish(bus.transport);
	const stopFollowing = fact.mirror.follow(caughtUp, bus.transport);
	fact.set(1);
	await coalesced();

	stopFollowing();
	expect(fact.held()).toBeUndefined();
	stop();
	await vi.advanceTimersByTimeAsync(0);
	const published = bus.published.length;
	expect(bus.published[published - 1]).toBe(0);
	fact.set(2);
	await withdrawMainWindowFacts();
	window.dispatchEvent(new Event("pagehide"));
	await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_REPEAT_MS * 2);
	expect(bus.published).toHaveLength(published);
	for (const listeners of [
		bus.factListeners,
		bus.requestListeners,
		bus.destroyedListeners,
		fact.listeners,
	]) {
		expect(listeners.size).toBe(0);
	}
});

it("ends a listener that registers after its window stopped", async () => {
	const bus = mainWindowMirrorBus<number>();
	const fact = numberFact();
	fact.mirror.follow(caughtUp, bus.transport)();
	fact.mirror.publish(bus.transport)();
	await vi.advanceTimersByTimeAsync(0);
	expect(bus.factListeners.size).toBe(0);
	expect(bus.requestListeners.size).toBe(0);
	expect(bus.destroyedListeners.size).toBe(0);
});
