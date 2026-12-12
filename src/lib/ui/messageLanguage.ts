/** The `lang` a message needs on the element that shows it, read from its
 * script (#1521), or undefined when the page's own language already wraps it
 * right. The page's language sets `<html lang>`, and line-breaking.css
 * breaks Korean only between words: a Korean message in an English window
 * needs `ko` to keep its words whole, and a Japanese or Chinese message in a
 * Korean window needs its own language to wrap between any characters again. Elsewhere it names nothing, so the
 * message keeps the page's fonts and voice. Desktop and phone share it.
 *
 * Code (fenced, indented and inline, an inline span still open while it
 * streams included) and links are not prose, so they are not read: a Korean
 * reply quoting Japanese catalog lines stays Korean. Kana is Japanese,
 * Hangul is Korean, Han alone is read as Chinese; Hangul wins when it is at
 * least half the CJK text (a few hanja, a quoted Japanese word). CJK text
 * needs at least as many characters as there are Latin words, so a menu name
 * in English prose names no language while Korean full of identifiers does.
 * The first few thousand characters decide, so a long streaming reply is
 * cheap to read. */

const SAMPLE = 4_000;
// A fence runs to its closing fence or, while it streams, to the end.
const FENCED = /(```|~~~)[\s\S]*?(?:\1|$)/g;
const INDENTED = /^(?: {4}|\t).*$/gm;
// An inline span runs to its closing backtick or, while it streams, the line's end.
const INLINE = /`[^`\n]*(?:`|$)/gm;
const LINK = /\bhttps?:\/\/\S+/g;
const LATIN_WORD = /\p{Script=Latin}+/gu;
const HANGUL = /\p{Script=Hangul}/gu;
const KANA = /[\p{Script=Hiragana}\p{Script=Katakana}]/gu;
const HAN = /\p{Script=Han}/gu;

const count = (text: string, script: RegExp) => text.match(script)?.length ?? 0;

export function messageLanguage(
	text: string,
	pageLanguage: string,
): "ko" | "ja" | "zh" | undefined {
	const prose = text
		.slice(0, SAMPLE)
		.replace(FENCED, " ")
		.replace(INDENTED, " ")
		.replace(INLINE, " ")
		.replace(LINK, " ");
	const hangul = count(prose, HANGUL);
	const kana = count(prose, KANA);
	const cjk = hangul + kana + count(prose, HAN);
	if (cjk === 0 || cjk < count(prose, LATIN_WORD)) return undefined;
	const korean = hangul * 2 >= cjk;
	if (pageLanguage === "ko") return korean ? undefined : kana > 0 ? "ja" : "zh";
	return korean ? "ko" : undefined;
}
