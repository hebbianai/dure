import { en } from "@/locales/en";
import { LANGUAGES } from "@/locales/languages";
import { catalogMessage } from "@/lib/ui/catalogMessage";
import { messageLanguage } from "@/lib/ui/messageLanguage";

/** UI text in seven languages. English is canonical; ko, zh, ja, es, fr and
 *  pt translate it.
 *
 *  ## Semantic IDs
 *  A key is a dotted lowerCamel ID named after its feature
 *  ("terminal.retiredPane.close"), never English prose. t() reads it in the
 *  current language's catalog, then in English, then as the ID itself so a
 *  missing entry shows in development (catalogMessage, shared with the
 *  phone). English ships in the boot bundle; the other catalogs load lazily,
 *  and useAppLanguage remounts the root after ensureLangLoaded.
 *
 *  Each catalog is split into feature fragments,
 *  src/locales/<lang>/<fragment>.ts. `pnpm i18n:add <id> "<English>"` writes
 *  a new ID into the English fragment that holds its nearest neighbours and
 *  lists it in src/locales/pending-translations.json: the coverage gate
 *  (i18nCoverage) accepts a listed ID in place of its six translations, and
 *  a maintainer adds them after merge. `pnpm i18n:remove <id>` deletes an ID
 *  from all seven catalogs once nothing uses it; the gate rejects an ID that
 *  nothing produces.
 *
 *  ## Other keys
 *  Korean source text is no longer a key: koreanLeakGate rejects a literal
 *  Korean t() key, i18nCoverage rejects a Korean catalog key, and bundled
 *  plugin copy carries its own translations (pluginLocalizedText, #1124).
 *  A key the semantic-ID pattern does not match (the "AI" label) is its own
 *  text unless the current language's catalog translates it.
 *
 *  Values fill "{name}" placeholders: t("agents.chat.draftMovePending", { name }).
 *  A language change remounts the App root (its key), so components call t()
 *  while rendering and need not subscribe to a store.
 */

export type Lang = (typeof LANGUAGES)[number]["id"];
export type LangSetting = "system" | Lang;

/** The language choice in a value from outside the types (saved state, a
 *  select). Anything that is no language of the app means nothing was chosen. */
export function langSettingFrom(value: unknown): LangSetting {
  return LANGUAGES.find(({ id }) => id === value)?.id ?? "system";
}

let current: Lang = "ko";

const dictionaries: Partial<Record<Lang, Record<string, string>>> = { en };

const loaders: Record<Exclude<Lang, "en">, () => Promise<Record<string, string>>> = {
  ko: () => import("@/locales/ko").then((m) => m.ko),
  zh: () => import("@/locales/zh").then((m) => m.zh),
  ja: () => import("@/locales/ja").then((m) => m.ja),
  es: () => import("@/locales/es").then((m) => m.es),
  fr: () => import("@/locales/fr").then((m) => m.fr),
  pt: () => import("@/locales/pt").then((m) => m.pt),
};

/** Loads a language's catalog into memory. English is always loaded. */
export async function ensureLangLoaded(lang: Lang): Promise<void> {
  if (lang === "en" || dictionaries[lang]) return;
  dictionaries[lang] = await loaders[lang]();
}

export function isLangLoaded(lang: Lang): boolean {
  return dictionaries[lang] !== undefined;
}

export function resolveLang(setting: LangSetting): Lang {
  // With no explicit choice the app is in English, whatever the system
  // language (user decision 2026-08-02). It used to follow the OS locale, so
  // a Korean macOS started in Korean; a saved "system" value now reads as
  // English too.
  if (setting === "system") return "en";
  return setting;
}

const langListeners = new Set<() => void>();

export function setLang(l: Lang) {
  if (current === l) return;
  current = l;
  for (const listener of langListeners) listener();
}

/** Subscribes to `setLang` updates so memoized components stay in sync. */
export function subscribeLang(listener: () => void): () => void {
  langListeners.add(listener);
  return () => {
    langListeners.delete(listener);
  };
}

/** The language `t()` renders in, for locale-aware formatting beside it. */
export function currentLang(): Lang {
  return current;
}

/** The `lang` a message's element needs in this window: set where the
 *  window's language would wrap the message wrong (lib/ui/messageLanguage). */
export function messageLang(text: string): string | undefined {
  return messageLanguage(text, current);
}

/** List items in the language shown, as "a and b" or "a or b". */
export function listOf(
	items: readonly string[],
	{ serialComma = true, disjunction = false } = {},
): string {
	const locale = current === "en" && !serialComma ? "en-GB" : current;
	return new Intl.ListFormat(locale, { type: disjunction ? "disjunction" : "conjunction" }).format(items);
}

/** Whole sentences one after another, as the language shown writes them: a
 *  space between them, or none after the full stop Chinese and Japanese use. */
export function sentences(items: readonly string[]): string {
	return items.join(current === "zh" || current === "ja" ? "" : " ");
}

export function t(key: string, vars?: Record<string, string | number>): string {
  return fill(catalogMessage(key, dictionaries[current], en), vars);
}

/** Fill the catalog once so a value is never read as part of its sentence. */
function fill(template: string, vars?: Record<string, string | number>): string {
  if (!vars) return template;
  return template.replace(/\{(\w+)\}/g, (whole, name: string) =>
    Object.getOwnPropertyDescriptor(vars, name) !== undefined ? String(vars[name]) : whole,
  );
}

/** The message's text before and after its `{slot}`, so a view can draw an
 *  element (a link, a name to click) where the sentence puts it in every
 *  language. */
export function tAround(
	key: string,
	slot: string,
	vars?: Record<string, string | number>,
): readonly [before: string, after: string] {
	const [before, after = ""] = t(key).split(`{${slot}}`);
	return [fill(before, vars), fill(after, vars)];
}

/** A catalog message held for a later draw: what `t()` takes, not what it
 *  returned. */
interface Message {
  readonly key: string;
  readonly vars?: Readonly<Record<string, string | number | DeferredText>>;
}

/** Copy a store keeps for views to draw later. The root remounts on a
 *  language switch, but a string translated earlier stays in the language it
 *  was made in, so a store holds messages instead and the view resolves them
 *  each time it draws. A plain string is drawn as it is (a version, a path,
 *  release notes); a list is its parts drawn in order. */
export type DeferredText = string | Message | readonly DeferredText[];

/** `text` in the language this window is in now. */
export function resolveText(text: DeferredText): string {
  if (typeof text === "string") return text;
  if ("key" in text) {
    if (!text.vars) return t(text.key);
    const resolved: Record<string, string | number> = {};
    for (const [k, v] of Object.entries(text.vars)) {
      resolved[k] = typeof v === "number" ? v : resolveText(v);
    }
    return t(text.key, resolved);
  }
  return text.map(resolveText).join("");
}

/** An error carrying a `DeferredText` message so views that retain a failure
 *  across a language switch can re-resolve it in the new language. */
export class DeferredTextError extends Error {
  readonly deferred: DeferredText;

  constructor(deferred: DeferredText) {
    super(resolveText(deferred));
    this.name = "DeferredTextError";
    this.deferred = deferred;
  }
}
