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

/** A native side whose asks settle when the test says. */
function nativeAsks() {
	const calls: (string | null)[] = [];
	const pending: (() => void)[] = [];
	let inFlight = 0;
	let most = 0;
	const set = vi.fn((accelerator: string | null) => {
		calls.push(accelerator);
		inFlight += 1;
		most = Math.max(most, inFlight);
		return new Promise<void>((resolve) => {
			pending.push(() => {
				inFlight -= 1;
				resolve();
			});
		});
	});
	/** Settles the oldest ask under way. */
	const answer = async () => {
		pending.shift()?.();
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
	it("asks for the saved key at start and after each change of it", async () => {
		useStore.setState({ quickMessageShortcut: K });
		const asks = nativeAsks();
		const stop = installQuickMessageShortcut({ available: () => true, set: asks.set });
		await asks.answer();
		useStore.setState({ terminalFontSize: 15 });
		useStore.getState().setQuickMessageShortcut(J);
		await asks.answer();
		expect(asks.calls).toEqual([K, J]);
		stop();
	});

	it("keeps one ask under way and asks last for what is saved last", async () => {
		const asks = nativeAsks();
		const stop = installQuickMessageShortcut({ available: () => true, set: asks.set });
		await asks.answer();
		// The person records K and clears it at once.
		useStore.getState().setQuickMessageShortcut(K);
		useStore.getState().setQuickMessageShortcut(null);
		expect(asks.calls).toEqual([null, K]);
		await asks.answer();
		expect(asks.calls).toEqual([null, K, null]);
		await asks.answer();
		expect(asks.most()).toBe(1);
		expect(asks.inFlight()).toBe(0);
		stop();
	});

	it("asks nothing more when the saved key is back to the one asked for", async () => {
		const asks = nativeAsks();
		const stop = installQuickMessageShortcut({ available: () => true, set: asks.set });
		await asks.answer();
		useStore.getState().setQuickMessageShortcut(K);
		useStore.getState().setQuickMessageShortcut(null);
		useStore.getState().setQuickMessageShortcut(K);
		await asks.answer();
		expect(asks.calls).toEqual([null, K]);
		stop();
	});

	it("stops asking on stop and lets nothing go, as the badge and the menu bar item do", async () => {
		const asks = nativeAsks();
		const stop = installQuickMessageShortcut({ available: () => true, set: asks.set });
		useStore.getState().setQuickMessageShortcut(K);
		stop();
		await asks.answer();
		useStore.getState().setQuickMessageShortcut(J);
		await settle();
		expect(asks.calls).toEqual([null]);
	});

	it("asks nothing where no native side is there", () => {
		const asks = nativeAsks();
		useStore.setState({ quickMessageShortcut: K });
		const stop = installQuickMessageShortcut({ available: () => false, set: asks.set });
		useStore.getState().setQuickMessageShortcut(J);
		expect(asks.calls).toEqual([]);
		stop();
	});

	it("goes on after an ask fails", async () => {
		const set = vi.fn(async (_accelerator: string | null) => {
			throw new Error("gone");
		});
		const stop = installQuickMessageShortcut({ available: () => true, set });
		await settle();
		useStore.getState().setQuickMessageShortcut(K);
		await settle();
		expect(set.mock.calls).toEqual([[null], [K]]);
		expect(warn).toHaveBeenCalledTimes(2);
		stop();
	});
});
