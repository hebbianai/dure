// Mobile catalog coverage. Every literal t() key must resolve in English, every
// English semantic ID must be in ko.ts or wait in pending-translations.json (the
// phone shows its English text until a maintainer translates it, #1913), and
// every catalog entry must be a key the phone can actually look up. Retired
// screens left about a hundred Korean keys behind once (#1033); this stops that
// from piling up again. The check reads source text, so it needs no render.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import * as ts from "typescript/ast";
import { describe, expect, it } from "vitest";
import { SEMANTIC_ID } from "@/lib/ui/catalogMessage";
import {
	addCommand,
	PHONE_CATALOGS,
	pendingFile,
	readPending,
	removeCommand,
	stalePending,
	untranslated,
} from "@/test/catalogFiles";
import {
	BRACKETED_PARTICLE_FIX,
	hasBracketedParticle,
} from "@/test/koreanParticles";
import { en } from "./en";
import { ko } from "./ko";
import { forEachChild, isStringLiteralLike, parseSource } from "../../../scripts/lib/typescript-source.mjs";

const MOBILE_ROOT = resolve(__dirname, "../..");
const MOBILE_SRC = join(MOBILE_ROOT, "src");
const SHARED_SRC = resolve(MOBILE_ROOT, "../src");
const CATALOGS = `${sep}locales${sep}`;

const KOREAN = /[가-힣]/;
const SET = PHONE_CATALOGS;
const PENDING = readPending(resolve(MOBILE_ROOT, ".."), SET);
const PENDING_FILE = pendingFile(SET);
/** A template head such as `chat.approval.` names a family of composed keys. */
const COMPOSED_PREFIX = /^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9_]+)*\.$/;

/** Keys that reach the phone as data rather than from its code. The desktop
 * sends its own group of unopened agents in `desktop_order` under this name
 * (`UNOPENED_DESKTOP`, src/lib/hub/sidebarLayout.ts), and the phone shows
 * every group name through t(). Released desktops keep sending it. */
const WIRE_KEYS = new Set(["열리지 않은 에이전트"]);

function* sourceFiles(dir: string, extension: RegExp): Generator<string> {
	for (const entry of readdirSync(dir)) {
		const full = join(dir, entry);
		if (statSync(full).isDirectory()) yield* sourceFiles(full, extension);
		else if (extension.test(entry) && !/\.test\.\w+$/.test(entry)) yield full;
	}
}

function parse(file: string): ts.SourceFile {
	const kind = file.endsWith(".tsx")
		? ts.ScriptKind.TSX
		: /\.m?js$/.test(file)
			? ts.ScriptKind.JS
			: ts.ScriptKind.TS;
	return parseSource(file, readFileSync(file, "utf8"), kind);
}

/** The module a runtime import names, if it is one of ours. */
function resolveImport(from: string, specifier: string): string | undefined {
	const base = specifier.startsWith("@/")
		? join(SHARED_SRC, specifier.slice(2))
		: specifier.startsWith(".")
			? resolve(dirname(from), specifier)
			: undefined;
	if (base === undefined) return undefined;
	return [base, `${base}.ts`, `${base}.tsx`, join(base, "index.ts")].find(
		(candidate) =>
			/\.(tsx?|m?js)$/.test(candidate) &&
			existsSync(candidate) &&
			statSync(candidate).isFile(),
	);
}

function runtimeImports(source: ts.SourceFile): string[] {
	const specifiers: string[] = [];
	const visit = (node: ts.Node) => {
		if (
			ts.isImportDeclaration(node) &&
			node.importClause?.phaseModifier !== ts.SyntaxKind.TypeKeyword &&
			ts.isStringLiteral(node.moduleSpecifier)
		) {
			specifiers.push(node.moduleSpecifier.text);
		} else if (
			ts.isExportDeclaration(node) &&
			!node.isTypeOnly &&
			node.moduleSpecifier &&
			ts.isStringLiteral(node.moduleSpecifier)
		) {
			specifiers.push(node.moduleSpecifier.text);
		} else if (
			ts.isCallExpression(node) &&
			node.expression.kind === ts.SyntaxKind.ImportKeyword &&
			node.arguments[0] &&
			ts.isStringLiteral(node.arguments[0])
		) {
			specifiers.push(node.arguments[0].text);
		}
		forEachChild(node, visit);
	};
	visit(source);
	return specifiers;
}

/** What the phone ships: its own modules, the push service, and every shared
 * module they import at runtime. The catalogs themselves are left out, or each
 * key would count as its own producer. */
function bundledModules(): ts.SourceFile[] {
	const pending = [
		...sourceFiles(MOBILE_SRC, /\.ts$/),
		...sourceFiles(join(MOBILE_ROOT, "push-service"), /\.mjs$/),
	];
	const seen = new Set<string>();
	const modules: ts.SourceFile[] = [];
	for (let file = pending.pop(); file !== undefined; file = pending.pop()) {
		if (seen.has(file) || file.includes(CATALOGS)) continue;
		seen.add(file);
		const source = parse(file);
		modules.push(source);
		for (const specifier of runtimeImports(source)) {
			const target = resolveImport(file, specifier);
			if (target !== undefined) pending.push(target);
		}
	}
	return modules;
}

/** Literal text a lookup can be built from. Type positions are skipped: a
 * literal type produces nothing at runtime. */
function producers(modules: readonly ts.SourceFile[]) {
	const literals = new Set<string>();
	const prefixes = new Set<string>();
	const visit = (node: ts.Node) => {
		if (ts.isLiteralTypeNode(node)) return;
		if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node))
			literals.add(node.text);
		else if (
			ts.isTemplateExpression(node) &&
			COMPOSED_PREFIX.test(node.head.text)
		)
			prefixes.add(node.head.text);
		forEachChild(node, visit);
	};
	for (const source of modules) visit(source);
	return { literals, prefixes };
}

/** The literal keys of `t(...)` in the phone's own modules, through
 * `cond ? "a" : "b"` and `x ?? "a"`. */
function literalLookups(
	modules: readonly ts.SourceFile[],
): Map<string, string> {
	const lookups = new Map<string, string>();
	const keysOf = (node: ts.Expression): string[] => {
		if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node))
			return [node.text];
		if (ts.isParenthesizedExpression(node)) return keysOf(node.expression);
		if (ts.isConditionalExpression(node))
			return [...keysOf(node.whenTrue), ...keysOf(node.whenFalse)];
		if (
			ts.isBinaryExpression(node) &&
			node.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken
		) {
			return keysOf(node.right);
		}
		return [];
	};
	for (const source of modules) {
		if (!source.fileName.startsWith(MOBILE_SRC + sep)) continue;
		const visit = (node: ts.Node) => {
			if (
				ts.isCallExpression(node) &&
				ts.isIdentifier(node.expression) &&
				node.expression.text === "t" &&
				node.arguments[0]
			) {
				for (const key of keysOf(node.arguments[0])) {
					lookups.set(key, source.fileName.slice(MOBILE_ROOT.length));
				}
			}
			forEachChild(node, visit);
		};
		visit(source);
	}
	return lookups;
}

/** Korean the phone's modules write out: source text that is its own key, and
 * words a module shows without a lookup (a demo answer). */
function koreanLiterals(modules: readonly ts.SourceFile[]) {
	const found: { text: string; file: string }[] = [];
	for (const source of modules) {
		const file = relative(MOBILE_ROOT, source.fileName);
		const visit = (node: ts.Node) => {
			if (
				(isStringLiteralLike(node) ||
					ts.isTemplateHead(node) ||
					ts.isTemplateMiddle(node) ||
					ts.isTemplateTail(node)) &&
				KOREAN.test(node.text)
			)
				found.push({ text: node.text, file });
			forEachChild(node, visit);
		};
		visit(source);
	}
	return found;
}

const MODULES = bundledModules();
const PRODUCERS = producers(MODULES);
const LOOKUPS = literalLookups(MODULES);
const listed = (keys: readonly string[]) =>
	keys.map((key) => `  ${key}`).join("\n");

describe("mobile catalog coverage", () => {
	it("reads the modules the phone bundles", () => {
		const files = MODULES.map((source) => source.fileName);
		expect(files).toContain(join(MOBILE_SRC, "main.ts"));
		expect(files).toContain(join(MOBILE_ROOT, "push-service", "apns.mjs"));
		expect(files).toContain(
			join(SHARED_SRC, "lib", "agents", "agentStatusMark.ts"),
		);
		expect(files.some((file) => file.includes(CATALOGS))).toBe(false);
	});

	it("resolves every literal t() key in English", () => {
		const missing = [...LOOKUPS]
			.filter(
				([key]) =>
					(SEMANTIC_ID.test(key) || KOREAN.test(key)) && en[key] === undefined,
			)
			.map(([key, file]) => `${key}  ← ${file}`);
		expect(
			missing,
			`t() keys with no entry in ${SET.root}/en.ts. Add each semantic ID with ${addCommand(SET)}: it lists the ID in ${PENDING_FILE}, so its Korean can follow after merge.\n${listed(missing)}`,
		).toEqual([]);
	});

	it("keeps English and Korean semantic IDs in step", () => {
		const onlyEnglish = untranslated(en, ko, PENDING);
		const onlyKorean = Object.keys(ko).filter(
			(key) => !SEMANTIC_ID.test(key) || en[key] === undefined,
		);
		expect(
			onlyEnglish,
			`English semantic IDs missing from ${SET.root}/ko.ts and not listed in ${PENDING_FILE}. Add each ID to that list and a maintainer translates it after merge (the phone shows the English text until then), or add its Korean to ko.ts.\n${listed(onlyEnglish)}`,
		).toEqual([]);
		expect(
			onlyKorean,
			`ko.ts entries that are not English semantic IDs:\n${listed(onlyKorean)}`,
		).toEqual([]);
	});

	it(`${PENDING_FILE} lists only IDs still waiting for a translation`, () => {
		const stale = stalePending(PENDING, en, [ko]);
		expect(stale, `Remove these entries from ${PENDING_FILE}:\n${listed(stale)}`).toEqual([]);
	});

	it("has a producer for every catalog key", () => {
		const { literals, prefixes } = PRODUCERS;
		const dead = Object.keys(en).filter(
			(key) =>
				!literals.has(key) &&
				!WIRE_KEYS.has(key) &&
				![...prefixes].some((prefix) => key.startsWith(prefix)),
		);
		expect(
			dead,
			`Catalog keys nothing the phone bundles can look up. Delete them from en.ts and ko.ts (${removeCommand(SET)} does it for a semantic ID):\n${listed(dead)}`,
		).toEqual([]);
	});

	it("has no entry that repeats its own non-semantic key", () => {
		const identity = Object.entries(en)
			.filter(([key, value]) => key === value && !SEMANTIC_ID.test(key))
			.map(([key]) => key);
		expect(
			identity,
			`t() already returns the key itself; delete these:\n${listed(identity)}`,
		).toEqual([]);
	});

	it("hedges no Korean particle in brackets", () => {
		const hedged = [
			...Object.entries(ko).map(([key, text]) => ({ text, file: `ko.ts ${key}` })),
			...koreanLiterals(MODULES),
		]
			.filter(({ text }) => hasBracketedParticle(text))
			.map(({ text, file }) => `${text}  ← ${file}`);
		expect(hedged, `${BRACKETED_PARTICLE_FIX}:\n${listed(hedged)}`).toEqual([]);
	});

	it("lists only wire keys the catalog still translates", () => {
		expect([...WIRE_KEYS].filter((key) => en[key] === undefined)).toEqual([]);
	});
});
