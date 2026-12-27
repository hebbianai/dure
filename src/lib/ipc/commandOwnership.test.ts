// IPC command ownership: two invariants since the domain split (2026-08-01).
//
// 1) Exactly one domain file wraps each Tauri command. Before the split there
//    was a single file, so a duplicate could not exist; after it, two files can
//    each wrap the same command, which is where the contract forks.
// 2) The barrel (src/lib/ipc.ts) only re-exports. A wrapper added to the
//    barrel itself breaks the domain ownership.
//
// The scan reads the TS AST. A regular expression stopped at the semicolon of
// an object literal generic (`invoke<{ a: string; b: string }>(...)`) and
// missed two commands, create_worktree among them. A call whose command is not
// a literal (a ternary, say) is not judged: only a literal first argument is
// the contract.

import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import * as ts from "typescript/ast";
import { describe, expect, it } from "vitest";
import { forEachChild, parseSource } from "../../../scripts/lib/typescript-source.mjs";

const here = (rel: string) => fileURLToPath(new URL(rel, import.meta.url));

function commandsIn(source: string, fileName: string): string[] {
	const sourceFile = parseSource(fileName, source);
	const commands: string[] = [];
	const visit = (node: ts.Node) => {
		if (
			ts.isCallExpression(node) &&
			ts.isIdentifier(node.expression) &&
			node.expression.text === "invoke" &&
			node.arguments.length > 0 &&
			ts.isStringLiteral(node.arguments[0])
		) {
			commands.push(node.arguments[0].text);
		}
		forEachChild(node, visit);
	};
	visit(sourceFile);
	return commands;
}

describe("ipc command ownership", () => {
	it("exactly one domain file wraps each Tauri command", () => {
		const owners = new Map<string, Set<string>>();
		for (const file of readdirSync(here("."))) {
			if (!file.endsWith(".ts") || file.endsWith(".test.ts")) continue;
			const source = readFileSync(here(`./${file}`), "utf8");
			for (const command of commandsIn(source, file)) {
				const set = owners.get(command) ?? new Set<string>();
				set.add(file);
				owners.set(command, set);
			}
		}
		const duplicated = [...owners.entries()]
			.filter(([, files]) => files.size > 1)
			.map(([command, files]) => `${command} ← ${[...files].join(", ")}`);
		expect(duplicated).toEqual([]);
		// A floor: a scan that silently broke would pass with no commands.
		// Measured on the AST (2026-08-01): 174 literal commands.
		expect(owners.size).toBeGreaterThan(150);
	});

	it("the barrel only re-exports and never calls invoke", () => {
		const barrel = readFileSync(here("../ipc.ts"), "utf8");
		expect(commandsIn(barrel, "ipc.ts")).toEqual([]);
		expect(barrel).not.toContain("invoke(");
	});
});
