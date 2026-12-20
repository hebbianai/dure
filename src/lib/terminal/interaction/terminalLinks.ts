// Links a person can open from plain terminal text: http(s) URLs and file
// paths with an optional line. Detection reads one logical line of the Host's
// viewport frame; routing decides where the link opens from the pane's own
// backend. Kept pure so vitest can drive real terminal output.

import type {
	TerminalRow,
	TerminalTables,
} from "@/contracts/terminalStateProtocol";
import { isMachineLocalUrl } from "@/lib/browser/browserAddress";
import {
	type FileLocationContext,
	hasFileExtension,
	isRootedPath,
	type LocatedFile,
	locatedFile,
} from "@/lib/files/fileLocation";
import type { TerminalCellSpan } from "@/lib/terminal/geometry/terminalCellSpan";
import type { DesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

/** `start` and `end` are UTF-16 offsets into the logical line, end exclusive. */
export type TerminalTextLink =
	| {
			readonly kind: "url";
			readonly url: string;
			readonly start: number;
			readonly end: number;
	  }
	| {
			readonly kind: "path";
			readonly path: string;
			readonly line?: number;
			readonly column?: number;
			readonly start: number;
			readonly end: number;
	  };

/** A link read from the viewport, with the cells it covers: one span for each
 * row it wraps over. */
export interface TerminalViewportLink {
	readonly link: TerminalTextLink;
	readonly spans: readonly TerminalCellSpan[];
}

/** Where an activated link goes. A file opens in the file viewer on the
 * pane's backend, and an address that names the machine an SSH-backed pane
 * runs on opens that Host's page in the Browser: on the backend that serves
 * the Host, or on this computer through a forward of its port. Everything
 * else goes to the operating system. */
export type TerminalLinkDestination =
	| { readonly kind: "external_url"; readonly url: string }
	| {
			readonly kind: "host_browser";
			readonly url: string;
			readonly hostId: string;
	  }
	| { readonly kind: "external_path"; readonly path: string }
	| ({ readonly kind: "file" } & LocatedFile);

const URL_PATTERN = /https?:\/\/[^\s"'`<>]+/gi;
/** Characters that end a path token: whitespace, quotes, angle brackets,
 * pipes and `=` (as in `--config=path`). */
const PATH_BOUNDARY = /[\s"'`<>|=]/;
const TRAILING_PUNCTUATION = ".,;:!?";
const CLOSERS: Readonly<Record<string, string>> = {
	")": "(",
	"]": "[",
	"}": "{",
};
const LEADING_OPENERS = "([{";
/** Letters of another script right after a file's name or line: a Korean or
 * Japanese particle, as in `review.md에` or `src/a.ts:3에서`. */
const PARTICLE = /[A-Za-z0-9)]([^ -~]+)$/;
const MARKDOWN_LINK_SEAM = "](";
/** `path:line[:col]` or the `path(line[,col])` form TypeScript prints. The
 * suffix must end the token or precede another `:` (grep's `path:12:text`). */
const LOCATION_SUFFIX =
	/^(.+?)(?::(\d+)(?::(\d+))?|\((\d+)(?:,\s?(\d+))?\))(?=$|:)/;
const EMAIL = /^[^/\\@]+@[^/\\@]+\.[A-Za-z]+$/;
const SCHEME = /^[A-Za-z][A-Za-z0-9+.-]*:\/\//;

/** The link in `text` that covers the UTF-16 offset `index`, if any. */
export function terminalTextLinkAt(
	text: string,
	index: number,
): TerminalTextLink | null {
	if (index < 0 || index >= text.length) return null;
	for (const match of text.matchAll(URL_PATTERN)) {
		const start = match.index ?? 0;
		const url = match[0].slice(0, trimmedEnd(match[0]));
		if (index >= start && index < start + url.length) {
			return { kind: "url", url, start, end: start + url.length };
		}
	}
	return pathLinkAt(text, index);
}

/** A file path that text names, as `terminalTextLinkAt` finds it. */
export type TextPathLink = Extract<TerminalTextLink, { kind: "path" }>;

/** Every file path `text` names, in order, by the rule a click in a terminal
 * follows; a web address is none. One pass over the text's tokens. */
export function textPathLinks(text: string): TextPathLink[] {
	const urls = Array.from(text.matchAll(URL_PATTERN), (match) => ({
		start: match.index ?? 0,
		end: (match.index ?? 0) + match[0].length,
	}));
	const links: TextPathLink[] = [];
	let tokenStart = 0;
	while (tokenStart < text.length) {
		if (PATH_BOUNDARY.test(text[tokenStart] ?? " ")) {
			tokenStart += 1;
			continue;
		}
		let tokenEnd = tokenStart + 1;
		while (
			tokenEnd < text.length &&
			!PATH_BOUNDARY.test(text[tokenEnd] ?? " ")
		) {
			tokenEnd += 1;
		}
		let first = tokenStart;
		while (first < tokenEnd && LEADING_OPENERS.includes(text[first] ?? "")) {
			first += 1;
		}
		const inUrl = urls.some(
			(url) => url.start < tokenEnd && url.end > tokenStart,
		);
		const link = inUrl || first === tokenEnd ? null : pathLinkAt(text, first);
		if (link?.kind === "path") links.push(link);
		tokenStart = tokenEnd;
	}
	return links;
}

/** Reads the logical line under one viewport cell and returns the link it
 * covers. A cell that carries an OSC 8 hyperlink belongs to that anchor, so
 * plain-text detection never competes with it. */
export function terminalViewportLinkAt(
	rows: readonly TerminalRow[],
	tables: TerminalTables,
	rowIndex: number,
	column: number,
): TerminalViewportLink | null {
	const row = rows[rowIndex];
	if (!row || column < 0) return null;
	let first = rowIndex;
	while (first > 0 && rows[first - 1]?.logicalLineId === row.logicalLineId) {
		first -= 1;
	}
	let text = "";
	let clicked: number | undefined;
	const cells: LineCell[] = [];
	for (let index = first; index < rows.length; index += 1) {
		const current = rows[index];
		if (!current || current.logicalLineId !== row.logicalLineId) break;
		let cellColumn = 0;
		for (const cell of current.cells) {
			const grapheme = tables.graphemes[cell.graphemeIndex];
			if (!grapheme || grapheme.displayWidth === 0) continue;
			if (
				index === rowIndex &&
				column >= cellColumn &&
				column < cellColumn + grapheme.displayWidth
			) {
				if ((tables.styles[cell.styleIndex]?.hyperlinkIndex ?? 0) !== 0) {
					return null;
				}
				clicked = text.length;
			}
			cells.push({
				offset: text.length,
				row: index,
				column: cellColumn,
				width: grapheme.displayWidth,
			});
			text += grapheme.text || " ".repeat(grapheme.displayWidth);
			cellColumn += grapheme.displayWidth;
		}
	}
	const link = clicked === undefined ? null : terminalTextLinkAt(text, clicked);
	return link ? { link, spans: coveredSpans(cells, link) } : null;
}

/** Whether the link modifier is held: Command on macOS, Ctrl on Windows and
 * Linux, without Alt. Shift may be held with it. */
export function isTerminalLinkModifier(
	event: {
		readonly metaKey: boolean;
		readonly ctrlKey: boolean;
		readonly altKey: boolean;
	},
	platform: DesktopPlatform,
): boolean {
	if (event.altKey) return false;
	return platform === "macos"
		? event.metaKey && !event.ctrlKey
		: event.ctrlKey && !event.metaKey;
}

/** Cmd-click on macOS, Ctrl-click on Windows and Linux. Shift may be held to
 * send the link to the operating system instead. */
export function isTerminalLinkGesture(
	event: {
		readonly button: number;
		readonly metaKey: boolean;
		readonly ctrlKey: boolean;
		readonly altKey: boolean;
	},
	platform: DesktopPlatform,
): boolean {
	return event.button === 0 && isTerminalLinkModifier(event, platform);
}

/** Routes one activated link. Shift sends it to the operating system where
 * the operating system can open it: URLs and local files. */
export function terminalLinkDestination(
	link: TerminalTextLink,
	context: FileLocationContext,
	options: { readonly external: boolean },
): TerminalLinkDestination | null {
	if (link.kind === "url") {
		if (!isHttpUrl(link.url)) return null;
		// `localhost` printed on an SSH Host names that Host, not this computer.
		return context.backend.source === "ssh" &&
			!options.external &&
			isMachineLocalUrl(link.url)
			? {
					kind: "host_browser",
					url: link.url,
					hostId: context.backend.hostId,
				}
			: { kind: "external_url", url: link.url };
	}
	const file = locatedFile(link, context);
	if (!file) return null;
	return options.external && context.backend.source === "local"
		? { kind: "external_path", path: file.target.path }
		: { kind: "file", ...file };
}

/** One painted grapheme of a logical line: where its text starts in the line
 * and the viewport cells it fills. */
interface LineCell {
	readonly offset: number;
	readonly row: number;
	readonly column: number;
	readonly width: number;
}

function coveredSpans(
	cells: readonly LineCell[],
	link: TerminalTextLink,
): TerminalCellSpan[] {
	const spans: { row: number; startColumn: number; endColumn: number }[] = [];
	for (const cell of cells) {
		if (cell.offset < link.start || cell.offset >= link.end) continue;
		const last = spans[spans.length - 1];
		if (last?.row === cell.row) {
			last.endColumn = cell.column + cell.width;
		} else {
			spans.push({
				row: cell.row,
				startColumn: cell.column,
				endColumn: cell.column + cell.width,
			});
		}
	}
	return spans;
}

function pathLinkAt(text: string, index: number): TerminalTextLink | null {
	if (PATH_BOUNDARY.test(text[index] ?? " ")) return null;
	let tokenStart = index;
	while (tokenStart > 0 && !PATH_BOUNDARY.test(text[tokenStart - 1] ?? " ")) {
		tokenStart -= 1;
	}
	let tokenEnd = index + 1;
	while (tokenEnd < text.length && !PATH_BOUNDARY.test(text[tokenEnd] ?? " ")) {
		tokenEnd += 1;
	}
	let token = text.slice(tokenStart, tokenEnd);
	// `[text](path)` printed as it was written names two paths.
	const seam = token.indexOf(MARKDOWN_LINK_SEAM);
	if (seam >= 0 && index < tokenStart + seam) {
		token = token.slice(0, seam);
	} else if (seam >= 0) {
		const destination = seam + MARKDOWN_LINK_SEAM.length;
		token = token.slice(destination);
		tokenStart += destination;
	}
	while (token && LEADING_OPENERS.includes(token[0] ?? "")) {
		token = token.slice(1);
		tokenStart += 1;
	}
	token = token.slice(0, trimmedEnd(token));
	const particle = PARTICLE.exec(token)?.[1];
	if (particle) {
		const named = token.slice(0, -particle.length);
		if (LOCATION_SUFFIX.test(named) || hasFileExtension(named)) token = named;
	}
	if (!token) return null;
	const located = LOCATION_SUFFIX.exec(token);
	const path = located ? (located[1] ?? "") : token;
	const lineText = located?.[2] ?? located?.[4];
	const columnText = located?.[3] ?? located?.[5];
	const end = tokenStart + (located ? located[0].length : token.length);
	if (index < tokenStart || index >= end) return null;
	const line = lineText === undefined ? undefined : Number(lineText);
	const column = columnText === undefined ? undefined : Number(columnText);
	if (line === 0 || !looksLikePath(path, line !== undefined)) return null;
	return {
		kind: "path",
		path,
		...(line === undefined ? {} : { line }),
		...(column === undefined || column === 0 ? {} : { column }),
		start: tokenStart,
		end,
	};
}

/** A bare word is not a path. A token with a line suffix needs a folder or a
 * file extension; without one it needs an extension or an explicit root. */
function looksLikePath(path: string, hasLine: boolean): boolean {
	if (!path || SCHEME.test(path) || EMAIL.test(path)) return false;
	const segments = path.split(/[\\/]/).filter(Boolean);
	const last = segments[segments.length - 1];
	if (!last || /^\.+$/.test(last)) return false;
	const extension = hasFileExtension(last);
	if (extension) return true;
	if (hasLine) return segments.length > 1;
	return (
		segments.length > 1 &&
		(isRootedPath(path) ||
			path.startsWith("./") ||
			path.startsWith("../") ||
			path.startsWith("~/"))
	);
}

/** Drops trailing sentence punctuation and closing brackets the link does not
 * open itself, as in `(see src/a.ts:3).` */
function trimmedEnd(text: string): number {
	let end = text.length;
	while (end > 0) {
		const last = text[end - 1] ?? "";
		if (TRAILING_PUNCTUATION.includes(last)) {
			end -= 1;
			continue;
		}
		const opener = CLOSERS[last];
		if (opener) {
			const head = text.slice(0, end);
			if (count(head, opener) < count(head, last)) {
				end -= 1;
				continue;
			}
		}
		break;
	}
	return end;
}

function count(text: string, character: string): number {
	let total = 0;
	for (const current of text) if (current === character) total += 1;
	return total;
}

function isHttpUrl(value: string): boolean {
	try {
		const protocol = new URL(value).protocol;
		return protocol === "http:" || protocol === "https:";
	} catch {
		return false;
	}
}
