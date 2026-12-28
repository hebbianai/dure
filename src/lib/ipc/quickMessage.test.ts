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
	onQuickMessageInBox,
	onQuickMessageShortcutState,
	type QuickMessageShortcutState,
	quickMessageHide,
	quickMessageInBox,
	quickMessageOnScreen,
	quickMessagePicture,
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

describe("quickMessageHide", () => {
	it("says whether this app's own window keeps the front", async () => {
		await quickMessageHide();
		await quickMessageHide(true);
		expect(mocks.invoke.mock.calls).toEqual([
			["quick_message_hide", { handedOver: false }],
			["quick_message_hide", { handedOver: true }],
		]);
	});
});

describe("quickMessageInBox", () => {
	it("reads boolean or null from the native side and returns undefined on bad payloads or failure", async () => {
		mocks.invoke.mockResolvedValueOnce(true);
		expect(await quickMessageInBox()).toBe(true);
		mocks.invoke.mockResolvedValueOnce(false);
		expect(await quickMessageInBox()).toBe(false);
		mocks.invoke.mockResolvedValueOnce(null);
		expect(await quickMessageInBox()).toBeNull();
		mocks.invoke.mockResolvedValueOnce("unexpected");
		expect(await quickMessageInBox()).toBeUndefined();
		mocks.invoke.mockRejectedValueOnce(new Error("ipc unreachable"));
		expect(await quickMessageInBox()).toBeUndefined();
		expect(warn).toHaveBeenCalledOnce();
	});
});

describe("quickMessageOnScreen", () => {
	it("is no only where the native side says the box is not on screen", async () => {
		mocks.invoke.mockResolvedValueOnce(null);
		expect(await quickMessageOnScreen()).toBe(false);
		mocks.invoke.mockResolvedValueOnce(false);
		expect(await quickMessageOnScreen()).toBe(true);
		mocks.invoke.mockRejectedValueOnce(new Error("ipc unreachable"));
		expect(await quickMessageOnScreen()).toBe(true);
		expect(mocks.invoke.mock.calls.map(([command]) => command)).toEqual(Array(3).fill("quick_message_in_box"));
	});
});

describe("onQuickMessageInBox", () => {
	const says = (inBox: unknown) => mocks.listeners.get("quick-message:in-box")?.({ payload: { inBox } });
	/** The native side's answer to where the person is, given when it is. */
	const asked = () => {
		let answer = (_inBox: boolean | null) => {};
		mocks.invoke.mockReturnValueOnce(
			new Promise((done) => {
				answer = done;
			}),
		);
		return async (inBox: boolean | null) => {
			answer(inBox);
			await vi.waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith("quick_message_in_box"));
			await Promise.resolve();
		};
	};

	it("starts with where the person is, which may have been said before it listened", async () => {
		const heard = vi.fn();
		const answer = asked();
		await onQuickMessageInBox(heard);
		await answer(true);
		says(false);
		says("yes");
		expect(heard.mock.calls).toEqual([[true], [false]]);
	});

	it("drops an answer older than what was said since, or that comes once it stopped", async () => {
		const heard = vi.fn();
		const late = asked();
		await onQuickMessageInBox(heard);
		says(false);
		await late(true);
		expect(heard.mock.calls).toEqual([[false]]);
		const after = asked();
		const stop = await onQuickMessageInBox(heard);
		stop();
		await after(true);
		expect(heard).toHaveBeenCalledOnce();
	});

	it("hears nothing of a box that is not on screen", async () => {
		const heard = vi.fn();
		const answer = asked();
		await onQuickMessageInBox(heard);
		await answer(null);
		expect(heard).not.toHaveBeenCalled();
	});

	it("still hears what is said when the question fails", async () => {
		const heard = vi.fn();
		mocks.invoke.mockRejectedValueOnce(new Error("ipc unreachable"));
		await onQuickMessageInBox(heard);
		await vi.waitFor(() => expect(warn).toHaveBeenCalledOnce());
		says(true);
		expect(heard.mock.calls).toEqual([[true]]);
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

describe("quickMessagePicture", () => {
	const picture = { pngB64: "AQID", width: 1200, height: 800, of: { kind: "window", app: "Timetable" } };

	it("asks the native side what a press would take, and reads none where it names none", async () => {
		mocks.invoke.mockResolvedValueOnce({ kind: "screen" });
		await expect(quickMessagePicture.target()).resolves.toEqual({ kind: "screen" });
		// This system takes no picture.
		mocks.invoke.mockResolvedValueOnce(null);
		await expect(quickMessagePicture.target()).resolves.toBeNull();
		expect(warn).not.toHaveBeenCalled();
		mocks.invoke.mockRejectedValueOnce("quick_message_window_required");
		await expect(quickMessagePicture.target()).resolves.toBeNull();
		expect(mocks.invoke.mock.calls).toEqual(Array(3).fill(["quick_message_capture_target"]));
	});

	it("takes the picture, or says that the system was not asked or has not allowed it, or that it failed", async () => {
		mocks.invoke.mockResolvedValueOnce(picture);
		await expect(quickMessagePicture.take()).resolves.toEqual(picture);
		mocks.invoke.mockRejectedValueOnce("screen_recording_not_asked");
		await expect(quickMessagePicture.take()).resolves.toBe("notAsked");
		mocks.invoke.mockRejectedValueOnce("screen_recording_permission");
		await expect(quickMessagePicture.take()).resolves.toBe("notAllowed");
		// Neither is a fault to log.
		expect(warn).not.toHaveBeenCalled();
		mocks.invoke.mockRejectedValueOnce("screencapture_failed");
		await expect(quickMessagePicture.take()).resolves.toBe("failed");
		mocks.invoke.mockResolvedValueOnce({ ...picture, pngB64: "" });
		await expect(quickMessagePicture.take()).resolves.toBe("failed");
		expect(warn).toHaveBeenCalledTimes(2);
		expect(mocks.invoke.mock.calls).toEqual(Array(5).fill(["quick_message_capture"]));
	});

	it("has the system ask the person, and says whether it allows the picture now", async () => {
		mocks.invoke.mockResolvedValueOnce(true);
		await expect(quickMessagePicture.ask()).resolves.toBe(true);
		mocks.invoke.mockResolvedValueOnce(false);
		await expect(quickMessagePicture.ask()).resolves.toBe(false);
		mocks.invoke.mockRejectedValueOnce("unsupported_platform");
		await expect(quickMessagePicture.ask()).resolves.toBe(false);
		expect(mocks.invoke.mock.calls).toEqual(Array(3).fill(["quick_message_capture_ask"]));
	});

	it("opens the system's settings by the box's own command, which answers the box", async () => {
		mocks.invoke.mockResolvedValueOnce(undefined);
		quickMessagePicture.openSettings();
		// Not the app's general command for the system's settings: that one
		// answers full windows only, and the box is none.
		expect(mocks.invoke.mock.calls).toEqual([["quick_message_capture_settings"]]);
	});
});
