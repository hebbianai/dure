// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import {
	forgetWindowFrames,
	rememberWindowFrame,
	savedWindowFrame,
	type WindowFrame,
	windowFrameOptions,
	windowFrameToSave,
} from "@/lib/workspace/window/windowSavedFrame";

const KEY = "dure-window-frames";

function memoryStorage(initial: Record<string, string> = {}): Storage {
	const items = new Map(Object.entries(initial));
	return {
		get length() {
			return items.size;
		},
		clear: () => items.clear(),
		getItem: (key) => items.get(key) ?? null,
		key: (index) => [...items.keys()][index] ?? null,
		removeItem: (key) => {
			items.delete(key);
		},
		setItem: (key, value) => {
			items.set(key, value);
		},
	};
}

function throwingStorage(): Storage {
	const fail = () => {
		throw new Error("storage unavailable");
	};
	return {
		length: 0,
		clear: fail,
		getItem: fail,
		key: fail,
		removeItem: fail,
		setItem: fail,
	};
}

/** A display as the window system reports it: physical pixels. */
function monitor(
	x: number,
	y: number,
	width: number,
	height: number,
	scaleFactor = 1,
) {
	return {
		scaleFactor,
		workArea: { position: { x, y }, size: { width, height } },
	};
}

const frame = { x: 300, y: 200, width: 900, height: 600 };

/** What a window at this frame reports on a display of scale 1. */
function reading(
	{ x, y, width, height }: WindowFrame,
	state: { maximized?: boolean; fullscreen?: boolean; minimized?: boolean } = {},
) {
	return {
		position: { x, y },
		size: { width, height },
		scaleFactor: 1,
		maximized: false,
		fullscreen: false,
		minimized: false,
		...state,
	};
}

/** What a window reports while it fills a 1920x1080 display at this x. */
const filling = (x = 0) =>
	reading({ x, y: 0, width: 1920, height: 1080 }, { maximized: true });

const stored = (storage: Storage) => JSON.parse(storage.getItem(KEY) ?? "null");

describe("saved window frames", () => {
	it("remembers a window's size and place by its label", async () => {
		const storage = memoryStorage();
		await rememberWindowFrame(storage, "win-popout-a", reading(frame));
		await rememberWindowFrame(storage, "win-popout-b", reading({ ...frame, x: 40 }));

		expect(savedWindowFrame(storage, "win-popout-a")).toEqual(frame);
		expect(savedWindowFrame(storage, "win-popout-b")).toEqual({ ...frame, x: 40 });
		expect(savedWindowFrame(storage, "win-popout-c")).toBeNull();
	});

	it("keeps the newest frame of a window", async () => {
		const storage = memoryStorage();
		await rememberWindowFrame(storage, "win-popout-a", reading(frame));
		await rememberWindowFrame(storage, "win-popout-a", reading({ ...frame, width: 700 }));

		expect(savedWindowFrame(storage, "win-popout-a")).toEqual({ ...frame, width: 700 });
	});

	it("remembers that a window was left maximized, and the frame it had before", async () => {
		const storage = memoryStorage();
		await rememberWindowFrame(storage, "win-popout-a", reading(frame));
		await rememberWindowFrame(storage, "win-popout-b", reading(frame));
		await rememberWindowFrame(storage, "win-popout-a", filling());

		expect(savedWindowFrame(storage, "win-popout-a")).toEqual({
			...frame,
			maximized: true,
		});
		expect(savedWindowFrame(storage, "win-popout-b")).toEqual(frame);

		// Back to a size and place of its own.
		await rememberWindowFrame(storage, "win-popout-a", reading({ ...frame, y: 90 }));
		expect(stored(storage)).toEqual({
			"win-popout-a": { ...frame, y: 90 },
			"win-popout-b": frame,
		});
	});

	it("keeps what is saved while the window reports no frame to save", async () => {
		const storage = memoryStorage();
		await rememberWindowFrame(storage, "win-popout-a", reading(frame));
		const written: string[] = [];
		const setItem = storage.setItem;
		storage.setItem = (key, value) => {
			written.push(key);
			setItem(key, value);
		};
		await rememberWindowFrame(storage, "win-popout-a", filling());
		written.length = 0;
		await rememberWindowFrame(
			storage,
			"win-popout-a",
			reading({ x: 0, y: 0, width: 1920, height: 1080 }, { fullscreen: true }),
		);
		await rememberWindowFrame(storage, "win-popout-a", reading({ ...frame, width: Number.NaN }));
		await rememberWindowFrame(storage, "", reading(frame));

		expect(written).toEqual([]);
		expect(stored(storage)).toEqual({ "win-popout-a": { ...frame, maximized: true } });
	});

	it("forgets the windows that are named gone", async () => {
		const storage = memoryStorage();
		await rememberWindowFrame(storage, "win-popout-a", reading(frame));
		await rememberWindowFrame(storage, "win-popout-b", reading(frame));
		await forgetWindowFrames(storage, (label) => label === "win-popout-a");

		expect(savedWindowFrame(storage, "win-popout-a")).toBeNull();
		expect(savedWindowFrame(storage, "win-popout-b")).toEqual(frame);
		expect(stored(storage)).toEqual({ "win-popout-b": frame });
	});

	it("writes nothing when no window is gone", async () => {
		const storage = memoryStorage();
		await rememberWindowFrame(storage, "win-popout-a", reading(frame));
		const written: string[] = [];
		const setItem = storage.setItem;
		storage.setItem = (key, value) => {
			written.push(key);
			setItem(key, value);
		};
		await forgetWindowFrames(storage, () => false);

		expect(written).toEqual([]);
		expect(savedWindowFrame(storage, "win-popout-a")).toEqual(frame);
	});

	it("reads anything malformed as nothing saved", async () => {
		expect(savedWindowFrame(memoryStorage({ [KEY]: "not json" }), "a")).toBeNull();
		expect(savedWindowFrame(memoryStorage({ [KEY]: "[1,2]" }), "0")).toBeNull();
		expect(
			savedWindowFrame(memoryStorage({ [KEY]: JSON.stringify([frame]) }), "0"),
		).toBeNull();
		const storage = memoryStorage({
			[KEY]: JSON.stringify({
				zero: { ...frame, width: 0 },
				flat: { ...frame, height: 0 },
				text: { ...frame, x: "300" },
				missing: { x: 1, y: 2, width: 3 },
				endless: { ...frame, height: null },
				marked: { ...frame, maximized: "yes", other: 1 },
				unmarked: { ...frame, maximized: false },
				good: frame,
			}),
		});
		for (const label of ["zero", "flat", "text", "missing", "endless", "toString"])
			expect(savedWindowFrame(storage, label)).toBeNull();
		expect(savedWindowFrame(storage, "good")).toEqual(frame);
		// A frame is read without what does not belong to one.
		expect(savedWindowFrame(storage, "marked")).toEqual(frame);
		expect(savedWindowFrame(storage, "unmarked")).toStrictEqual(frame);

		// A write drops the malformed entries and keeps the good ones. A
		// window under a name every object has is saved like any other.
		await rememberWindowFrame(storage, "toString", filling());
		expect(Object.keys(stored(storage))).not.toContain("toString");
		await rememberWindowFrame(storage, "toString", reading(frame));
		expect(stored(storage)).toStrictEqual({
			marked: frame,
			unmarked: frame,
			good: frame,
			toString: frame,
		});
	});

	it("stays usable without storage", async () => {
		await rememberWindowFrame(undefined, "win-popout-a", reading(frame));
		await rememberWindowFrame(throwingStorage(), "win-popout-a", reading(frame));
		await forgetWindowFrames(undefined, () => true);
		await forgetWindowFrames(throwingStorage(), () => true);

		expect(savedWindowFrame(undefined, "win-popout-a")).toBeNull();
		expect(savedWindowFrame(throwingStorage(), "win-popout-a")).toBeNull();
	});
});

describe("the frame to save", () => {
	const retina = {
		position: { x: 600, y: 401 },
		size: { width: 1800, height: 1199 },
		scaleFactor: 2,
		maximized: false,
		fullscreen: false,
		minimized: false,
	};
	const read = { x: 300, y: 200.5, width: 900, height: 599.5 };

	it("is the window's place and inner size in logical pixels", () => {
		expect(windowFrameToSave(retina, null)).toEqual(read);
	});

	it("takes the place of what was saved, also of a maximized window's", () => {
		expect(windowFrameToSave(retina, { ...frame, maximized: true })).toStrictEqual(read);
	});

	it("is the frame a maximized window had before on that display, marked maximized", () => {
		expect(windowFrameToSave(filling(), frame)).toEqual({ ...frame, maximized: true });
		expect(windowFrameToSave(filling(), { ...frame, maximized: true })).toEqual({
			...frame,
			maximized: true,
		});
		// A window is the display's while its middle is on it: partly past an
		// edge, or with its middle on the display's first pixel.
		for (const past of [
			{ ...frame, x: 1400 },
			{ ...frame, x: -450 },
			{ ...frame, y: -300 },
			{ ...frame, y: 779 },
		])
			expect(windowFrameToSave(filling(), past)).toEqual({ ...past, maximized: true });
		expect(windowFrameToSave(filling(1920), { ...frame, x: 1470 })).toEqual({
			...frame,
			x: 1470,
			maximized: true,
		});
		// Nothing is known of a window maximized before it was first saved.
		expect(windowFrameToSave(filling(), null)).toBeNull();
	});

	it("is a frame in the middle of the display a window was maximized on, when its own was elsewhere", () => {
		// Left on the first display, then maximized on the one to its right.
		expect(windowFrameToSave(filling(1920), frame)).toEqual({
			x: 1920 + (1920 - 900) / 2,
			y: (1080 - 600) / 2,
			width: 900,
			height: 600,
			maximized: true,
		});
		// So is one whose smaller part lay on the display it now fills, or
		// whose middle is just past any of that display's edges.
		const middleOfFirst = { x: 510, y: 240, width: 900, height: 600, maximized: true };
		expect(
			windowFrameToSave(filling(1920), { ...frame, x: 1300 }),
		).toEqual({ ...middleOfFirst, x: 1920 + 510 });
		for (const elsewhere of [
			{ ...frame, x: 1470 },
			{ ...frame, x: 1500 },
			{ ...frame, x: -451 },
			{ ...frame, y: 780 },
			{ ...frame, y: -301 },
			{ ...frame, y: -700 },
		])
			expect(windowFrameToSave(filling(), elsewhere)).toEqual(middleOfFirst);
		// One larger than the display is made to fit it.
		expect(
			windowFrameToSave(filling(1920), { x: -3000, y: 0, width: 2400, height: 1300 }),
		).toEqual({ x: 1920, y: 0, width: 1920, height: 1080, maximized: true });
	});

	it.each(["fullscreen", "minimized"] as const)(
		"is none while the window is %s",
		(state) => {
			expect(windowFrameToSave({ ...retina, [state]: true }, frame)).toBeNull();
			expect(
				windowFrameToSave({ ...retina, [state]: true, maximized: true }, frame),
			).toBeNull();
		},
	);

	it("is none for a reading that makes no frame", () => {
		for (const scaleFactor of [0, -2, Number.NaN, Number.POSITIVE_INFINITY]) {
			expect(windowFrameToSave({ ...retina, scaleFactor }, frame)).toBeNull();
			expect(
				windowFrameToSave({ ...retina, scaleFactor, maximized: true }, frame),
			).toBeNull();
		}
		expect(
			windowFrameToSave({ ...retina, size: { width: 0, height: 600 } }, frame),
		).toBeNull();
		expect(
			windowFrameToSave({ ...retina, size: { width: 800, height: 0 } }, frame),
		).toBeNull();
	});

	it("puts a window back on the same pixel at a scale that is not whole", () => {
		// At 150% a display below another one begins at a logical 145.33.
		const display = monitor(0, 218, 2880, 1620, 1.5);
		const left = windowFrameToSave(
			{
				...retina,
				position: { x: 301, y: 218 },
				size: { width: 1351, height: 901 },
				scaleFactor: 1.5,
			},
			null,
		);

		expect(left).not.toBeNull();
		const options = windowFrameOptions(left, [display], {
			sharedLogicalSpace: false,
		});
		expect(options).toEqual(left);
		expect(
			[options.x, options.y, options.width, options.height].map((part) =>
				Math.round((part ?? 0) * 1.5),
			),
		).toEqual([301, 218, 1351, 901]);
	});
});

describe("creation options from a saved frame", () => {
	const elsewhere = { sharedLogicalSpace: false };
	const size = { width: frame.width, height: frame.height };

	it("are none when nothing was saved", () => {
		expect(windowFrameOptions(null, [monitor(0, 0, 1920, 1080)], elsewhere)).toEqual({});
	});

	it("put the window back where a display still shows its top strip", () => {
		const display = [monitor(0, 0, 1920, 1080)];
		expect(windowFrameOptions(frame, display, elsewhere)).toStrictEqual(frame);
		// On a second display to the right, and partly past its edge.
		const second = { ...frame, x: 2900 };
		expect(
			windowFrameOptions(
				second,
				[monitor(0, 0, 1920, 1080), monitor(1920, 0, 1920, 1080)],
				elsewhere,
			),
		).toEqual(second);
		// Partly off an edge, with enough of the strip left to take hold of.
		for (const partly of [
			{ ...frame, x: -780 },
			{ ...frame, x: 1800 },
			{ ...frame, y: -12 },
			{ ...frame, y: 1068 },
		])
			expect(windowFrameOptions(partly, display, elsewhere)).toEqual(partly);
		// In the corner of a display.
		const corner = { ...frame, x: 0, y: 25 };
		expect(windowFrameOptions(corner, [monitor(0, 25, 1920, 1055)], elsewhere)).toEqual(
			corner,
		);
		// A window narrower than the piece looked for, when all of it shows.
		const narrow = { ...frame, width: 100 };
		expect(windowFrameOptions(narrow, display, elsewhere)).toEqual(narrow);
		expect(windowFrameOptions({ ...narrow, x: -1 }, display, elsewhere)).toEqual({
			width: 100,
			height: frame.height,
		});
	});

	it("put it back as it was, also when it is larger than a display or lies across two", () => {
		const large = { x: 100, y: 100, width: 2400, height: 1300 };
		expect(windowFrameOptions(large, [monitor(0, 0, 1920, 1080)], elsewhere)).toEqual(large);
		expect(
			windowFrameOptions(
				large,
				[monitor(1920, 0, 1280, 720), monitor(0, 0, 1920, 1080)],
				elsewhere,
			),
		).toEqual(large);
	});

	it("keep only the size when no display shows the top strip there", () => {
		const display = [monitor(0, 0, 1920, 1080)];
		// The display it was on is gone.
		expect(windowFrameOptions({ ...frame, x: 2900 }, display, elsewhere)).toEqual(size);
		// Too little of the strip is left to take hold of.
		for (const lost of [
			{ ...frame, x: -781 },
			{ ...frame, x: 1801 },
			{ ...frame, y: -13 },
			{ ...frame, y: 1069 },
		])
			expect(windowFrameOptions(lost, display, elsewhere)).toEqual(size);
		// The menu bar's strip is not part of the work area.
		expect(
			windowFrameOptions({ ...frame, y: 12 }, [monitor(0, 25, 1920, 1055)], elsewhere),
		).toEqual(size);
		expect(
			windowFrameOptions({ ...frame, y: 13 }, [monitor(0, 25, 1920, 1055)], elsewhere),
		).toEqual({ ...frame, y: 13 });
	});

	it("make a size that lost its place fit every display", () => {
		expect(
			windowFrameOptions(
				{ x: 4000, y: 100, width: 2400, height: 1300 },
				[monitor(0, 0, 1920, 1080), monitor(1920, 0, 1280, 1400)],
				elsewhere,
			),
		).toEqual({ width: 1280, height: 1080 });
	});

	it("open a window that was left maximized maximized again", () => {
		const maximized = { ...frame, maximized: true };
		const display = [monitor(0, 0, 1920, 1080)];
		expect(windowFrameOptions(maximized, display, elsewhere)).toEqual(maximized);
		expect(windowFrameOptions({ ...maximized, x: 2900 }, display, elsewhere)).toEqual({
			...size,
			maximized: true,
		});
		expect(windowFrameOptions(frame, display, elsewhere)).not.toHaveProperty("maximized");
		expect(
			windowFrameOptions({ ...frame, x: 2900 }, display, elsewhere),
		).not.toHaveProperty("maximized");
	});

	it("read the displays in logical pixels", () => {
		// 3840x2160 at scale 2 is 1920x1080 logical pixels.
		const display = [monitor(0, 0, 3840, 2160, 2)];
		expect(windowFrameOptions(frame, display, elsewhere)).toEqual(frame);
		expect(windowFrameOptions({ ...frame, x: 1900 }, display, elsewhere)).toEqual(size);
		// A second display of the same scale begins at 3840 physical pixels,
		// which is 1920 logical ones.
		const second = { ...frame, x: 2400 };
		expect(
			windowFrameOptions(
				second,
				[...display, monitor(3840, 0, 3840, 2160, 2)],
				elsewhere,
			),
		).toEqual(second);
		// Below a menu bar of 25 logical pixels, down to the display's end.
		const below = [monitor(0, 50, 3840, 2110, 2)];
		expect(windowFrameOptions({ ...frame, y: 12 }, below, elsewhere)).toEqual(size);
		expect(windowFrameOptions({ ...frame, y: 13 }, below, elsewhere)).toEqual({
			...frame,
			y: 13,
		});
		expect(windowFrameOptions({ ...frame, y: 1068 }, below, elsewhere)).toEqual({
			...frame,
			y: 1068,
		});
		expect(windowFrameOptions({ ...frame, y: 1069 }, below, elsewhere)).toEqual(size);
	});

	it("use the place with displays of different scales only where they share one logical space", () => {
		// A 2x display, and to its right a 1x display: logical x 1920 to 3840.
		const displays = [monitor(0, 0, 3840, 2160, 2), monitor(1920, 0, 1920, 1080, 1)];
		const onSecond = { ...frame, x: 2400 };

		expect(windowFrameOptions(onSecond, displays, { sharedLogicalSpace: true })).toEqual(
			onSecond,
		);
		expect(windowFrameOptions(onSecond, displays, elsewhere)).toEqual(size);
		// On the first one too: elsewhere its place cannot be told.
		expect(windowFrameOptions(frame, displays, elsewhere)).toEqual(size);
	});

	it("keep the saved size when the displays are not known", () => {
		expect(windowFrameOptions(frame, [], elsewhere)).toEqual(size);
		expect(windowFrameOptions(frame, [monitor(0, 0, 0, 0)], elsewhere)).toEqual(size);
		expect(windowFrameOptions(frame, [monitor(0, 0, 1920, 1080, 0)], elsewhere)).toEqual(size);
	});
});
