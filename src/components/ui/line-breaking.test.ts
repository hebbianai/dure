// Korean line breaking has one owner (#1521): line-breaking.css, which the
// desktop and the phone both import. A keep-all set anywhere else would apply
// to Chinese and Japanese too, or drift from the other app.
import { readdirSync, readFileSync } from "node:fs";
import { join, sep } from "node:path";
import { describe, expect, it } from "vitest";

const OWNER = "src/components/ui/line-breaking.css";
// CSS, a Tailwind class or arbitrary value, or a style object's value.
const KEEP_ALL = /keep-all|\bbreak-keep\b/;

function sources(dir: string): string[] {
	return readdirSync(dir, { withFileTypes: true, recursive: true })
		.filter(
			(entry) =>
				entry.isFile() &&
				/\.(css|ts|tsx)$/.test(entry.name) &&
				!/\.test\.tsx?$/.test(entry.name),
		)
		.map((entry) => join(entry.parentPath, entry.name).split(sep).join("/"));
}

describe("Korean line breaking", () => {
	it("keys keep-all on Korean only, with a fallback for long tokens", () => {
		const css = readFileSync(OWNER, "utf8");
		const korean = css.match(/\[lang\]:lang\(ko\)\s*\{([^}]*)\}/);
		expect(korean?.[1]).toMatch(/word-break:\s*keep-all;/);
		expect(korean?.[1]).toMatch(/overflow-wrap:\s*anywhere;/);
		// A message in another language inside a Korean window.
		const other = css.match(/\[lang\]:not\(:lang\(ko\)\)\s*\{([^}]*)\}/);
		expect(other?.[1]).toMatch(/word-break:\s*normal;/);
	});

	it("is imported by both the desktop and the phone", () => {
		expect(readFileSync("src/index.css", "utf8")).toContain(
			'@import "./components/ui/line-breaking.css";',
		);
		expect(readFileSync("mobile/src/styles.css", "utf8")).toContain(
			'@import "../../src/components/ui/line-breaking.css";',
		);
	});

	it("is not set anywhere else in either app", () => {
		const elsewhere = [...sources("src"), ...sources("mobile/src")].filter(
			(file) => file !== OWNER && KEEP_ALL.test(readFileSync(file, "utf8")),
		);
		expect(elsewhere).toEqual([]);
	});
});
