import { afterEach, describe, expect, it } from "vitest";
import {
	currentLang,
	ensureLangLoaded,
	listOf,
	sentences,
	setLang,
} from "@/lib/i18n";

const before = currentLang();
afterEach(() => setLang(before));

describe("listOf", () => {
	it("lists names as a sentence of the language shown does", async () => {
		for (const [lang, two] of [
			["en", "Harbor and Pier"],
			["ko", "Harbor 및 Pier"],
			["fr", "Harbor et Pier"],
		] as const) {
			await ensureLangLoaded(lang);
			setLang(lang);
			expect(listOf(["Harbor", "Pier"])).toBe(two);
			expect(listOf(["Harbor"])).toBe("Harbor");
		}
	});
});

describe("sentences", () => {
	it("puts a space between sentences, and none after a full-width stop", () => {
		for (const [lang, two] of [
			["en", "Two updated. One waits."],
			["ko", "Two updated. One waits."],
			["fr", "Two updated. One waits."],
			["ja", "Two updated.One waits."],
			["zh", "Two updated.One waits."],
		] as const) {
			setLang(lang);
			expect(sentences(["Two updated.", "One waits."])).toBe(two);
			expect(sentences(["Two updated."])).toBe("Two updated.");
		}
	});
});
