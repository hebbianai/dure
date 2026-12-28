// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	availableMonitors: vi.fn(),
	outerPosition: vi.fn(),
	resized: undefined as (() => void) | undefined,
	moved: undefined as (() => void) | undefined,
	stopResize: vi.fn(),
	stopMove: vi.fn(),
	position: { x: 600, y: 400 },
	size: { width: 1800, height: 1200 },
	maximized: false,
	fullscreen: false,
	minimized: false,
	platform: "linux",
}));

vi.mock("@tauri-apps/api/window", () => ({
	availableMonitors: mocks.availableMonitors,
	getCurrentWindow: () => ({
		label: "win-popout-a",
		outerPosition: mocks.outerPosition,
		innerSize: async () => mocks.size,
		scaleFactor: async () => 2,
		isMaximized: async () => mocks.maximized,
		isFullscreen: async () => mocks.fullscreen,
		isMinimized: async () => mocks.minimized,
		onMoved: async (listener: () => void) => {
			mocks.moved = listener;
			return mocks.stopMove;
		},
	}),
}));
vi.mock("@/lib/workspace/window/currentWindowResize", () => ({
	subscribeCurrentWindowResize: (listener: () => void) => {
		mocks.resized = listener;
		return mocks.stopResize;
	},
}));
vi.mock("@/lib/workspace/desktop/desktopPlatform", () => ({
	detectDesktopPlatform: () => mocks.platform,
}));

import {
	savedWindowFrame,
	type WindowFrame,
} from "@/lib/workspace/window/windowSavedFrame";
import {
	savedWindowFrameOptions,
	startSavingWindowFrame,
} from "@/lib/workspace/window/windowSavedFrameRuntime";

const LABEL = "win-popout-a";
const saved = () => savedWindowFrame(localStorage, LABEL);
/** How often the window was asked where it is: once for each save. */
const readings = () => mocks.outerPosition.mock.calls.length;
/** What the window reports in these tests, as a saved frame. */
const opened = { x: 300, y: 200, width: 900, height: 600 };

/** A frame as an earlier run of the app left it. */
function left(frame: WindowFrame) {
	localStorage.setItem("dure-window-frames", JSON.stringify({ [LABEL]: frame }));
}

/** Lets this much time pass, and what it starts settle. */
async function elapse(ms: number) {
	await vi.advanceTimersByTimeAsync(ms);
	await vi.advanceTimersByTimeAsync(0);
}

/** A window that has opened and saved where it is. */
async function openedWindow() {
	const stop = startSavingWindowFrame();
	await elapse(400);
	await vi.waitFor(() => expect(saved()).toEqual(opened));
	return stop;
}

beforeEach(() => {
	vi.useFakeTimers();
	localStorage.clear();
	mocks.availableMonitors.mockReset().mockResolvedValue([]);
	mocks.outerPosition.mockReset().mockImplementation(async () => mocks.position);
	mocks.stopResize.mockReset();
	mocks.stopMove.mockReset();
	mocks.resized = undefined;
	mocks.moved = undefined;
	mocks.position = { x: 600, y: 400 };
	mocks.size = { width: 1800, height: 1200 };
	mocks.maximized = false;
	mocks.fullscreen = false;
	mocks.minimized = false;
	mocks.platform = "linux";
});

afterEach(() => {
	vi.useRealTimers();
	vi.restoreAllMocks();
});

describe("saving a window's size and place", () => {
	it("saves them once the window has opened, when none are saved for it", async () => {
		const stop = startSavingWindowFrame();
		await elapse(399);
		expect(readings()).toBe(0);

		await elapse(1);
		expect(readings()).toBe(1);
		await vi.waitFor(() => expect(saved()).toEqual(opened));
		stop();
	});

	it("leaves what a window that came back had until it is moved or resized", async () => {
		// Its display may be away for now, and the window somewhere else.
		const before = { x: 2400, y: 100, width: 700, height: 500 };
		left(before);
		const stop = startSavingWindowFrame();
		await elapse(2000);
		expect(readings()).toBe(0);
		expect(saved()).toEqual(before);

		mocks.moved!();
		await elapse(400);
		await vi.waitFor(() => expect(saved()).toEqual(opened));
		stop();
	});

	it("saves them again after a move, and after a resize", async () => {
		const stop = await openedWindow();

		mocks.position = { x: 100, y: 60 };
		mocks.moved!();
		await elapse(400);
		await vi.waitFor(() =>
			expect(saved()).toEqual({ x: 50, y: 30, width: 900, height: 600 }),
		);

		mocks.size = { width: 1000, height: 800 };
		mocks.resized!();
		await elapse(400);
		await vi.waitFor(() =>
			expect(saved()).toEqual({ x: 50, y: 30, width: 500, height: 400 }),
		);
		stop();
	});

	it("waits until the window has been still for a moment", async () => {
		const stop = await openedWindow();

		mocks.position = { x: 100, y: 60 };
		mocks.moved!();
		await elapse(300);
		mocks.size = { width: 1000, height: 800 };
		mocks.resized!();
		await elapse(399);
		expect(readings()).toBe(1);

		await elapse(1);
		expect(readings()).toBe(2);
		await vi.waitFor(() =>
			expect(saved()).toEqual({ x: 50, y: 30, width: 500, height: 400 }),
		);
		stop();
	});

	it("keeps the frame a window had before it was maximized, and that it is maximized", async () => {
		const stop = await openedWindow();

		mocks.maximized = true;
		mocks.position = { x: 0, y: 0 };
		mocks.size = { width: 3840, height: 2160 };
		mocks.resized!();
		await elapse(400);
		await vi.waitFor(() => expect(saved()).toEqual({ ...opened, maximized: true }));

		// Back to a size and place of its own.
		mocks.maximized = false;
		mocks.position = { x: 100, y: 60 };
		mocks.size = { width: 1000, height: 800 };
		mocks.resized!();
		await elapse(400);
		await vi.waitFor(() =>
			expect(saved()).toEqual({ x: 50, y: 30, width: 500, height: 400 }),
		);
		stop();
	});

	it("saves a frame on the display a window was maximized on, when it came from another", async () => {
		const stop = await openedWindow();

		// The display to the right, 1920 logical pixels wide, filled.
		mocks.maximized = true;
		mocks.position = { x: 3840, y: 0 };
		mocks.size = { width: 3840, height: 2160 };
		mocks.moved!();
		await elapse(400);
		await vi.waitFor(() =>
			expect(saved()).toEqual({
				x: 1920 + 510,
				y: 240,
				width: 900,
				height: 600,
				maximized: true,
			}),
		);
		stop();
	});

	it.each(["fullscreen", "minimized"] as const)(
		"keeps what the window had before it was %s",
		async (state) => {
			const stop = await openedWindow();

			mocks[state] = true;
			mocks.position = { x: 0, y: 0 };
			mocks.size = { width: 3840, height: 2160 };
			mocks.resized!();
			await elapse(400);
			expect(readings()).toBe(2);
			await elapse(400);

			expect(saved()).toEqual(opened);
			stop();
		},
	);

	it("saves the newest reading when one before it answers late", async () => {
		const stop = await openedWindow();
		let answerLate = (_position: { x: number; y: number }) => {};
		mocks.outerPosition.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					answerLate = resolve;
				}),
		);

		mocks.moved!();
		await elapse(400);
		expect(readings()).toBe(2);
		mocks.position = { x: 100, y: 60 };
		mocks.moved!();
		await elapse(400);
		const newest = { x: 50, y: 30, width: 900, height: 600 };
		await vi.waitFor(() => expect(saved()).toEqual(newest));

		answerLate({ x: 20, y: 20 });
		await elapse(400);
		await elapse(400);
		expect(saved()).toEqual(newest);
		stop();
	});

	it("goes on saving after a reading that failed", async () => {
		const warned = vi.spyOn(console, "warn").mockImplementation(() => {});
		mocks.outerPosition.mockRejectedValueOnce(new Error("no answer"));
		const stop = startSavingWindowFrame();
		await elapse(400);
		await vi.waitFor(() => expect(warned).toHaveBeenCalledOnce());
		expect(saved()).toBeNull();

		mocks.moved!();
		await elapse(400);
		await vi.waitFor(() => expect(saved()).toEqual(opened));
		expect(warned).toHaveBeenCalledOnce();
		stop();
	});

	it("stops with the window's page", async () => {
		const stop = startSavingWindowFrame();
		await vi.waitFor(() => expect(mocks.moved).toBeDefined());
		mocks.moved!();
		stop();
		await elapse(400);
		await elapse(400);

		expect(readings()).toBe(0);
		expect(saved()).toBeNull();
		expect(mocks.stopResize).toHaveBeenCalledTimes(1);
		await vi.waitFor(() => expect(mocks.stopMove).toHaveBeenCalledTimes(1));

		// A move or resize that still arrives starts nothing.
		mocks.moved!();
		mocks.resized!();
		await elapse(400);
		expect(readings()).toBe(0);
	});

	it("saves nothing that it was still reading when it stopped", async () => {
		let answer = (_position: { x: number; y: number }) => {};
		mocks.outerPosition.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					answer = resolve;
				}),
		);
		const stop = startSavingWindowFrame();
		await elapse(400);
		expect(readings()).toBe(1);

		stop();
		answer({ x: 600, y: 400 });
		await elapse(400);
		await elapse(400);
		expect(saved()).toBeNull();
	});
});

describe("creation options for a window that comes back", () => {
	const frame = { x: 300, y: 200, width: 900, height: 600 };
	const display = (scaleFactor: number, x = 0) => ({
		scaleFactor,
		workArea: {
			position: { x, y: 0 },
			size: { width: 1920 * scaleFactor, height: 1080 * scaleFactor },
		},
	});

	it("are none for a window that was never saved, without asking for the displays", async () => {
		expect(await savedWindowFrameOptions(LABEL)).toEqual({});
		expect(mocks.availableMonitors).not.toHaveBeenCalled();
	});

	it("put the window back on the display that shows it", async () => {
		left({ ...frame, maximized: true });
		vi.useRealTimers();
		mocks.availableMonitors.mockResolvedValue([display(1)]);

		expect(await savedWindowFrameOptions(LABEL)).toEqual({ ...frame, maximized: true });
	});

	it("keep only the size when the displays cannot be read", async () => {
		left(frame);
		vi.useRealTimers();
		mocks.availableMonitors.mockRejectedValue(new Error("no displays"));

		expect(await savedWindowFrameOptions(LABEL)).toEqual({ width: 900, height: 600 });
	});

	it.each([
		["macos", true],
		["linux", true],
		["windows", false],
		["unknown", false],
	])("across displays of different scales on %s: the place is used: %s", async (platform, placed) => {
		const onSecond = { ...frame, x: 2400 };
		left(onSecond);
		vi.useRealTimers();
		mocks.availableMonitors.mockResolvedValue([display(2), display(1, 1920)]);
		mocks.platform = platform;

		expect(await savedWindowFrameOptions(LABEL)).toEqual(
			placed ? onSecond : { width: 900, height: 600 },
		);
	});
});
