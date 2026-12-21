import { langIdFor } from "@/lib/editor/codeLang";

// A text file a message carries shows its first lines in the message, and
// the whole of its first 64 KB in the viewer (#3114). Its bytes come from
// whoever sent it: they are read as text and never run, and Markdown goes
// through the message parser, which renders no HTML.

/** How a text file shows: Markdown as a message, code and other text as
 * monospace lines. */
export type TextPreview = "markdown" | "code" | "text";

/** A text file's first 64 KB as text; `whole` when that is all of it. */
export interface ShownText {
	text: string;
	whole: boolean;
}

/** The most of a text file read for its preview and its viewer. */
export const TEXT_PREVIEW_BYTES = 64 * 1024;

/** The lines a message shows of a text file, before "Show more". */
const TEXT_PREVIEW_LINES = 10;

/** How a text file shows, by its name. */
export function textPreviewOfName(name: string): TextPreview {
	if (/\.(md|markdown|mdx)$/i.test(name)) return "markdown";
	return langIdFor(name) ? "code" : "text";
}

/** The text of a file's first bytes, or none when they are not UTF-8 text.
 * A head cut inside a character ends before it. */
export function decodeTextHead(bytes: Uint8Array): string | undefined {
	if (bytes.includes(0)) return undefined;
	try {
		return new TextDecoder("utf-8", { fatal: true }).decode(bytes, { stream: true });
	} catch {
		return undefined;
	}
}

/** The first `count` lines of `text`, and whether there is more. */
export function firstLines(text: string, count = TEXT_PREVIEW_LINES): { lines: string; more: boolean } {
	const lines = text.replace(/\r\n?/g, "\n").replace(/\n+$/, "").split("\n");
	return { lines: lines.slice(0, count).join("\n"), more: lines.length > count };
}
