import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	set: vi.fn(async (_accelerator: string | null): Promise<QuickMessageShortcutState> => "registered"),
}));

// What the native side answers is read at the IPC boundary
// (src/lib/ipc/quickMessage.test.ts); here it answers what each test says.
vi.mock("@/lib/ipc/quickMessage", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/quickMessage")>()),
	quickMessageShortcutSet: mocks.set,
}));

import type { QuickMessageShortcutState } from "@/lib/ipc/quickMessage";
import {
	applyQuickMessageShortcut,
	heldQuickMessageShortcut,
	installQuickMessageShortcut,
	useQuickMessageShortcutAnswer,
} from "@/lib/quickMessage/quickMessageShortcut";
import { useStore } from "@/store";

const native = { available: () => true };
const last = () => useQuickMessageShortcutAnswer.getState().last;
/** Lets the asks under way finish. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);

beforeEach(() => {
	mocks.set.mockReset();
	warn.mockClear();
});

afterEach(async () => {
	await applyQuickMessageShortcut(null, { ...native, set: async () => "off" });
	useStore.setState({ quickMessageShortcut: null });
});

describe("applyQuickMessageShortcut", () => {
	it.each(["off", "registered", "taken", "unsupported", "invalid", "failed"] as const)(
		"asks the native side and keeps its answer %s",
		async (answer) => {
			mocks.set.mockResolvedValueOnce(answer);
			await expect(applyQuickMessageShortcut("Control+Alt+KeyK", native)).resolves.toBe(answer);
			expect(mocks.set.mock.calls).toEqual([["Control+Alt+KeyK"]]);
			expect(last()).toEqual({ accelerator: "Control+Alt+KeyK", state: answer });
			expect(heldQuickMessageShortcut()).toBe(answer === "registered" ? "Control+Alt+KeyK" : null);
		},
	);

	it("asks it to hold none", async () => {
		mocks.set.mockResolvedValueOnce("registered");
		await applyQuickMessageShortcut("Control+Alt+KeyK", native);
		mocks.set.mockResolvedValueOnce("off");
		await expect(applyQuickMessageShortcut(null, native)).resolves.toBe("off");
		expect(mocks.set).toHaveBeenLastCalledWith(null);
		expect(last()).toEqual({ accelerator: null, state: "off" });
		expect(heldQuickMessageShortcut()).toBeNull();
	});

	it("keeps the latest ask's answer when an older one answers after it", async () => {
		let answerOlder: (state: QuickMessageShortcutState) => void = () => undefined;
		const older = applyQuickMessageShortcut("Control+KeyJ", {
			...native,
			set: () =>
				new Promise((resolve) => {
					answerOlder = resolve;
				}),
		});
		await applyQuickMessageShortcut("Control+KeyK", { ...native, set: async () => "registered" });
		answerOlder("taken");
		await expect(older).resolves.toBe("taken");
		expect(last()).toEqual({ accelerator: "Control+KeyK", state: "registered" });
	});

	it("asks nothing and keeps nothing where no native side is there", async () => {
		const before = last();
		await expect(applyQuickMessageShortcut("Control+KeyK", { available: () => false })).resolves.toBeUndefined();
		// Outside the app the default finds no native side either.
		await expect(applyQuickMessageShortcut("Control+KeyK")).resolves.toBeUndefined();
		expect(mocks.set).not.toHaveBeenCalled();
		expect(last()).toBe(before);
	});
});

describe("installQuickMessageShortcut", () => {
	const follower = (available = true) => {
		const apply = vi.fn(async (_accelerator: string | null) => undefined);
		const stop = installQuickMessageShortcut({ available: () => available, apply });
		return { apply, stop };
	};

	it("asks for the saved key at start and after each change of it, once each", () => {
		useStore.setState({ quickMessageShortcut: "Control+Alt+KeyK" });
		const { apply, stop } = follower();
		expect(apply.mock.calls).toEqual([["Control+Alt+KeyK"]]);
		// Another setting changes; the key does not.
		useStore.setState({ terminalFontSize: 15 });
		useStore.setState({ quickMessageShortcut: "Control+Alt+KeyK" });
		expect(apply).toHaveBeenCalledOnce();
		useStore.getState().setQuickMessageShortcut("Super+Shift+KeyM");
		useStore.getState().setQuickMessageShortcut(null);
		expect(apply.mock.calls).toEqual([["Control+Alt+KeyK"], ["Super+Shift+KeyM"], [null]]);
		stop();
	});

	it("asks for none at start when none is saved", () => {
		const { apply, stop } = follower();
		expect(apply.mock.calls).toEqual([[null]]);
		stop();
	});

	it("stops following on stop and lets nothing go, as the badge and the menu bar item do", () => {
		const { apply, stop } = follower();
		stop();
		useStore.getState().setQuickMessageShortcut("Control+Alt+KeyK");
		expect(apply.mock.calls).toEqual([[null]]);
	});

	it("asks nothing where no native side is there", () => {
		useStore.setState({ quickMessageShortcut: "Control+Alt+KeyK" });
		const { apply, stop } = follower(false);
		useStore.getState().setQuickMessageShortcut("Super+Shift+KeyM");
		expect(apply).not.toHaveBeenCalled();
		stop();
	});

	it("goes on after an ask fails", async () => {
		const apply = vi.fn(async (_accelerator: string | null) => {
			throw new Error("gone");
		});
		const stop = installQuickMessageShortcut({ available: () => true, apply });
		await settle();
		useStore.getState().setQuickMessageShortcut("Control+Alt+KeyK");
		await settle();
		expect(apply).toHaveBeenCalledTimes(2);
		expect(warn).toHaveBeenCalledTimes(2);
		stop();
	});
});
