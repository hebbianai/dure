import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const css = readFileSync("src/index.css", "utf8");
const block = (selector: string) => {
	const start = css.indexOf(`\n${selector} {`);
	return css.slice(start, css.indexOf("\n}\n", start));
};
const tokens = (text: string) =>
	new Map(
		[...text.matchAll(/^\s+(--glass-(?:\w+-alpha|float[\w-]*)):\s*([^;]+);/gm)].map(
			([, name, value]) => [name, value] as const,
		),
	);

/** The chat composer's box: it stands below the timeline, so no text is
 * behind its blur. */
const NOTHING_BEHIND = ["src/components/agents/chat/ChatComposerShell.tsx"];

describe("a WebView that draws no backdrop blur", () => {
	const solid = tokens(block(':root[data-backdrop-blur="none"]'));

	it("gets an opaque value for every token a blurred surface paints with", () => {
		const glass = tokens(block(":root"));
		expect(glass.size).toBeGreaterThan(0);
		expect([...solid.keys()].sort()).toEqual([...glass.keys()].sort());
		for (const [name, value] of solid) {
			if (name.endsWith("-alpha")) expect(value, name).toBe("100%");
			// A tint laid on the pane's own opaque colour.
			else expect(value, name).toMatch(/^color-mix\(in srgb, .* \d+%, var\(--glass-pane\)\)$/);
		}
	});

	it("covers every surface that blurs what is behind it", () => {
		const blurred = execFileSync("git", ["grep", "-n", "backdrop-blur", "--", "src/*.ts", "src/*.tsx"], {
			encoding: "utf8",
		})
			.split("\n")
			// `[backdrop-blur=none]` asks for the page's mark and blurs nothing.
			.filter((line) => /\bbackdrop-blur(?!-none|=none)/.test(line))
			.filter((line) => !/^\S+\.test\.tsx?:/.test(line))
			.filter((line) => !NOTHING_BEHIND.some((file) => line.startsWith(file)));
		expect(blurred.length).toBeGreaterThan(0);
		for (const line of blurred) {
			expect([...solid.keys()].some((name) => line.includes(`(${name})`)), line).toBe(true);
		}
	});

	it("is marked as one when a window starts", () => {
		expect(readFileSync("src/main.tsx", "utf8")).toContain("void markMissingBackdropBlur();");
	});
});
