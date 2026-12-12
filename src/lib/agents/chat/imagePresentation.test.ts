import { describe, expect, it } from "vitest";
import {
	imageTokenNumbers,
	isShownImageFile,
	THUMBNAIL_LAYOUT,
	thumbnailBox,
	withoutImageTokens,
} from "./imagePresentation";

describe("withoutImageTokens", () => {
	it("takes out only the tokens of shown images, keeping words apart", () => {
		expect(
			withoutImageTokens("see [Image #1] and [Image #2] here", new Set([1])),
		).toBe("see and [Image #2] here");
		expect(withoutImageTokens("[Image #3]\nfix this", new Set([3]))).toBe(
			"fix this",
		);
		expect(withoutImageTokens("[Image #3]", new Set([3]))).toBe("");
	});

	it("leaves text without a shown token exactly as written", () => {
		const text = "  keep [Image #9]  spacing\n";
		expect(withoutImageTokens(text, new Set([1]))).toBe(text);
		expect(withoutImageTokens(text, new Set())).toBe(text);
	});
});

describe("imageTokenNumbers", () => {
	it("names every token a text holds", () => {
		expect(imageTokenNumbers("[Image #2] a [Image #10]\n[Image #2]")).toEqual(
			new Set([2, 10]),
		);
		expect(imageTokenNumbers("no images, [Image #x]")).toEqual(new Set());
	});
});

describe("thumbnailBox", () => {
	const size = (width: number, height: number) => ({ width, height });
	const desktop = THUMBNAIL_LAYOUT.desktop;
	const phone = THUMBNAIL_LAYOUT.phone;

	it("gives a desktop row one height, each width clamped to 4–16rem", () => {
		expect(thumbnailBox(desktop, 2, size(960, 540))).toEqual(size(228, 128));
		// A tall phone screen and a wide strip are cropped to the clamp.
		expect(thumbnailBox(desktop, 2, size(390, 844))).toEqual(size(64, 128));
		expect(thumbnailBox(desktop, 2, size(1600, 300))).toEqual(size(256, 128));
		// A small image is brought up to the row's height.
		expect(thumbnailBox(desktop, 2, size(96, 64))).toEqual(size(192, 128));
	});

	it("keeps a desktop message's only image in its aspect within the caps, never enlarged", () => {
		expect(thumbnailBox(desktop, 1, size(960, 540))).toEqual(size(228, 128));
		expect(thumbnailBox(desktop, 1, size(390, 844))).toEqual(size(59, 128));
		expect(thumbnailBox(desktop, 1, size(1600, 300))).toEqual(size(256, 48));
		expect(thumbnailBox(desktop, 1, size(96, 64))).toEqual(size(96, 64));
	});

	it("gives every phone thumbnail one 6rem height, an only image too", () => {
		for (const count of [1, 3]) {
			expect(thumbnailBox(phone, count, size(960, 540))).toEqual(size(171, 96));
			expect(thumbnailBox(phone, count, size(390, 844))).toEqual(size(64, 96));
			expect(thumbnailBox(phone, count, size(1600, 300))).toEqual(
				size(256, 96),
			);
		}
	});

	it("holds the widest box for an image of unknown size", () => {
		expect(thumbnailBox(desktop, 2)).toEqual(size(256, 128));
		expect(thumbnailBox(desktop, 1)).toEqual(size(256, 128));
		expect(thumbnailBox(phone, 1)).toEqual(size(256, 96));
	});
});

describe("which attached files show as thumbnails", () => {
	it("is the image types every client draws, by extension in any case", () => {
		for (const name of ["shot.png", "photo.JPG", "a.jpeg", "loop.gif", "x.webp"])
			expect(isShownImageFile(name), name).toBe(true);
		for (const name of ["build.log", "diagram.svg", "scan.heic", "png", ".png", "notes"])
			expect(isShownImageFile(name), name).toBe(false);
	});
});
