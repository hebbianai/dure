import { readFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import { describe, expect, it } from "vitest";
import { DURE_MARK } from "@/lib/menuBar/dureMark";
import {
	type MenuBarPicture,
	menuBarPictureSizes,
	pictureKey,
	providerGlyph,
	trayBadge,
} from "@/lib/menuBar/menuBarPictures";

describe("trayBadge", () => {
	it("draws the number from 24 px, 9+ above nine, and nothing at zero", () => {
		expect([0, 1, 9, 10, 250].map((count) => trayBadge(count, 24))).toEqual(["none", "1", "9", "9+", "9+"]);
		expect(trayBadge(3, 32)).toBe("3");
	});

	it("draws the dot alone below 24 px, where a number can't be read", () => {
		expect([0, 1, 12].map((count) => trayBadge(count, 16))).toEqual(["none", "dot", "dot"]);
		expect(trayBadge(5, 23)).toBe("dot");
	});
});

describe("menuBarPictureSizes", () => {
	it("draws 18 pt at 2x on macOS, 16 px at the screen's scale elsewhere", () => {
		expect(menuBarPictureSizes("macos", 1)).toEqual({ row: 36, icon: 36 });
		expect(menuBarPictureSizes("windows", 1)).toEqual({ row: 16, icon: 16 });
		expect(menuBarPictureSizes("windows", 1.25)).toEqual({ row: 20, icon: 20 });
		expect(menuBarPictureSizes("linux", 2)).toEqual({ row: 32, icon: 32 });
		expect(menuBarPictureSizes("linux", Number.NaN)).toEqual({ row: 16, icon: 16 });
	});

	it("never draws an empty picture, nor a huge one", () => {
		for (const ratio of [0, -2, Number.POSITIVE_INFINITY, Number.NaN]) {
			expect(menuBarPictureSizes("windows", ratio)).toEqual({ row: 16, icon: 16 });
		}
		expect(menuBarPictureSizes("linux", 1000)).toEqual({ row: 64, icon: 64 });
	});
});

describe("providerGlyph", () => {
	it("draws a provider's inline shape, else its logo, else the crescent", () => {
		expect(providerGlyph("claude")).toBe("shape:claude");
		expect(providerGlyph("codex")).toBe("shape:codex");
		// Pi has a logo file too; its shape comes first, as in the app.
		expect(providerGlyph("pi")).toBe("shape:pi");
		expect(providerGlyph("kimi")).toBe("logo:kimi");
		expect(providerGlyph("a-provider-this-build-lacks")).toBe("crescent");
	});

	it("draws the terminal's mark for a conversation with no known provider", () => {
		expect(providerGlyph(undefined)).toBe("terminal");
	});
});

describe("pictureKey", () => {
	it("names everything that changes the pixels, and nothing else", () => {
		const avatar: MenuBarPicture = { kind: "avatar", glyph: "shape:claude", waits: false, dark: false, size: 36 };
		const keys = [
			avatar,
			{ ...avatar, glyph: "logo:kimi" },
			{ ...avatar, waits: true },
			{ ...avatar, dark: true },
			{ ...avatar, size: 32 },
			{ kind: "blank", size: 36 },
			{ kind: "mark", size: 36 },
			{ kind: "tray", badge: "dot", size: 36 },
			{ kind: "tray", badge: "9+", size: 36 },
		].map((each) => pictureKey(each as MenuBarPicture));
		expect(new Set(keys).size).toBe(keys.length);
		expect(pictureKey({ ...avatar })).toBe(pictureKey(avatar));
	});
});

describe("DURE_MARK", () => {
	it("is the mark the app icon is drawn from", () => {
		const svg = readFileSync(fileURLToPath(new URL("../../../src-tauri/icons/dure-mark.svg", import.meta.url)), "utf8");
		expect(svg).toContain(`viewBox="0 0 ${DURE_MARK.viewBox} ${DURE_MARK.viewBox}"`);
		expect([...svg.matchAll(/<path d="([^"]+)"/g)].map((match) => match[1])).toEqual([...DURE_MARK.paths]);
	});
});
