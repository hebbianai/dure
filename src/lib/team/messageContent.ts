// The one parser for a team message body (#1286 design v2, section 12).
// Teammates' and agents' text is untrusted: it becomes a small typed tree,
// never HTML. The subset is what chat needs: paragraphs and line breaks,
// headings, strong, emphasis, strikethrough, inline code, fenced code,
// quotes, lists, tables, rules, links and mentions (#3014). Links survive
// only for https, http and mailto. A bracketed link to what reads as a
// file is a link to that file (#2908), which only Dure's file viewer
// opens; anything else stays the text it was.
// The tree never leaves the client that reads it: each client parses the
// body it receives. The hostile inputs and the tree each one gives are in
// crates/dure-app/team/testdata/content-v1.json.

import { fileLocationFromHref, isOnAnotherShare, readsAsFile } from "@/lib/files/fileLocation";

export type ContentInline =
	| { type: "text"; text: string }
	| { type: "strong"; children: ContentInline[] }
	| { type: "emphasis"; children: ContentInline[] }
	| { type: "strike"; children: ContentInline[] }
	| { type: "code"; text: string }
	| { type: "link"; href: string; children: ContentInline[] }
	/** A link to a file on its author's computer: the destination as written
	 * (`src/app.ts:12`, `~/notes.md#L4`), which `fileLocationFromHref` reads.
	 * Never an `href`: the window goes nowhere for it. */
	| { type: "file_link"; file: string; children: ContentInline[] }
	| { type: "mention"; handle: string }
	| { type: "break" };

/** Only an item with a quote needs blocks. Ordinary items keep their inlines. */
type ListItem = ContentInline[] | { blocks: ContentBlock[] };

export type ContentBlock =
	| { type: "paragraph"; children: ContentInline[] }
	/** A `#` to `######` heading, its level as written. */
	| { type: "heading"; level: number; children: ContentInline[] }
	| { type: "code_block"; language?: string; text: string }
	| { type: "quote"; children: ContentBlock[] }
	| {
			type: "list";
			ordered: boolean;
			start?: number;
			items: ListItem[];
	  }
	/** A table: its header's cells, each column's alignment (null where
	 * none is asked), and its rows, each as wide as the header. */
	| {
			type: "table";
			align: ("left" | "center" | "right" | null)[];
			head: ContentInline[][];
			rows: ContentInline[][][];
	  }
	| { type: "rule" };

/** How deep strong, emphasis and links may nest; deeper markers are text. */
const MAX_INLINE_DEPTH = 6;

const LINK_SCHEME = /^(?:https?:\/\/[^\s/]|mailto:[^\s@/]+@[^\s@]+$)/i;
/** The longest address that becomes a link; a longer one stays text. */
const MAX_LINK = 2048;
/** Sticky: reject a third slash before scanning the rest of a web address. */
const BARE_LINK = /(?:https?:\/\/(?!\/)|mailto:)[^\s<>]+/iy;
const HANDLE = /^[A-Za-z0-9](?:[A-Za-z0-9._-]{0,62}[A-Za-z0-9])?/;
const MAX_HANDLE = 64;
/** A fence: three or more backticks or tildes, then its info string. */
const FENCE = /^( {0,3})(`{3,}|~{3,})(.*)$/;
const LANGUAGE = /^[A-Za-z0-9_+#.-]{1,32}$/;
const BULLET = /^ {0,3}[-*+] +(.*)$/;
const ORDERED = /^ {0,3}(\d{1,9})[.)] +(.*)$/;
const QUOTE = /^ {0,3}>/;
/** Quotes drawn inside each other; a deeper one joins the innermost. It also
 * bounds how often lists and quotes re-enter the block parser. */
const MAX_QUOTE_DEPTH = 2;
/** An item that starts with a comparison (`>50%`, `>= 3`), not a quote. */
const COMPARISON = /^>[\d=]/;
/** A quote under a list item, however far it is indented. */
const LISTED_QUOTE = /^[ \t]+>/;
/** The same after a blank line, where one space no longer reaches the item. */
const LOOSE_LISTED_QUOTE = /^(?: {2,}|\t[ \t]*)>/;
/** At most six marks, then a space or the end of the line: `#hashtag` and
 * `#5` stay text, and so does a line of a thousand marks. */
const HEADING = /^ {0,3}(#{1,6})(?=[ \t]|$)/;
/** The widest table; a wider one stays the text it was. */
const MAX_TABLE_COLUMNS = 64;
/** What a table's second line holds: pipes, colons, dashes and spaces. */
const DELIMITER_ROW = /^[ \t|:-]+$/;
const DELIMITER_CELL = /^:?-+:?$/;
const ESCAPABLE = "\\`*_[]()@>#-+.!~|";
const WORD = /[\p{L}\p{N}_]/u;

/** Whether a link may point here: the web, or a mail address. */
export function isAllowedLink(href: string): boolean {
	return LINK_SCHEME.test(href);
}

/** Whether a bracketed link's destination names a file: one the agent's
 * Chat reads as a file, written as a path among the words is (`app.ts`,
 * `src/app:3`, `~/notes`), so `[x](/settings)` and `[i](x)` stay text. A
 * network share is never one: the body says nothing of the folder it was
 * written in. */
function isFileLink(destination: string): boolean {
	const location = fileLocationFromHref(destination);
	return location !== null && readsAsFile(location) && !isOnAnotherShare(location.path);
}

export function parseMessageContent(body: string): ContentBlock[] {
	return parseBlocks(body.replace(/\r\n?/g, "\n").split("\n"), MAX_QUOTE_DEPTH);
}

/** A message's last paragraph apart from what it says before: with files, the
 * question stands under them, right above its choices (#4479). A message that
 * ends with anything else, such as a list, a table or a code block, stays
 * whole above its files. */
export function questionApart(body: string): { words: string; question: string } {
	const text = body.replace(/\r\n?/g, "\n").trimEnd();
	const gap = [...text.matchAll(/\n[ \t]*\n/g)].pop();
	const at = gap ? gap.index + gap[0].length : 0;
	const words = text.slice(0, gap?.index ?? 0);
	const question = text.slice(at);
	const [last, ...others] = parseMessageContent(question);
	// Cut apart it must read as it did whole: a blank line can stand inside a
	// code block or a list.
	const apart = last?.type === "paragraph" && others.length === 0 && !/^[ \t]/.test(question) &&
		JSON.stringify([...parseMessageContent(words), last]) === JSON.stringify(parseMessageContent(text));
	return apart ? { words, question } : { words: body, question: "" };
}

/** `depth` is how many more quotes may be drawn inside these lines. */
function parseBlocks(lines: readonly string[], depth: number): ContentBlock[] {
	const blocks: ContentBlock[] = [];
	let index = 0;
	while (index < lines.length) {
		const line = lines[index];
		if (line.trim() === "") {
			index += 1;
			continue;
		}
		const fence = fenceOf(line);
		if (fence) {
			// An unclosed fence runs to the end: an agent cut off mid-block
			// still shows its code as code.
			const text: string[] = [];
			index += 1;
			while (index < lines.length && !closesFence(lines[index], fence.marker)) {
				text.push(unindented(lines[index], fence.indent));
				index += 1;
			}
			index += 1;
			blocks.push({
				type: "code_block",
				...(fence.language ? { language: fence.language } : {}),
				text: text.join("\n"),
			});
			continue;
		}
		const heading = headingOf(line);
		if (heading) {
			blocks.push({ type: "heading", level: heading.level, children: parseInlines(heading.text) });
			index += 1;
			continue;
		}
		if (isRule(line)) {
			blocks.push({ type: "rule" });
			index += 1;
			continue;
		}
		const table = tableAt(lines, index);
		if (table) {
			blocks.push(table.block);
			index = table.end;
			continue;
		}
		if (QUOTE.test(line)) {
			const quoted: string[] = [];
			while (index < lines.length && QUOTE.test(lines[index])) quoted.push(lines[index++]);
			blocks.push(...quoteBlocks(quoted, depth));
			continue;
		}
		const ordered = ORDERED.exec(line);
		if (ordered || BULLET.test(line)) {
			const pattern = ordered ? ORDERED : BULLET;
			const items: ItemLine[][] = [];
			// A fence indented past a block's reach is the item's text, and so
			// is each line in it, also one that starts with `>`.
			let fenced: string | undefined;
			while (index < lines.length) {
				const next = lines[index];
				const match = pattern.exec(next);
				// `- - -` is a rule, not an item.
				if (match && !isRule(next)) {
					const text = match[ordered ? 2 : 1];
					items.push([{ text, quoted: QUOTE.test(text) && !COMPARISON.test(text) }]);
					fenced = undefined;
				} else if (fenced === undefined && LISTED_QUOTE.test(next)) {
					items[items.length - 1].push({ text: next.trimStart(), quoted: true });
				} else if ((next[0] === " " || next[0] === "\t") && !startsBlock(lines, index)) {
					const text = trimSpaces(next);
					items[items.length - 1].push({ text, quoted: false });
					if (fenced === undefined) fenced = fenceOf(text)?.marker;
					else if (closesFence(text, fenced)) fenced = undefined;
				} else if (next.trim() === "" && LOOSE_LISTED_QUOTE.test(lines[index + 1] ?? "")) {
					items[items.length - 1].push({ text: "", quoted: false });
				} else break;
				index += 1;
			}
			const start = ordered ? Number(ordered[1]) : 1;
			blocks.push({
				type: "list",
				ordered: Boolean(ordered),
				...(start !== 1 ? { start } : {}),
				items: items.map((item) => parseListItem(item, depth)),
			});
			continue;
		}
		const paragraph: string[] = [];
		while (index < lines.length && !startsBlock(lines, index)) {
			paragraph.push(lines[index]);
			index += 1;
		}
		blocks.push(paragraphBlock(paragraph));
	}
	return blocks;
}

function paragraphBlock(lines: readonly string[]): ContentBlock {
	return { type: "paragraph", children: parseInlines(lines.join("\n")) };
}

/** Take up to `limit` marks off a quoted line, walking the prefix once even
 * for thousands. Indentation after the last mark's optional space stays for
 * the block it introduces. */
function unquoted(line: string, limit = Infinity): string {
	let at = 0;
	for (let depth = 0; depth < limit; depth += 1) {
		let mark = at;
		while (line[mark] === " " || line[mark] === "\t") mark += 1;
		if (line[mark] !== ">") break;
		at = mark + 1;
		if (line[at] === " ") at += 1;
	}
	return line.slice(at);
}

/** The quote these lines are. A quote inside it is a quote of its own, so an
 * answer stays apart from the words it answers. Past the last level the lines
 * lose every mark and join the quote they are in. */
function quoteBlocks(lines: readonly string[], depth: number): ContentBlock[] {
	if (depth === 0) return parseBlocks(lines.map((line) => unquoted(line)), 0);
	return [{ type: "quote", children: parseBlocks(lines.map((line) => unquoted(line, 1)), depth - 1) }];
}

/** A list item's line, and whether it belongs to a quote. */
type ItemLine = { text: string; quoted: boolean };

function parseListItem(lines: readonly ItemLine[], depth: number): ListItem {
	if (depth === 0 || !lines.some((line) => line.quoted)) {
		const text = lines.map((line, index) => (index > 0 && line.quoted ? unquoted(line.text) : line.text));
		return parseInlines(text.join("\n"));
	}
	const blocks: ContentBlock[] = [];
	for (let index = 0; index < lines.length;) {
		const { quoted } = lines[index];
		const run: string[] = [];
		while (index < lines.length && lines[index].quoted === quoted) run.push(lines[index++].text);
		if (quoted) blocks.push(...quoteBlocks(run, depth));
		else {
			// A blank line only sets a quote apart.
			const words = run.filter((text) => text !== "");
			if (words.length > 0) blocks.push(paragraphBlock(words));
		}
	}
	return { blocks };
}

/** Whether the line at `index` ends a paragraph: a blank line, or the
 * start of another block. A table's two first lines start one, so a table
 * may follow a paragraph's last line. */
function startsBlock(lines: readonly string[], index: number): boolean {
	return endsTable(lines[index]) || tableHead(lines, index) !== undefined;
}

/** Whether `line` ends a table's rows: a blank line, or the start of any
 * block but another table. */
function endsTable(line: string): boolean {
	return (
		line.trim() === "" ||
		fenceOf(line) !== undefined ||
		QUOTE.test(line) ||
		BULLET.test(line) ||
		ORDERED.test(line) ||
		HEADING.test(line) ||
		isRule(line)
	);
}

/** The fence a line opens: its marks, how far it is indented, and the
 * language its info string names first. After backticks the info string
 * holds no backtick, which tells a fence from a line of inline code. */
function fenceOf(line: string): { indent: number; marker: string; language?: string } | undefined {
	const fence = FENCE.exec(line);
	if (!fence) return undefined;
	const [, indent, marker, info] = fence;
	if (marker[0] === "`" && info.includes("`")) return undefined;
	const word = trimSpaces(info).split(/[ \t]/, 1)[0];
	return { indent: indent.length, marker, ...(LANGUAGE.test(word) ? { language: word } : {}) };
}

/** Whether `line` closes a fence of `marker`: at least as many of its
 * marks and nothing else, after at most three spaces. A ```` ```python ````
 * line inside the block is its content. */
function closesFence(line: string, marker: string): boolean {
	let at = 0;
	while (at < 3 && line[at] === " ") at += 1;
	let marks = 0;
	while (line[at + marks] === marker[0]) marks += 1;
	return marks >= marker.length && trimSpaces(line.slice(at + marks)) === "";
}

/** A code line without the spaces its fence was indented by, as far as it
 * has them. */
function unindented(line: string, indent: number): string {
	let at = 0;
	while (at < indent && line[at] === " ") at += 1;
	return line.slice(at);
}

/** A heading's level and its words, without the marks that may close it
 * (`## Title ##`). Read in one pass: no pattern looks for the closing
 * marks. */
function headingOf(line: string): { level: number; text: string } | undefined {
	const marks = HEADING.exec(line);
	if (!marks) return undefined;
	let text = trimSpaces(line.slice(marks[0].length));
	let end = text.length;
	while (end > 0 && text[end - 1] === "#") end -= 1;
	if (end === 0) text = "";
	else if (end < text.length && (text[end - 1] === " " || text[end - 1] === "\t")) text = trimSpaces(text.slice(0, end));
	return { level: marks[1].length, text };
}

/** Three or more of one of `-`, `*` and `_`, spaces between them allowed,
 * after at most three spaces. */
function isRule(line: string): boolean {
	let at = 0;
	while (at < 3 && line[at] === " ") at += 1;
	const mark = line[at];
	if (mark !== "-" && mark !== "*" && mark !== "_") return false;
	let marks = 0;
	for (; at < line.length; at += 1) {
		if (line[at] === mark) marks += 1;
		else if (line[at] !== " " && line[at] !== "\t") return false;
	}
	return marks >= 3;
}

type TableBlock = Extract<ContentBlock, { type: "table" }>;

/** The alignment each column's delimiter asks for, when `line` is a
 * table's second line as wide as its first: a pipe, and in each cell
 * dashes with an optional colon at either end. */
function delimiterRow(line: string | undefined, columns: number): TableBlock["align"] | undefined {
	if (line === undefined || !line.includes("|") || !DELIMITER_ROW.test(line)) return undefined;
	const cells = splitRow(line);
	if (cells.length !== columns || !cells.every((cell) => DELIMITER_CELL.test(cell))) return undefined;
	return cells.map((cell) => {
		const left = cell.startsWith(":");
		const right = cell.endsWith(":");
		return left && right ? "center" : right ? "right" : left ? "left" : null;
	});
}

/** A table's header and alignment, when one starts at `index`: a row with
 * a pipe, then a delimiter row of as many cells, at most the widest
 * table. */
function tableHead(
	lines: readonly string[],
	index: number,
): { cells: string[]; align: TableBlock["align"] } | undefined {
	const line = lines[index];
	const next = lines[index + 1];
	// The cheap test first: most lines are no table's second line.
	if (!line.includes("|") || next === undefined || !next.includes("|") || !DELIMITER_ROW.test(next)) return undefined;
	const cells = splitRow(line);
	if (cells.length === 0 || cells.length > MAX_TABLE_COLUMNS) return undefined;
	const align = delimiterRow(next, cells.length);
	return align && { cells, align };
}

/** A table and the line after it. Its rows run to a blank line or another
 * block; a row with fewer cells than the header gets empty ones, and cells
 * past the header's are left out, as GitHub reads a table. */
function tableAt(
	lines: readonly string[],
	index: number,
): { block: TableBlock; end: number } | undefined {
	const head = tableHead(lines, index);
	if (!head) return undefined;
	const columns = head.cells.length;
	const rows: ContentInline[][][] = [];
	let end = index + 2;
	while (end < lines.length && !endsTable(lines[end])) {
		const cells = splitRow(lines[end]);
		rows.push(Array.from({ length: columns }, (_, column) => parseInlines(cells[column] ?? "")));
		end += 1;
	}
	return {
		block: { type: "table", align: head.align, head: head.cells.map(parseInlines), rows },
		end,
	};
}

/** A row's cells, split at each pipe a backslash does not escape, with the
 * pipes at either end left out. `\|` becomes a `|` of its cell, in code
 * too; any other escape stays for the cell's own reading. */
function splitRow(row: string): string[] {
	const line = trimSpaces(row);
	const cells: string[] = [];
	let cell = "";
	let endsWithPipe = false;
	for (let at = 0; at < line.length; at += 1) {
		const char = line[at];
		endsWithPipe = false;
		if (char === "\\" && at + 1 < line.length) {
			cell += line[at + 1] === "|" ? "|" : char + line[at + 1];
			at += 1;
		} else if (char === "|") {
			cells.push(trimSpaces(cell));
			cell = "";
			endsWithPipe = true;
		} else {
			cell += char;
		}
	}
	const last = trimSpaces(cell);
	if (!endsWithPipe || last !== "") cells.push(last);
	if (line.startsWith("|") && cells[0] === "") cells.shift();
	return cells;
}

/** `text` without spaces and tabs at either end. */
function trimSpaces(text: string): string {
	let start = 0;
	let end = text.length;
	while (start < end && (text[start] === " " || text[start] === "\t")) start += 1;
	while (end > start && (text[end - 1] === " " || text[end - 1] === "\t")) end -= 1;
	return text.slice(start, end);
}

/** Every handle the tree mentions, read the same way for every reader. */
export function mentionedHandles(blocks: readonly ContentBlock[]): Set<string> {
	const handles = new Set<string>();
	const inlines = (nodes: readonly ContentInline[]) => {
		for (const node of nodes) {
			if (node.type === "mention") handles.add(node.handle);
			else if (node.type === "strong" || node.type === "emphasis" || node.type === "strike")
				inlines(node.children);
		}
	};
	const visit = (list: readonly ContentBlock[]) => {
		for (const block of list) {
			if (block.type === "paragraph" || block.type === "heading") inlines(block.children);
			else if (block.type === "list") {
				for (const item of block.items) {
					if (Array.isArray(item)) inlines(item);
					else visit(item.blocks);
				}
			} else if (block.type === "quote") visit(block.children);
			else if (block.type === "table") {
				block.head.forEach(inlines);
				for (const row of block.rows) row.forEach(inlines);
			}
		}
	};
	visit(blocks);
	return handles;
}

/** Characters a one-line preview leaves out: controls, and the marks that
 * reorder or hide the text around them (bidirectional embeddings, overrides
 * and isolates, zero-width characters, line and paragraph separators). */
const UNSHOWN = /[\p{Cc}\u061c\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff]/gu;
/** The longest preview, in characters. */
const PREVIEW_MAX = 160;

/** The first line of a message with words in it, as plain text: the body
 * read by the one parser the view reads it with, its markup taken away and
 * mentions kept as `@handle`, at most `max` characters. Empty when no line
 * has words. */
export function messagePreview(body: string, max = PREVIEW_MAX): string {
	for (const line of plainLines(parseMessageContent(body))) {
		const shown = line.replace(/\s/g, " ").replace(UNSHOWN, "").replace(/ +/g, " ").trim();
		if (!shown) continue;
		const chars = [...shown];
		return chars.length > max ? `${chars.slice(0, max - 1).join("").trimEnd()}…` : shown;
	}
	return "";
}

function plainLines(blocks: readonly ContentBlock[]): string[] {
	return blocks.flatMap(blockLines);
}

function blockLines(block: ContentBlock): string[] {
	switch (block.type) {
		case "quote":
			return plainLines(block.children);
		case "code_block":
			return block.text.split("\n");
		case "list":
			return block.items.flatMap((item) =>
				Array.isArray(item) ? plainInline(item).split("\n") : plainLines(item.blocks),
			);
		case "table":
			// A row reads as its cells with a dot between them.
			return [block.head, ...block.rows].map((row) => row.map(plainInline).join(" · "));
		case "rule":
			return [];
		default:
			return plainInline(block.children).split("\n");
	}
}

function plainInline(nodes: readonly ContentInline[]): string {
	return nodes
		.map((node) => {
			switch (node.type) {
				case "text":
				case "code":
					return node.text;
				case "mention":
					return `@${node.handle}`;
				case "break":
					return "\n";
				default:
					return plainInline(node.children);
			}
		})
		.join("");
}

function parseInlines(text: string): ContentInline[] {
	return new InlineParser(text).run(0, text.length, 0);
}

type Delimiter = "**" | "~~" | "*" | "_";

const DELIMITED = { "**": "strong", "~~": "strike", "*": "emphasis", _: "emphasis" } as const;

/** Inline markup over one paragraph. Each search for a closing marker that
 * fails is remembered, so a body full of openers is still read in one
 * pass. */
class InlineParser {
	private readonly unclosed = new Map<string, number>();
	private readonly text: string;
	// Even nested runs visit positions in order. Remember the full boundaries
	// and clip them to the current run only when using them.
	private lineEnd = 0;
	private bareEnd = 0;

	constructor(text: string) {
		this.text = text;
	}

	run(from: number, to: number, depth: number): ContentInline[] {
		const out: ContentInline[] = [];
		const text = this.text;
		let plain = "";
		const flush = () => {
			if (plain) pushText(out, plain);
			plain = "";
		};
		let index = from;
		while (index < to) {
			const char = text[index];
			if (char === "\\" && index + 1 < to && ESCAPABLE.includes(text[index + 1])) {
				plain += text[index + 1];
				index += 2;
				continue;
			}
			if (char === "\n") {
				flush();
				out.push({ type: "break" });
				index += 1;
				continue;
			}
			if (char === "`") {
				// Code runs from a run of backticks to the next run as long,
				// on its line; a run with none stays the text it is.
				let ticks = 1;
				while (index + ticks < to && text[index + ticks] === "`") ticks += 1;
				if (index >= this.lineEnd) {
					const newline = text.indexOf("\n", index);
					this.lineEnd = newline < 0 ? text.length : newline;
				}
				const end = Math.min(to, this.lineEnd);
				const run = "`".repeat(ticks);
				const close = this.find(run, index + ticks, end, (at) => text[at - 1] !== "`" && text[at + ticks] !== "`");
				flush();
				if (close >= 0) {
					out.push({ type: "code", text: codeSpan(text.slice(index + ticks, close)) });
					index = close + ticks;
				} else {
					pushText(out, run);
					index += ticks;
				}
				continue;
			}
			if (depth < MAX_INLINE_DEPTH) {
				const delimiter = this.opener(index, to);
				if (delimiter) {
					const close = this.closer(delimiter, index + delimiter.length, to);
					if (close >= 0) {
						flush();
						out.push({
							type: DELIMITED[delimiter],
							children: this.run(index + delimiter.length, close, depth + 1),
						});
						index = close + delimiter.length;
						continue;
					}
				}
				if (char === "[") {
					const link = this.link(index, to, depth);
					if (link) {
						flush();
						out.push(link.node);
						index = link.end;
						continue;
					}
				}
			}
			if ((char === "h" || char === "H" || char === "m" || char === "M") && !WORD.test(text[index - 1] ?? " ")) {
				const bare = this.bareLink(index, to);
				if (bare) {
					flush();
					out.push({ type: "link", href: bare, children: [{ type: "text", text: bare }] });
					index += bare.length;
					continue;
				}
			}
			if (char === "@" && !isHandleNeighbour(text[index - 1])) {
				const handle = HANDLE.exec(
					text.slice(index + 1, Math.min(to, index + 1 + MAX_HANDLE)),
				)?.[0];
				if (handle) {
					flush();
					out.push({ type: "mention", handle });
					index += 1 + handle.length;
					continue;
				}
			}
			plain += char;
			index += 1;
		}
		flush();
		return out;
	}

	/** The marker that opens here, if one may: a closer must follow, an
	 * underscore inside a word (`snake_case`) is a letter, and strikethrough
	 * is two tildes, never one or three. */
	private opener(index: number, to: number): Delimiter | undefined {
		const text = this.text;
		const delimiter: Delimiter | undefined = text.startsWith("**", index)
			? "**"
			: text.startsWith("~~", index)
				? "~~"
				: text[index] === "*"
					? "*"
					: text[index] === "_"
						? "_"
						: undefined;
		if (!delimiter) return undefined;
		const next = text[index + delimiter.length];
		if (index + delimiter.length >= to || next === undefined || /\s/.test(next)) return undefined;
		// `__init__` is a name: two underscores are never a marker.
		if (delimiter === "_" && (next === "_" || WORD.test(text[index - 1] ?? " "))) return undefined;
		if (delimiter === "~~" && (next === "~" || text[index - 1] === "~")) return undefined;
		return delimiter;
	}

	private closer(delimiter: Delimiter, from: number, to: number): number {
		const text = this.text;
		return this.find(delimiter, from, to, (at) => {
			if (at === from || /\s/.test(text[at - 1])) return false;
			if (delimiter === "*" && (text[at + 1] === "*" || text[at - 1] === "*"))
				return false;
			if (delimiter === "~~" && (text[at + 2] === "~" || text[at - 1] === "~")) return false;
			if (delimiter === "_" && (text[at - 1] === "_" || WORD.test(text[at + 1] ?? " "))) return false;
			return true;
		});
	}

	private link(index: number, to: number, depth: number): { node: ContentInline; end: number } | undefined {
		const text = this.text;
		const close = this.find("]", index + 1, to, always);
		if (
			close <= index + 1 ||
			text[close + 1] !== "(" ||
			text.slice(index + 1, close).includes("[")
		)
			return undefined;
		const end = linkEnd(text, close + 2, to);
		if (end < 0) return undefined;
		const href = text.slice(close + 2, end);
		if (!href || /\s/.test(href)) return undefined;
		const web = isAllowedLink(href);
		if (!web && !isFileLink(href)) return undefined;
		const children = this.linkText(index + 1, close, depth + 1);
		return {
			node: web ? { type: "link", href, children } : { type: "file_link", file: href, children },
			end: end + 1,
		};
	}

	/** Bare addresses stop at whitespace or an angle bracket. Reuse that
	 * boundary even when only a later address fits the length limit. */
	private bareLink(index: number, to: number): string | undefined {
		if (index >= this.bareEnd) {
			BARE_LINK.lastIndex = index;
			if (!BARE_LINK.test(this.text)) return undefined;
			this.bareEnd = BARE_LINK.lastIndex;
		}
		const end = Math.min(to, this.bareEnd);
		if (end - index > MAX_LINK) return undefined;
		const match = this.text.slice(index, end);
		// A start inside a cached run hasn't had its scheme checked yet.
		if (!isAllowedLink(match)) return undefined;
		let link = match.replace(/[.,;:!?'"*_~]+$/, "");
		if (link.endsWith(")")) {
			let unmatched = count(link, ")") - count(link, "(");
			while (unmatched > 0 && link.endsWith(")")) {
				link = link.slice(0, -1);
				unmatched -= 1;
			}
		}
		return link === match || isAllowedLink(link) ? link : undefined;
	}

	/** A link's words: markup, never another link or a mention. */
	private linkText(from: number, to: number, depth: number): ContentInline[] {
		return flattenLinks(this.run(from, to, depth));
	}

	/** The first `needle` in `[from, to)` that `accept` takes, or -1. A
	 * failed search is remembered for the rest of this range: `accept` only
	 * ever takes fewer places the later a search starts. */
	private find(needle: string, from: number, to: number, accept: (at: number) => boolean): number {
		const key = `${needle}\u0000${to}`;
		const failedFrom = this.unclosed.get(key);
		if (failedFrom !== undefined && from >= failedFrom) return -1;
		let at = this.text.indexOf(needle, from);
		while (at >= 0 && at + needle.length <= to) {
			if (accept(at)) return at;
			at = this.text.indexOf(needle, at + 1);
		}
		this.unclosed.set(key, Math.min(from, failedFrom ?? from));
		return -1;
	}
}

const always = () => true;

/** A code span's text: one space at each end is taken away when both are
 * there and it holds more than spaces, so a span of two backticks can begin
 * or end with one. */
function codeSpan(text: string): string {
	return text.startsWith(" ") && text.endsWith(" ") && text.trim() !== "" ? text.slice(1, -1) : text;
}

function isHandleNeighbour(char: string | undefined): boolean {
	return char !== undefined && (WORD.test(char) || char === "." || char === "-" || char === "@");
}

/** Where a bracketed link's address ends: the `)` that balances the ones
 * inside it, as in `(https://en.wikipedia.org/wiki/Rust_(language))`. No
 * address holds whitespace or a `[`, or runs past the longest link: the
 * next link's `[` ends the search, so each character is read for at most
 * one link. */
function linkEnd(text: string, from: number, to: number): number {
	let depth = 0;
	const last = Math.min(to, from + MAX_LINK + 1);
	for (let at = from; at < last; at += 1) {
		const char = text[at];
		if (char === "(") depth += 1;
		else if (char === ")") {
			if (depth === 0) return at;
			depth -= 1;
		} else if (char === "[" || /\s/.test(char)) return -1;
	}
	return -1;
}

function count(text: string, char: string): number {
	let found = 0;
	for (const each of text) if (each === char) found += 1;
	return found;
}

function pushText(out: ContentInline[], text: string) {
	const last = out[out.length - 1];
	if (last?.type === "text") last.text += text;
	else out.push({ type: "text", text });
}

function flattenLinks(nodes: ContentInline[]): ContentInline[] {
	const out: ContentInline[] = [];
	for (const node of nodes) {
		if (node.type === "link" || node.type === "file_link") {
			for (const child of flattenLinks(node.children)) pushNode(out, child);
		} else if (node.type === "mention") {
			pushText(out, `@${node.handle}`);
		} else if (node.type === "strong" || node.type === "emphasis" || node.type === "strike") {
			out.push({ ...node, children: flattenLinks(node.children) });
		} else {
			pushNode(out, node);
		}
	}
	return out;
}

function pushNode(out: ContentInline[], node: ContentInline) {
	if (node.type === "text") pushText(out, node.text);
	else out.push(node);
}
