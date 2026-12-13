import { afterEach, describe, expect, it } from "vitest";
import { currentLang, ensureLangLoaded, listOf, setLang } from "@/lib/i18n";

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
