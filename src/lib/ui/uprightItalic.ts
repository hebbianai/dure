/** Italic where the script has one. Chinese, Japanese and Korean have no
 * italic, and a faked oblique of their glyphs looks broken, so copy in those
 * languages — by `<html lang>`, or an element's own `lang` — stays upright
 * (#1557). */
export const ITALIC_CLASS =
	"italic [&:lang(ja)]:not-italic [&:lang(ko)]:not-italic [&:lang(zh)]:not-italic";
