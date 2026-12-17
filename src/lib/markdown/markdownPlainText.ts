// Markdown as the words it shows, for a preview that draws text and not
// Markdown: a row's one line, a title. A code span keeps what is in it.
//
// The phone shares this module and runs on WebKit before 16.4, which cannot
// parse a lookbehind: none of these patterns may use one.

/** What opens a quote, a heading, a list item or a task, at a line's start. */
const LINE_MARKER =
	/^(?:>\s*)*(?:(?:#{1,6}|[-*+]|\d+[.)])\s+)?(?:\[[ xX]\]\s+)?/u;

/** A line that draws no words: a code fence or a rule. */
const NO_WORDS = /^(?:`{3,}|~{3,}).*$|^(?:[-*_]\s*){3,}$/u;

/** A code span, whose text is shown as it is written. */
const CODE_SPAN = /(`+)(.+?)\1/gu;

/** Where a code span's text waits while the marks around it go: characters
 * of the private use area, which Markdown gives no meaning. */
const HELD_CODE = /(\d+)/gu;

/** Inline markup and what each shows in its place, in order: an image or a
 * link shows its text, emphasis and strikethrough their words, and an
 * escaped character itself. Emphasis starts and ends on something that is
 * not a space, a slash or a mark, so a glob's `**` or `*` stays; `_` and
 * `__` stand outside a word, so a name like `file_name` or `a__b__c` stays. */
const INLINE: ReadonlyArray<readonly [RegExp, string]> = [
	[/!\[([^\]]*)\]\([^)]*\)/gu, "$1"],
	[/\[([^\]]+)\]\([^)]*\)/gu, "$1"],
	[/<((?:https?:|mailto:)[^>\s]+)>/gu, "$1"],
	[/\*\*([^\s*/](?:.*?[^\s\\*/])?)\*\*/gu, "$1"],
	[/(^|[^\p{L}\p{N}\\_])__([^\s_/](?:.*?[^\s\\_/])?)__(?![\p{L}\p{N}_])/gu, "$1$2"],
	[/~~([^\s~](?:.*?[^\s\\~])?)~~/gu, "$1"],
	[/(^|[^\p{L}\p{N}\\*])\*([^\s*/](?:.*?[^\s\\*/])?)\*(?![\p{L}\p{N}*])/gu, "$1$2"],
	[/(^|[^\p{L}\p{N}\\_])_([^\s_/](?:.*?[^\s\\_/])?)_(?![\p{L}\p{N}_])/gu, "$1$2"],
	[/\\([!-/:-@[-`{-~])/gu, "$1"],
];

/** One line of Markdown as the words it shows. */
function linePlainText(line: string): string {
	const trimmed = line.trim();
	if (NO_WORDS.test(trimmed)) return "";
	const code: string[] = [];
	const held = trimmed
		.replace(LINE_MARKER, "")
		.replace(CODE_SPAN, (_span, _ticks, text: string) => {
			code.push(text);
			return `${code.length - 1}`;
		});
	return INLINE.reduce(
		(plain, [markup, shown]) => plain.replace(markup, shown),
		held,
	).replace(HELD_CODE, (_held, index: string) => code[Number(index)] ?? "");
}

/** `markdown` as the words it shows, line by line, without the marks that
 * open a heading, a quote or a list item, emphasis, strikethrough and code
 * marks, and with a link or an image as its text. */
export function markdownPlainText(markdown: string): string {
	return markdown.split("\n").map(linePlainText).join("\n");
}
