import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	invoke: vi.fn(async (_command: string, _args?: unknown): Promise<unknown> => undefined),
}));

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
	...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
	invoke: mocks.invoke,
}));

import { quickMessageShortcutSet, quickMessageShow } from "@/lib/ipc/quickMessage";

const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);

beforeEach(() => {
	mocks.invoke.mockReset();
	warn.mockClear();
});

describe("quickMessageShortcutSet", () => {
	it.each(["off", "registered", "taken", "unsupported"])("passes on the answer %s", async (answer) => {
		mocks.invoke.mockResolvedValueOnce(answer);
		await expect(quickMessageShortcutSet("Control+Alt+KeyK")).resolves.toBe(answer);
		expect(mocks.invoke.mock.calls).toEqual([["quick_message_shortcut_set", { accelerator: "Control+Alt+KeyK" }]]);
		expect(warn).not.toHaveBeenCalled();
	});

	it("asks to hold none", async () => {
		mocks.invoke.mockResolvedValueOnce("off");
		await expect(quickMessageShortcutSet(null)).resolves.toBe("off");
		expect(mocks.invoke.mock.calls).toEqual([["quick_message_shortcut_set", { accelerator: null }]]);
	});

	it.each([
		["quick_message_shortcut_invalid: Shift+KeyK has no Control, Alt or Super", "invalid"],
		[new Error("quick_message_shortcut_invalid: not a shortcut"), "invalid"],
		["the window is gone", "failed"],
		[new Error("ipc unreachable"), "failed"],
		[{ code: 7 }, "failed"],
	] as const)("reads the refusal %j as %s, not as a throw", async (refusal, answer) => {
		mocks.invoke.mockRejectedValueOnce(refusal);
		await expect(quickMessageShortcutSet("Control+KeyK")).resolves.toBe(answer);
		expect(warn).toHaveBeenCalledOnce();
	});

	it.each([["held"], [null], [undefined], [{ state: "registered" }], [["registered"]]])(
		"reads the answer %j as a failure",
		async (answer) => {
			mocks.invoke.mockResolvedValueOnce(answer);
			await expect(quickMessageShortcutSet("Control+KeyK")).resolves.toBe("failed");
			expect(warn).toHaveBeenCalledOnce();
		},
	);
});

describe("quickMessageShow", () => {
	it("asks the native side to show the box", async () => {
		await quickMessageShow();
		expect(mocks.invoke.mock.calls).toEqual([["quick_message_show"]]);
	});
});
