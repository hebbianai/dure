// The UI text catalogs as files. English is canonical and split into files
// (the desktop's feature fragments, the phone's one en.ts); every other
// language mirrors each English file. An English ID may go without its
// translations while its app's pending-translations.json lists it: the app
// shows the English text until a maintainer translates it. The coverage gates
// (i18nCoverage, the phone's catalogCoverage) and `pnpm i18n:add` /
// `pnpm i18n:remove` (scripts/i18n.mjs) share this module, so a failure names
// the file the command edits. Node runs it directly, so it imports by
// relative `.ts` path only.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import * as ts from "typescript/ast";
import { SEMANTIC_ID } from "../lib/ui/catalogMessage.ts";
import { LANGUAGES } from "../locales/languages.ts";
import { forEachChild, parseSource } from "../../scripts/lib/typescript-source.mjs";

/** One app's catalogs. Paths are relative to the repository root, with "/". */
export interface CatalogSet {
	/** The directory that holds the catalogs and the pending list. */
	readonly root: string;
	/** Every language beside English. */
	readonly languages: readonly string[];
	/** What picks this app on the command line ("" for the default). */
	readonly option: string;
}

export const DESKTOP_CATALOGS: CatalogSet = {
	root: "src/locales",
	languages: LANGUAGES.map(({ id }) => id).filter((id) => id !== "en"),
	option: "",
};

export const PHONE_CATALOGS: CatalogSet = {
	root: "mobile/src/locales",
	languages: ["ko"],
	option: "--phone",
};

type Catalog = Readonly<Record<string, string>>;

/** The IDs of an app that may lack their translations for now. */
export function pendingFile(set: CatalogSet): string {
	return `${set.root}/pending-translations.json`;
}

/** The command that adds an English entry, as a gate prints it. */
export function addCommand(set: CatalogSet, id = "<id>"): string {
	return ["pnpm i18n:add", set.option, id, '"<English text>"']
		.filter(Boolean)
		.join(" ");
}

/** The command that deletes an ID from every language. */
export function removeCommand(set: CatalogSet, id = "<id>"): string {
	return ["pnpm i18n:remove", set.option, id].filter(Boolean).join(" ");
}

/** The English files: the fragments in `<root>/en/`, else `<root>/en.ts`. */
export function englishFiles(repo: string, set: CatalogSet): string[] {
	const fragments = `${set.root}/en`;
	if (!existsSync(join(repo, fragments))) return [`${set.root}/en.ts`];
	return readdirSync(join(repo, fragments))
		.filter((name) => name.endsWith(".ts"))
		.sort()
		.map((name) => `${fragments}/${name}`);
}

/** A language's copy of an English file, `en` swapped for the language:
 *  src/locales/en/agents.ts → src/locales/zh/agents.ts, and
 *  mobile/src/locales/en.ts → mobile/src/locales/ko.ts. */
export function translationFile(
	set: CatalogSet,
	englishFile: string,
	language: string,
): string {
	const inRoot = englishFile.slice(set.root.length + 1);
	return `${set.root}/${inRoot.replace(/^en(?=[/.])/, language)}`;
}

/** An `"id": "text",` entry of a catalog file and the lines it fills. */
interface CatalogEntry {
	readonly id: string;
	readonly indent: string;
	/** Where its first line starts. */
	readonly start: number;
	/** Where its text ends, before any comma. */
	readonly textEnd: number;
	/** After its comma and the end of its last line. */
	readonly end: number;
}

/** What follows an entry on its last line: its comma and a comment. */
const ENTRY_TAIL =
	/^[ \t]*,?[ \t]*(?:\/\/[^\r\n]*|\/\*[^\r\n]*?\*\/[ \t]*)?(?:\r?\n|$)/;

/** The entries a catalog file writes out, in order, and the JSON modules it
 *  spreads in (en/app.ts takes the quit dialog's English from src-tauri). */
function parseCatalog(text: string): {
	entries: CatalogEntry[];
	jsonSpreads: string[];
} {
	const source = parseSource("catalog.ts", text);
	const entries: CatalogEntry[] = [];
	const jsonImports = new Map<string, string>();
	const spreads: string[] = [];
	const visit = (node: ts.Node): void => {
		if (
			ts.isImportDeclaration(node) &&
			node.importClause?.name &&
			ts.isStringLiteral(node.moduleSpecifier) &&
			node.moduleSpecifier.text.endsWith(".json")
		) {
			jsonImports.set(node.importClause.name.text, node.moduleSpecifier.text);
		}
		if (!ts.isObjectLiteralExpression(node)) {
			forEachChild(node, visit);
			return;
		}
		for (const property of node.properties) {
			if (
				ts.isSpreadAssignment(property) &&
				ts.isIdentifier(property.expression)
			) {
				spreads.push(property.expression.text);
			}
			if (!ts.isPropertyAssignment(property)) continue;
			if (!ts.isStringLiteral(property.name)) continue;
			const from = property.getStart(source);
			const start = text.lastIndexOf("\n", from - 1) + 1;
			const textEnd = property.getEnd();
			const tail = ENTRY_TAIL.exec(text.slice(textEnd));
			const indent = text.slice(start, from);
			if (!tail || !/^[ \t]*$/.test(indent)) {
				throw new Error(
					`${property.name.text} shares its line with other code; give each entry a line of its own`,
				);
			}
			entries.push({
				id: property.name.text,
				indent,
				start,
				textEnd,
				end: textEnd + tail[0].length,
			});
		}
	};
	visit(source);
	const jsonSpreads = spreads.flatMap((name) => jsonImports.get(name) ?? []);
	return { entries, jsonSpreads };
}

/** The IDs a catalog file writes out, in order. */
export function catalogIds(text: string): string[] {
	return parseCatalog(text).entries.map(({ id }) => id);
}

/** Runs a step on one catalog file, naming the file in its error. */
export function inCatalogFile<T>(file: string, step: () => T): T {
	try {
		return step();
	} catch (error) {
		const message = error instanceof Error ? error.message : String(error);
		throw new Error(`${file}: ${message}`);
	}
}

/** Each English file and its IDs: the ones it writes out, in order, then the
 *  ones it spreads in from JSON. */
export function readEnglishIds(
	repo: string,
	set: CatalogSet,
): Map<string, string[]> {
	return new Map(
		englishFiles(repo, set).map((file) => [
			file,
			inCatalogFile(file, () => {
				const { entries, jsonSpreads } = parseCatalog(
					readFileSync(join(repo, file), "utf8"),
				);
				const spread = jsonSpreads.flatMap((module) =>
					Object.keys(
						JSON.parse(readFileSync(join(repo, dirname(file), module), "utf8")),
					),
				);
				return [...entries.map(({ id }) => id), ...spread];
			}),
		]),
	);
}

function sharedSegments(left: string, right: string): number {
	const a = left.split(".");
	const b = right.split(".");
	let shared = 0;
	while (shared < a.length && shared < b.length && a[shared] === b[shared]) {
		shared += 1;
	}
	return shared;
}

/** Where a new ID goes: after the last of the entries that share the most
 *  leading segments with it, in the file that holds most of those. Nowhere
 *  when no entry shares even its first segment. */
export function placeFor(
	id: string,
	files: ReadonlyMap<string, readonly string[]>,
): { file: string; after: string } | undefined {
	let best = 0;
	for (const ids of files.values()) {
		for (const other of ids) best = Math.max(best, sharedSegments(id, other));
	}
	if (best === 0) return undefined;
	let place: { file: string; after: string; count: number } | undefined;
	for (const [file, ids] of files) {
		const near = ids.filter((other) => sharedSegments(id, other) === best);
		if (near.length > (place?.count ?? 0)) {
			place = { file, after: near[near.length - 1], count: near.length };
		}
	}
	return place && { file: place.file, after: place.after };
}

/** The English file that holds an ID, or the one it belongs in. */
export function englishFileFor(
	id: string,
	files: ReadonlyMap<string, readonly string[]>,
): string | undefined {
	for (const [file, ids] of files) if (ids.includes(id)) return file;
	return placeFor(id, files)?.file;
}

/** A catalog file's text with an entry added after `after`'s, or last. */
export function withEntry(
	text: string,
	id: string,
	value: string,
	after?: string,
): string {
	const entries = parseCatalog(text).entries;
	const anchor =
		entries.find((entry) => entry.id === after) ?? entries[entries.length - 1];
	if (!anchor) throw new Error("The file has no entry to add beside");
	const line = `${anchor.indent}${JSON.stringify(id)}: ${JSON.stringify(value)},\n`;
	const anchorText = text.slice(anchor.start, anchor.textEnd);
	const between = text.slice(anchor.textEnd, anchor.end);
	const comma = between.includes(",") ? between : `,${between}`;
	const newline = comma.endsWith("\n") ? "" : "\n";
	return `${text.slice(0, anchor.start)}${anchorText}${comma}${newline}${line}${text.slice(anchor.end)}`;
}

/** A catalog file's text without an ID's entry. */
export function withoutEntry(text: string, id: string): string {
	const entry = parseCatalog(text).entries.find((candidate) => candidate.id === id);
	return entry ? text.slice(0, entry.start) + text.slice(entry.end) : text;
}

/** The IDs an app lists as waiting for their translations. */
export function readPending(repo: string, set: CatalogSet): string[] {
	const file = pendingFile(set);
	const path = join(repo, file);
	if (!existsSync(path)) return [];
	const ids: unknown = JSON.parse(readFileSync(path, "utf8"));
	if (!Array.isArray(ids) || !ids.every((id) => typeof id === "string")) {
		throw new Error(`${file} must be a JSON array of IDs`);
	}
	return ids;
}

/** The text of a pending list: each ID once, sorted. */
export function pendingText(ids: Iterable<string>): string {
	return `${JSON.stringify([...new Set(ids)].sort(), null, 2)}\n`;
}

/** The English IDs a translation lacks that the pending list does not
 *  excuse. */
export function untranslated(
	english: Catalog,
	translation: Catalog,
	pending: readonly string[],
): string[] {
	const waiting = new Set(pending);
	return Object.keys(english).filter(
		(id) =>
			SEMANTIC_ID.test(id) && translation[id] === undefined && !waiting.has(id),
	);
}

/** Pending entries that should go: one listed twice, one that is no
 *  semantic ID, one no English entry has, or one every language has
 *  translated. */
export function stalePending(
	pending: readonly string[],
	english: Catalog,
	translations: readonly Catalog[],
): string[] {
	const seen = new Set<string>();
	const stale: string[] = [];
	for (const id of pending) {
		if (seen.has(id)) stale.push(`${id}: listed twice`);
		else if (!SEMANTIC_ID.test(id)) stale.push(`${id}: not a semantic ID`);
		else if (english[id] === undefined) stale.push(`${id}: no English entry`);
		else if (translations.every((catalog) => catalog[id] !== undefined)) {
			stale.push(`${id}: every language has it`);
		}
		seen.add(id);
	}
	return stale;
}
