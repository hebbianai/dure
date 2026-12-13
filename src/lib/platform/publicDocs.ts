// Links into the public docs (docs.dureai.dev), in the reader's language
// where the docs tree has one (docs/public/docs.json: en, cn, jp, ko). The
// app's other languages read the English page.
import type { Lang } from "@/lib/i18n";
import SECTIONS from "@/lib/platform/publicDocsSections.json";

type DocsLocale = "en" | "cn" | "jp" | "ko";

const DOCS_LOCALE: Partial<Record<Lang, DocsLocale>> = {
	ko: "ko",
	ja: "jp",
	zh: "cn",
};

export function publicDocsUrl(lang: Lang, page: string): string {
	return `https://docs.dureai.dev/${DOCS_LOCALE[lang] ?? "en"}/${page}`;
}

/** A heading the app links to. The docs derive a heading's anchor from its
 * text, so each language has its own; scripts/public-docs-sections-contract
 * checks every one against the docs. */
export type PublicDocsSection = keyof typeof SECTIONS;

export function publicDocsSectionUrl(
	lang: Lang,
	section: PublicDocsSection,
): string {
	const { page, anchors } = SECTIONS[section];
	const anchor = anchors[DOCS_LOCALE[lang] ?? "en"];
	return `${publicDocsUrl(lang, page)}#${encodeURIComponent(anchor)}`;
}
