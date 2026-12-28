import { globSync, readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { forEachChild, parseSource, ts } from "../../../scripts/lib/typescript-source.mjs";

const lookbehind = /\(\?<[=!]/;

function hasLookbehind(file: string, source: string) {
	// Only parse candidates. Strings and templates can supply a RegExp pattern.
	if (!lookbehind.test(source)) return false;
	function visit(node: ts.Node): boolean {
		if (ts.isRegularExpressionLiteral(node) || ts.isStringLiteral(node) || ts.isTemplateLiteralToken(node)) {
			return lookbehind.test(node.text);
		}
		return forEachChild(node, visit) ?? false;
	}
	return visit(parseSource(file, source));
}

it("distinguishes lookbehinds from named groups and comments", () => {
	expect(hasLookbehind("a.ts", "const re = /(?<=a)b/")).toBe(true);
	expect(hasLookbehind("a.ts", 'new RegExp("(?<!a)b")')).toBe(true);
	expect(hasLookbehind("a.ts", "const re = /(?<name>a)/ // (?<= or (?<!")).toBe(false);
});

it("keeps desktop and mobile scripts compatible with WebKit before Safari 16.4", () => {
	const files = globSync("{src,mobile/src}/**/*.{ts,tsx,js,jsx,mts,mjs,cts,cjs}", {
		exclude: ["**/*.test.{ts,tsx}"],
	});
	const offenders = files.filter((file) => hasLookbehind(file, readFileSync(file, "utf8")));
	expect(offenders, "Replace regex lookbehind with splitAfter or a forward scan").toEqual([]);
});
