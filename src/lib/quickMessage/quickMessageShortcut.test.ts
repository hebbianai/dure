import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { QuickMessageShortcutState } from "@/lib/ipc/quickMessage";
import {
	chooseQuickMessageShortcut,
	followHeldQuickMessageShortcut,
	followQuickMessageShortcutState,
	heldQuickMessageShortcut,
	installQuickMessageShortcut,
	savedShortcutAnswer,
	useQuickMessageShortcutState,
} from "@/lib/quickMessage/quickMessageShortcut";
import { useStore } from "@/store";

const K = "Control+Alt+KeyK";
const J = "Control+Alt+KeyJ";
const native = (state: QuickMessageShortcutState | null) =>
	useQuickMessageShortcutState.setState({ native: state, followed: true });

/** Lets what is under way finish. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

/** A native side whose asks settle when the test says, each announcing what
 * it then holds, as the native side does after each ask. `late`: its answer
 * reaches the window before the announcement does. */
function nativeAsks({ late = false } = {}) {
	const calls: (string | null)[] = [];
	const pending = new Map<number, () => void>();
	let inFlight = 0;
	let most = 0;
	const set = vi.fn((accelerator: string | null) => {
		const at = calls.push(accelerator) - 1;
		inFlight += 1;
		most = Math.max(most, inFlight);
		return new Promise<void>((resolve) => {
			const announce = () => native({ accelerator, answer: accelerator === null ? "off" : "registered" });
			pending.set(at, () => {
				inFlight -= 1;
				if (!late) announce();
				resolve();
				if (late) setTimeout(announce, 0);
			});
		});
	});
	/** Settles the ask made `at` (the oldest under way by default). */
	const answer = async (at = Math.min(...pending.keys())) => {
		const done = pending.get(at);
		pending.delete(at);
		done?.();
		await settle();
		await settle();
	};
	return { set, calls, answer, most: () => most, inFlight: () => inFlight };
}

const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);

beforeEach(() => {
	warn.mockClear();
	useQuickMessageShortcutState.setState({ native: null, followed: false });
	useStore.setState({ quickMessageShortcut: null });
});

afterEach(() => {
	useStore.setState({ quickMessageShortcut: null });
});

describe("what the native side holds", () => {
	it("is read once per window, then followed as the native side announces it", async () => {
		let announce: (state: QuickMessageShortcutState) => void = () => undefined;
		const listen = vi.fn(async (heard: (state: QuickMessageShortcutState) => void) => {
			announce = heard;
			return () => undefined;
		});
		const read = vi.fn(async (): Promise<QuickMessageShortcutState | null> => ({ accelerator: K, answer: "registered" }));
		followQuickMessageShortcutState({ available: () => true, read, listen });
		followQuickMessageShortcutState({ available: () => true, read, listen });
		await settle();
		expect(useQuickMessageShortcutState.getState().native).toEqual({ accelerator: K, answer: "registered" });
		announce({ accelerator: J, answer: "taken" });
		expect(useQuickMessageShortcutState.getState().native).toEqual({ accelerator: J, answer: "taken" });
		expect(read).toHaveBeenCalledOnce();
		expect(listen).toHaveBeenCalledOnce();
	});

	it("keeps a change it heard over a first read that answers after it", async () => {
		let announce: (state: QuickMessageShortcutState) => void = () => undefined;
		let answerRead: (state: QuickMessageShortcutState) => void = () => undefined;
		followQuickMessageShortcutState({
			available: () => true,
			listen: async (heard) => {
				announce = heard;
				return () => undefined;
			},
			read: () =>
				new Promise((resolve) => {
					answerRead = resolve;
				}),
		});
		await settle();
		announce({ accelerator: J, answer: "registered" });
		answerRead({ accelerator: K, answer: "registered" });
		await settle();
		expect(useQuickMessageShortcutState.getState().native).toEqual({ accelerator: J, answer: "registered" });
	});

	it("asks nothing where no native side is there", async () => {
		const read = vi.fn(async () => null);
		const listen = vi.fn(async () => () => undefined);
		followQuickMessageShortcutState({ available: () => false, read, listen });
		// Outside the app the default finds no native side either.
		followQuickMessageShortcutState();
		await settle();
		expect(read).not.toHaveBeenCalled();
		expect(listen).not.toHaveBeenCalled();
		expect(useQuickMessageShortcutState.getState().native).toBeNull();
	});
});

describe("savedShortcutAnswer and heldQuickMessageShortcut", () => {
	it("say only what the native side said about the saved key", () => {
		expect(savedShortcutAnswer(K, { accelerator: K, answer: "taken" })).toBe("taken");
		expect(savedShortcutAnswer(K, { accelerator: K, answer: "invalid" })).toBe("invalid");
		// Pending: the native side has not answered for this key yet.
		expect(savedShortcutAnswer(K, { accelerator: J, answer: "registered" })).toBeNull();
		expect(savedShortcutAnswer(K, { accelerator: null, answer: "off" })).toBeNull();
		expect(savedShortcutAnswer(K, null)).toBeNull();
		expect(savedShortcutAnswer(null, { accelerator: null, answer: "off" })).toBeNull();
	});

	it("holds the saved key only while the native side says it holds that key", () => {
		useStore.setState({ quickMessageShortcut: K });
		native({ accelerator: K, answer: "registered" });
		expect(heldQuickMessageShortcut()).toBe(K);
		native({ accelerator: K, answer: "taken" });
		expect(heldQuickMessageShortcut()).toBeNull();
		native({ accelerator: J, answer: "registered" });
		expect(heldQuickMessageShortcut()).toBeNull();
		native({ accelerator: K, answer: "registered" });
		useStore.setState({ quickMessageShortcut: J });
		expect(heldQuickMessageShortcut()).toBeNull();
		useStore.setState({ quickMessageShortcut: null });
		expect(heldQuickMessageShortcut()).toBeNull();
	});

	it("says when either side changes, until it stops", () => {
		native(null);
		const changed = vi.fn();
		const stop = followHeldQuickMessageShortcut(changed);
		native({ accelerator: K, answer: "registered" });
		useStore.getState().setQuickMessageShortcut(K);
		useStore.setState({ terminalFontSize: 15 });
		expect(changed).toHaveBeenCalledTimes(2);
		stop();
		useStore.getState().setQuickMessageShortcut(J);
		native({ accelerator: J, answer: "registered" });
		expect(changed).toHaveBeenCalledTimes(2);
	});
});

describe("chooseQuickMessageShortcut", () => {
	const available = () => true;

	it("saves a new key and asks nothing itself: the alerting window's follower does", () => {
		const set = vi.fn(async () => undefined);
		chooseQuickMessageShortcut(K, { available, set });
		expect(useStore.getState().quickMessageShortcut).toBe(K);
		chooseQuickMessageShortcut(null, { available, set });
		expect(useStore.getState().quickMessageShortcut).toBeNull();
		expect(set).not.toHaveBeenCalled();
	});

	it("asks again for the saved key recorded again while it isn't held", () => {
		const set = vi.fn(async () => undefined);
		useStore.setState({ quickMessageShortcut: K });
		native({ accelerator: K, answer: "taken" });
		chooseQuickMessageShortcut(K, { available, set });
		expect(set.mock.calls).toEqual([[K]]);
		native({ accelerator: K, answer: "registered" });
		chooseQuickMessageShortcut(K, { available, set });
		expect(set).toHaveBeenCalledOnce();
		chooseQuickMessageShortcut(K, { available: () => false, set });
		expect(set).toHaveBeenCalledOnce();
	});
});

describe("installQuickMessageShortcut", () => {
	const available = () => true;
	const followNative = () => undefined;
	const current = () => useQuickMessageShortcutState.getState().native?.accelerator;

	it("asks once at start for a saved key the native side doesn't hold", async () => {
		useStore.setState({ quickMessageShortcut: K });
		native({ accelerator: null, answer: "off" });
		const asks = nativeAsks();
		const stop = installQuickMessageShortcut({ available, set: asks.set, followNative });
		await asks.answer();
		expect(asks.calls).toEqual([K]);
		expect(current()).toBe(K);
		stop();
	});

	it("asks nothing after a reload while the native side already holds the saved key", async () => {
		useStore.setState({ quickMessageShortcut: K });
		native({ accelerator: K, answer: "registered" });
		const asks = nativeAsks();
		const stop = installQuickMessageShortcut({ available, set: asks.set, followNative });
		await settle();
		expect(asks.calls).toEqual([]);
		stop();
	});

	it("waits for what the native side holds before it asks", async () => {
		useStore.setState({ quickMessageShortcut: K });
		const asks = nativeAsks();
		const followed = vi.fn();
		const stop = installQuickMessageShortcut({ available, set: asks.set, followNative: followed });
		expect(followed).toHaveBeenCalledOnce();
		expect(asks.calls).toEqual([]);
		native({ accelerator: K, answer: "taken" });
		expect(asks.calls).toEqual([]);
		stop();
	});

	it("doesn't ask again for saved text the native side refused", async () => {
		useStore.setState({ quickMessageShortcut: K });
		native({ accelerator: null, answer: "off" });
		const set = vi.fn(async (accelerator: string | null) => native({ accelerator, answer: "invalid" }));
		const stop = installQuickMessageShortcut({ available, set, followNative });
		await settle();
		await settle();
		expect(set.mock.calls).toEqual([[K]]);
		expect(useQuickMessageShortcutState.getState().native).toEqual({ accelerator: K, answer: "invalid" });
		stop();
	});

	it("keeps one ask under way and asks last for what is saved last", async () => {
		native({ accelerator: null, answer: "off" });
		const asks = nativeAsks();
		const stop = installQuickMessageShortcut({ available, set: asks.set, followNative });
		// The person records K and clears it at once.
		useStore.getState().setQuickMessageShortcut(K);
		useStore.getState().setQuickMessageShortcut(null);
		expect(asks.calls).toEqual([K]);
		await asks.answer();
		expect(asks.calls).toEqual([K, null]);
		await asks.answer();
		expect(asks.calls).toEqual([K, null]);
		expect(asks.most()).toBe(1);
		expect(current()).toBeNull();
		stop();
	});

	it("asks once when the answer reaches it before the announcement", async () => {
		useStore.setState({ quickMessageShortcut: K });
		native({ accelerator: null, answer: "off" });
		const asks = nativeAsks({ late: true });
		const stop = installQuickMessageShortcut({ available, set: asks.set, followNative });
		await asks.answer();
		expect(asks.calls).toEqual([K]);
		expect(current()).toBe(K);
		stop();
	});

	it.each([
		["the retry first", [0, 1]],
		["the clear first", [1, 0]],
	] as const)("lets none be held after a retry and a clear settle in any order: %s", async (_, order) => {
		useStore.setState({ quickMessageShortcut: K });
		native({ accelerator: K, answer: "taken" });
		const asks = nativeAsks();
		const stop = installQuickMessageShortcut({ available, set: asks.set, followNative });
		// Settings asks again for the key another app held, and the person
		// clears it while that ask is under way.
		chooseQuickMessageShortcut(K, { available, set: asks.set });
		chooseQuickMessageShortcut(null, { available, set: asks.set });
		expect(asks.calls).toEqual([K, null]);
		for (const at of order) await asks.answer(at);
		while (asks.inFlight() > 0) await asks.answer();
		expect(asks.calls[asks.calls.length - 1]).toBeNull();
		expect(current()).toBeNull();
		expect(useStore.getState().quickMessageShortcut).toBeNull();
		stop();
	});

	it("stops asking on stop and lets nothing go, as the badge and the menu bar item do", async () => {
		native({ accelerator: null, answer: "off" });
		const asks = nativeAsks();
		const stop = installQuickMessageShortcut({ available, set: asks.set, followNative });
		useStore.getState().setQuickMessageShortcut(K);
		useStore.getState().setQuickMessageShortcut(J);
		stop();
		await asks.answer();
		native({ accelerator: null, answer: "off" });
		await settle();
		expect(asks.calls).toEqual([K]);
	});

	it("asks nothing and follows nothing where no native side is there", () => {
		const asks = nativeAsks();
		const followed = vi.fn();
		useStore.setState({ quickMessageShortcut: K });
		native({ accelerator: null, answer: "off" });
		const stop = installQuickMessageShortcut({ available: () => false, set: asks.set, followNative: followed });
		useStore.getState().setQuickMessageShortcut(J);
		expect(asks.calls).toEqual([]);
		expect(followed).not.toHaveBeenCalled();
		stop();
	});

	it("after an ask that brings no word from the native side, asks again at the next change", async () => {
		native({ accelerator: null, answer: "off" });
		const set = vi.fn(async (_accelerator: string | null) => {
			throw new Error("gone");
		});
		const stop = installQuickMessageShortcut({ available, set, followNative });
		useStore.getState().setQuickMessageShortcut(K);
		await settle();
		expect(set.mock.calls).toEqual([[K]]);
		useStore.getState().setQuickMessageShortcut(J);
		await settle();
		expect(set.mock.calls).toEqual([[K], [J]]);
		expect(warn).toHaveBeenCalledTimes(2);
		stop();
	});
});
