// Markdown as the words it shows, for a preview that draws text and not
// Markdown: a row's one line, a title. A code span keeps what is in it.

/** What opens a quote, a heading, a list item or a task, at a line's start. */
const LINE_MARKER =
	/^(?:>\s*)*(?:(?:#{1,6}|[-*+]|\d+[.)])\s+)?(?:\[[ xX]\]\s+)?/u;

/** A line that draws no words: a code fence or a rule. */
const NO_WORDS = /^(?:`{3,}|~{3,}).*$|^(?:[-*_]\s*){3,}$/u;

/** A code span, whose text is shown as it is written. */
const CODE_SPAN = /(`+)(.+?)\1/gu;

/** Inline markup and what each shows in its place, in order: an image or a
 * link shows its text, emphasis and strikethrough their words, and an
 * escaped character itself. Emphasis stands on words, so a `*` or `_` inside
 * a word or between spaces stays. */
const INLINE: ReadonlyArray<readonly [RegExp, string]> = [
	[/!\[([^\]]*)\]\([^)]*\)/gu, "$1"],
	[/\[([^\]]+)\]\([^)]*\)/gu, "$1"],
	[/<((?:https?:|mailto:)[^>\s]+)>/gu, "$1"],
	[/(\*\*|__)(?=\S)(.+?)(?<=\S)\1/gu, "$2"],
	[/~~(?=\S)(.+?)(?<=\S)~~/gu, "$1"],
	[/(?<![\p{L}\p{N}\\*])\*(?=\S)(.+?)(?<=[^\s\\])\*(?![\p{L}\p{N}*])/gu, "$1"],
	[/(?<![\p{L}\p{N}\\_])_(?=\S)(.+?)(?<=[^\s\\])_(?![\p{L}\p{N}_])/gu, "$1"],
	[/\\([!-/:-@[-`{-~])/gu, "$1"],
];

function inlinePlainText(text: string): string {
	return INLINE.reduce(
		(plain, [markup, shown]) => plain.replace(markup, shown),
		text,
	);
}

/** One line of Markdown as the words it shows. */
function linePlainText(line: string): string {
	const trimmed = line.trim();
	if (NO_WORDS.test(trimmed)) return "";
	const text = trimmed.replace(LINE_MARKER, "");
	let plain = "";
	let from = 0;
	for (const span of text.matchAll(CODE_SPAN)) {
		plain += inlinePlainText(text.slice(from, span.index)) + span[2];
		from = span.index + span[0].length;
	}
	return plain + inlinePlainText(text.slice(from));
}

/** `markdown` as the words it shows, line by line, without the marks that
 * open a heading, a quote or a list item, emphasis, strikethrough and code
 * marks, and with a link or an image as its text. */
export function markdownPlainText(markdown: string): string {
	return markdown.split("\n").map(linePlainText).join("\n");
}
