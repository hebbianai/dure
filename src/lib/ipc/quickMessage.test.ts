import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	invoke: vi.fn(async (_command: string, _args?: unknown): Promise<unknown> => undefined),
	listeners: new Map<string, (event: { payload: unknown }) => void>(),
}));

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
	...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
	invoke: mocks.invoke,
}));

vi.mock("@/lib/platform/tauriBridge", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/platform/tauriBridge")>()),
	listenWhenReady: async (event: string, handler: (event: { payload: unknown }) => void) => {
		mocks.listeners.set(event, handler);
		return () => mocks.listeners.delete(event);
	},
}));

import {
	onQuickMessageShortcutState,
	type QuickMessageShortcutState,
	quickMessageShortcutSet,
	quickMessageShortcutState,
	quickMessageShow,
} from "@/lib/ipc/quickMessage";

const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);

beforeEach(() => {
	mocks.invoke.mockReset();
	mocks.listeners.clear();
	warn.mockClear();
});

/** What the native side may say it holds, and payloads that read as nothing. */
const STATES: QuickMessageShortcutState[] = [
	{ accelerator: null, answer: "off" },
	{ accelerator: "Control+Alt+KeyK", answer: "registered" },
	{ accelerator: "Control+Alt+KeyK", answer: "taken" },
	{ accelerator: "Super+KeyK", answer: "unsupported" },
	{ accelerator: "Shift+KeyK", answer: "invalid" },
];
const NOT_STATES = [
	null,
	"registered",
	{ accelerator: "Control+KeyK" },
	{ accelerator: "Control+KeyK", answer: "held" },
	{ accelerator: "Control+KeyK", answer: "failed" },
	{ accelerator: 3, answer: "off" },
	{ answer: "off" },
];

describe("quickMessageShortcutSet", () => {
	it("asks the native side to hold the key, or none", async () => {
		mocks.invoke.mockResolvedValue("registered");
		await quickMessageShortcutSet("Control+Alt+KeyK");
		await quickMessageShortcutSet(null);
		expect(mocks.invoke.mock.calls).toEqual([
			["quick_message_shortcut_set", { accelerator: "Control+Alt+KeyK" }],
			["quick_message_shortcut_set", { accelerator: null }],
		]);
		expect(warn).not.toHaveBeenCalled();
	});

	it.each([
		"quick_message_shortcut_invalid: Shift+KeyK has no Control, Alt or Super",
		new Error("ipc unreachable"),
	])("settles without a throw when the native side refuses: %j", async (refusal) => {
		mocks.invoke.mockRejectedValueOnce(refusal);
		await expect(quickMessageShortcutSet("Shift+KeyK")).resolves.toBeUndefined();
		expect(warn).toHaveBeenCalledOnce();
	});
});

describe("quickMessageShortcutState", () => {
	it.each(STATES)("reads what the native side holds: %j", async (state) => {
		mocks.invoke.mockResolvedValueOnce({ ...state });
		await expect(quickMessageShortcutState()).resolves.toEqual(state);
		expect(mocks.invoke.mock.calls).toEqual([["quick_message_shortcut_state"]]);
	});

	it.each(NOT_STATES)("reads %j as nothing said", async (payload) => {
		mocks.invoke.mockResolvedValueOnce(payload);
		await expect(quickMessageShortcutState()).resolves.toBeNull();
		expect(warn).toHaveBeenCalledOnce();
	});

	it("reads a failed call as nothing said", async () => {
		mocks.invoke.mockRejectedValueOnce(new Error("no such command"));
		await expect(quickMessageShortcutState()).resolves.toBeNull();
		expect(warn).toHaveBeenCalledOnce();
	});
});

describe("onQuickMessageShortcutState", () => {
	it("passes on each state the native side announces, and drops what reads as none", async () => {
		const heard: QuickMessageShortcutState[] = [];
		const stop = await onQuickMessageShortcutState((state) => heard.push(state));
		const announce = mocks.listeners.get("quick-message:shortcut");
		expect(announce).toBeDefined();
		for (const payload of [...STATES, ...NOT_STATES]) announce?.({ payload });
		expect(heard).toEqual(STATES);
		stop();
		expect(mocks.listeners.has("quick-message:shortcut")).toBe(false);
	});
});

describe("quickMessageShow", () => {
	it("asks the native side to show the box", async () => {
		await quickMessageShow();
		expect(mocks.invoke.mock.calls).toEqual([["quick_message_show"]]);
	});
});
