// Links into the public docs (docs.dureai.dev), in the reader's language
// where the docs tree has one (docs/public/docs.json: en, cn, jp, ko). The
// app's other languages read the English page.
import type { Lang } from "@/lib/i18n";

type DocsLocale = "en" | "cn" | "jp" | "ko";

/** A heading's anchor in each docs language. The docs derive it from the
 * heading's text, so a translated heading has its own anchor. */
export type DocsSection = Readonly<Record<DocsLocale, string>>;

const DOCS_LOCALE: Partial<Record<Lang, DocsLocale>> = {
	ko: "ko",
	ja: "jp",
	zh: "cn",
};

export function publicDocsUrl(
	lang: Lang,
	page: string,
	section?: DocsSection,
): string {
	const locale = DOCS_LOCALE[lang] ?? "en";
	const url = `https://docs.dureai.dev/${locale}/${page}`;
	return section ? `${url}#${section[locale]}` : url;
}
