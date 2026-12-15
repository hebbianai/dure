import { describe, expect, it } from "vitest";
import {
	loadLanguage,
	loadLanguageFor,
	peekLanguageInstanceFor,
	preloadLanguagesFor,
} from "@/lib/editor/codeLangLoader";

describe("codeLangLoader", () => {
	it("loads only the grammar of the extension's language", async () => {
		expect(await loadLanguageFor("main.rs")).toBeDefined();
	});

	it("returns undefined for an unknown extension, which opens as plain text", async () => {
		expect(await loadLanguageFor("notes.unknownext")).toBeUndefined();
		expect(await loadLanguageFor("noextension")).toBeUndefined();
	});

	// Diff line highlighting is a synchronous loop, so it reads only the cache:
	// empty before a preload (rendered without highlighting), a parser after it.
	it("gives nothing synchronously before a preload and a parser after it", async () => {
		expect(peekLanguageInstanceFor("fresh.hs")).toBeUndefined();
		await preloadLanguagesFor(["fresh.hs"]);
		const language = peekLanguageInstanceFor("fresh.hs");
		expect(language).toBeDefined();
		expect(language?.parser).toBeDefined();
	});

	// Highlighting a diff's lines with the diff grammar again means nothing, so it is left out.
	it("leaves the diff grammar itself out of the synchronous lookup", async () => {
		await preloadLanguagesFor(["change.diff", "change.patch"]);
		expect(peekLanguageInstanceFor("change.diff")).toBeUndefined();
		expect(peekLanguageInstanceFor("change.patch")).toBeUndefined();
	});

	// A diff with several files of one language preloads it once per file, so
	// requests in flight are shared and the chunk loads once.
	it("shares one instance between concurrent requests for a language", async () => {
		const [first, second, third] = await Promise.all([
			loadLanguage("yaml"),
			loadLanguage("yaml"),
			loadLanguage("yaml"),
		]);
		expect(first).toBe(second);
		expect(second).toBe(third);
		// A later request gets the same reference, so CodeMirror does not recompute the extension.
		expect(await loadLanguage("yaml")).toBe(first);
	});

	it("preloads several files at once", async () => {
		await preloadLanguagesFor(["a.py", "b.json", "b.json", "c.toml"]);
		for (const file of ["a.py", "b.json", "c.toml"]) {
			expect(peekLanguageInstanceFor(file)).toBeDefined();
		}
	});

	it("exposes a parser for a StreamLanguage (legacy mode) too", async () => {
		await preloadLanguagesFor(["build.sh"]);
		expect(peekLanguageInstanceFor("build.sh")?.parser).toBeDefined();
	});
});

// The split holds only while the code (dynamic imports) and the bundle settings
// (manualChunks) agree. Break either and the editor chunk is 1MB again, which no
// test measures, so it would come back silently. This keeps static imports out.
describe("no static grammar imports", () => {
	it("never imports a grammar package statically outside codeLangLoader", async () => {
		const { readdirSync, readFileSync, statSync } = await import("node:fs");
		const { join } = await import("node:path");
		const offenders: string[] = [];
		const walk = (dir: string) => {
			for (const entry of readdirSync(dir)) {
				const path = join(dir, entry);
				if (statSync(path).isDirectory()) {
					walk(path);
					continue;
				}
				if (!/\.tsx?$/.test(entry)) continue;
				if (path.endsWith("codeLangLoader.ts")) continue;
				for (const line of readFileSync(path, "utf8").split("\n")) {
					const isStaticImport =
						line.startsWith("import ") && !line.includes("await import");
					if (
						isStaticImport &&
						/@codemirror\/(lang-|legacy-modes)/.test(line)
					) {
						offenders.push(`${path}: ${line.trim()}`);
					}
				}
			}
		};
		walk("src");
		expect(offenders).toEqual([]);
	});
});
