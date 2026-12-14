// Checks that path strings outside import specifiers still name real files:
// the last blind spot when folders move.
//
// Rewriting imports fixes module specifiers only. The src/ paths that scripts
// and tools hold as strings (gate classifier lists, the media capture's
// dynamic /src/... imports) keep pointing at the old place after a move. The
// 2026-08-01 lib move disabled the hmux smoke classifier exactly this way
// (FRONTEND_RUNTIME_PATHS drift). This test holds them.
//
// Test files (*.test.mjs) are left out: their fixtures write made-up paths
// under a temporary root.

import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const repoRoot = path.resolve(
	path.dirname(fileURLToPath(import.meta.url)),
	"..",
);

const SCAN_ROOTS = ["scripts", "tools", ".githooks"];
const SCAN_EXTENSIONS = new Set([".mjs", ".sh"]);
// The demo repository scaffolding creates src/… files inside a fake repository.
// They do not refer to this repository's src/, so they are not checked.
const SCAN_EXCLUDED_DIRS = [path.join("tools", "media-capture", "providers")];
// A quoted src/ path literal. Strings with globs or interpolation are skipped.
const PATH_LITERAL = /["'](src\/[A-Za-z0-9_./-]+\.[a-z]+)["']/g;

function* walk(dir) {
	for (const entry of readdirSync(dir)) {
		const full = path.join(dir, entry);
		if (statSync(full).isDirectory()) {
			if (entry === "node_modules" || entry === "target") continue;
			yield* walk(full);
			continue;
		}
		yield full;
	}
}

describe("path literal existence", () => {
	it("every src/ path string in scripts, tools and hooks names a real file", () => {
		const stale = [];
		let scanned = 0;
		for (const rootName of SCAN_ROOTS) {
			const root = path.join(repoRoot, rootName);
			if (!existsSync(root)) continue;
			for (const file of walk(root)) {
				if (!SCAN_EXTENSIONS.has(path.extname(file))) continue;
				if (file.endsWith(".test.mjs")) continue;
				const relative = path.relative(repoRoot, file);
				if (SCAN_EXCLUDED_DIRS.some((dir) => relative.startsWith(dir))) {
					continue;
				}
				const source = readFileSync(file, "utf8");
				for (const match of source.matchAll(PATH_LITERAL)) {
					const literal = match[1];
					if (literal.includes("*") || literal.includes("${")) continue;
					scanned += 1;
					if (!existsSync(path.join(repoRoot, literal))) {
						stale.push(`${path.relative(repoRoot, file)} → ${literal}`);
					}
				}
			}
		}
		expect(stale).toEqual([]);
		// A scan that silently found nothing would pass, so hold a floor.
		expect(scanned).toBeGreaterThan(5);
	});
});
