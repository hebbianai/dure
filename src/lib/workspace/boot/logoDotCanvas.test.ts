// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installLogoDotCanvas } from "./logoDotCanvas";
import { DOT_FIELD } from "./logoDotField";

let image: HTMLImageElement | undefined;
let handle: ReturnType<typeof installLogoDotCanvas> | undefined;
let nextFrame = 0;
const frames = new Map<number, FrameRequestCallback>();
let media: EventTarget & { matches: boolean };
const paint = {
	drawImage: vi.fn(),
	clearRect: vi.fn(),
	beginPath: vi.fn(),
	arc: vi.fn(),
	fill: vi.fn(),
	getImageData: vi.fn(),
	globalAlpha: 1,
	fillStyle: "",
};

beforeEach(() => {
	image = undefined;
	frames.clear();
	nextFrame = 0;
	vi.clearAllMocks();
	const coverage = new Uint8ClampedArray(DOT_FIELD.size * DOT_FIELD.size * 4);
	coverage[(7 * DOT_FIELD.size + 7) * 4 + 3] = 255;
	paint.getImageData.mockReturnValue({ data: coverage });
	vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(
		paint as unknown as CanvasRenderingContext2D,
	);
	vi.spyOn(HTMLImageElement.prototype, "src", "set").mockImplementation(
		function (this: HTMLImageElement) {
			image = this;
		},
	);
	vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
		frames.set(++nextFrame, callback);
		return nextFrame;
	});
	vi.spyOn(window, "cancelAnimationFrame").mockImplementation((id) => {
		frames.delete(id);
	});
	vi.spyOn(document, "hidden", "get").mockReturnValue(false);
	media = Object.assign(new EventTarget(), { matches: false });
	vi.stubGlobal(
		"matchMedia",
		vi.fn(() => media),
	);
});
afterEach(() => {
	handle?.dispose();
	handle = undefined;
	document.body.replaceChildren();
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

function open(paused = false) {
	const canvas = document.createElement("canvas");
	document.body.append(canvas);
	handle = installLogoDotCanvas(canvas, { now: () => 1000, paused });
	image?.dispatchEvent(new Event("load"));
	return handle;
}

describe("the shared dotted-logo renderer", () => {
	it("paints once under reduced motion and responds when that preference changes", () => {
		media.matches = true;
		open();
		expect(paint.arc).toHaveBeenCalled();
		expect(frames.size).toBe(0);
		media.matches = false;
		media.dispatchEvent(new Event("change"));
		expect(frames.size).toBe(1);
		media.matches = true;
		media.dispatchEvent(new Event("change"));
		expect(frames.size).toBe(0);
	});
	it("stops while the window rests or the document is hidden, then resumes without reloading the image", () => {
		const installed = open(true);
		const loaded = image;
		expect(frames.size).toBe(0);
		installed.setPaused(false);
		expect(frames.size).toBe(1);
		vi.spyOn(document, "hidden", "get").mockReturnValue(true);
		document.dispatchEvent(new Event("visibilitychange"));
		expect(frames.size).toBe(0);
		vi.spyOn(document, "hidden", "get").mockReturnValue(false);
		document.dispatchEvent(new Event("visibilitychange"));
		expect(frames.size).toBe(1);
		expect(image).toBe(loaded);
		installed.dispose();
		expect(frames.size).toBe(0);
		media.dispatchEvent(new Event("change"));
		expect(frames.size).toBe(0);
	});
	it("ignores an image that finishes loading after its view is gone", () => {
		const canvas = document.createElement("canvas");
		handle = installLogoDotCanvas(canvas);
		handle.dispose();
		image?.dispatchEvent(new Event("load"));
		expect(paint.drawImage).not.toHaveBeenCalled();
		expect(frames.size).toBe(0);
	});
});
