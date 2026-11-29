import { describe, expect, it } from "vitest";
import {
	imageTokenNumbers,
	thumbnailBox,
	thumbnailLayout,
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

describe("thumbnailLayout", () => {
	it("sets several images in a row and one alone", () => {
		expect(thumbnailLayout(1)).toBe("single");
		expect(thumbnailLayout(2)).toBe("row");
	});
});

describe("thumbnailBox", () => {
	const size = (width: number, height: number) => ({ width, height });

	it("gives a row one height, each width clamped to 4–16rem", () => {
		expect(thumbnailBox("row", size(960, 540))).toEqual(size(228, 128));
		// A tall phone screen and a wide strip are cropped to the clamp.
		expect(thumbnailBox("row", size(390, 844))).toEqual(size(64, 128));
		expect(thumbnailBox("row", size(1600, 300))).toEqual(size(256, 128));
		// A small image is brought up to the row's height.
		expect(thumbnailBox("row", size(96, 64))).toEqual(size(192, 128));
	});

	it("keeps a single image's aspect within the caps, never enlarged", () => {
		expect(thumbnailBox("single", size(960, 540))).toEqual(size(228, 128));
		expect(thumbnailBox("single", size(390, 844))).toEqual(size(59, 128));
		expect(thumbnailBox("single", size(1600, 300))).toEqual(size(256, 48));
		expect(thumbnailBox("single", size(96, 64))).toEqual(size(96, 64));
	});

	it("holds the widest box for an image of unknown size", () => {
		expect(thumbnailBox("row")).toEqual(size(256, 128));
		expect(thumbnailBox("single")).toEqual(size(256, 128));
	});
});
