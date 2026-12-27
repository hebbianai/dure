// @vitest-environment jsdom
// The stylesheet reader needs a document; the browser's own resolution of
// `light-dark()` and `var()` is beyond jsdom's.
import { afterEach, describe, expect, it } from "vitest";
import { CHANNELS_GLYPH, providerGlyph, stylesheetGlyphPaint } from "@/lib/menuBar/menuBarPictures";

describe("stylesheetGlyphPaint", () => {
	const sheet = (css: string) => {
		const style = document.createElement("style");
		style.textContent = css;
		document.head.append(style);
	};
	afterEach(() => {
		for (const style of document.head.querySelectorAll("style")) style.remove();
	});

	it("reads each path's colour off the markup the stylesheet colours, and takes the probe out", () => {
		sheet(`
			.provider-glyph { color: rgb(1, 2, 3); }
			.provider-glyph[data-provider="claude"] { color: rgb(10, 20, 30); }
			.provider-glyph[data-provider="pi"] path:nth-child(2) { color: rgb(40, 50, 60); }
		`);
		expect(stylesheetGlyphPaint("shape:claude", false)).toEqual(["rgb(10, 20, 30)"]);
		expect(stylesheetGlyphPaint("shape:pi", true)).toEqual(["rgb(1, 2, 3)", "rgb(40, 50, 60)", "rgb(1, 2, 3)"]);
		// No colour of its own: the stylesheet's for every mark.
		expect(stylesheetGlyphPaint("shape:codex", false)).toEqual(["rgb(1, 2, 3)"]);
		expect(stylesheetGlyphPaint("crescent", true)).toEqual(["rgb(1, 2, 3)"]);
		expect(document.body.childElementCount).toBe(0);
	});

	it("colours nothing the app shows as an image or in its own ink", () => {
		sheet(".provider-glyph { color: rgb(1, 2, 3); }");
		for (const glyph of [providerGlyph("kimi"), "terminal", CHANNELS_GLYPH]) {
			expect(stylesheetGlyphPaint(glyph, false), glyph).toEqual([]);
		}
	});
});
