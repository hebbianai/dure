import { en } from "@/locales/en";
import { LANGUAGES } from "@/locales/languages";
import { messageLanguage } from "@/lib/ui/messageLanguage";

/** 다국어 처리 — 두 키 클래스가 각자 하나의 결정적 체인을 가진다.
 *
 *  ## semantic ID (이관 목표 형태, AGENTS 헌장)
 *  점 표기 lowerCamel 경로("terminal.retiredPane.close")가 키다.
 *  체인: 현재 언어 카탈로그 → 정본 en 카탈로그 → ID 리터럴(개발에서 실패가
 *  보이게). ko도 명시 카탈로그(src/locales/ko/)를 가지며 다른 언어처럼
 *  지연 로드된다.
 *
 *  이관 절차(기능 경계 단위 원자적으로): ① en/<fragment>에 ID 키 추가,
 *  한국어 원문은 ko/<fragment>로 ② es·fr·pt·ja·zh의 한국어 키를 ID로 교체
 *  ③ 호출부 t()를 ID로 ④ 옛 한국어 키 항목을 모든 카탈로그에서 삭제.
 *  영어 산문을 키로 쓰지 말 것 — ID만. 호출부를 지우면 그 ID도 일곱
 *  카탈로그에서 지운다 — 생산자 없는 ID는 i18nCoverage가 거부한다.
 *
 *  ## Non-semantic keys
 *  Korean source text is no longer a key: koreanLeakGate rejects a literal
 *  Korean t() key, i18nCoverage rejects a Korean catalog key, and bundled
 *  plugin copy carries its own translations (pluginLocalizedText, #1124).
 *  Keys the semantic-ID pattern does not match (the "AI" label) keep the
 *  older chain:
 *  - ko: t() returns the key
 *  - other languages: look the key up in src/locales/<lang>.ts, else return it.
 *  en ships in the boot bundle (the default fallback); the other catalogs load
 *  lazily — useAppLanguage remounts the root after ensureLangLoaded.
 *
 *  공통: 보간은 "{name}" 자리표시자 — t("agents.chat.draftMovePending", { name }).
 *  언어 변경은 App 루트의 key 리마운트로 전파되므로 컴포넌트가 store를
 *  구독할 필요 없이 렌더 시점에 t()만 호출하면 된다.
 */

/** A dotted lowerCamel semantic ID. A segment may keep the underscores of the
 *  wire value it was composed from (`environments.status.${status}` →
 *  "environments.status.cleanup_failed"). Label-style English keys ("AI",
 *  "Codex · rate limit") have a space or a middle dot, so they stay on the
 *  legacy chain. i18nCoverage classifies catalog keys with this same test. */
export const SEMANTIC_ID = /^[a-z][a-zA-Z0-9]*(\.[a-z][a-zA-Z0-9_]*)+$/;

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

/** 해당 언어 사전이 메모리에 있게 한다. en은 즉시 resolve. */
export async function ensureLangLoaded(lang: Lang): Promise<void> {
  if (lang === "en" || dictionaries[lang]) return;
  dictionaries[lang] = await loaders[lang]();
}

export function isLangLoaded(lang: Lang): boolean {
  return dictionaries[lang] !== undefined;
}

export function resolveLang(setting: LangSetting): Lang {
  // 명시적으로 고르지 않았으면 언제나 영어다 (사용자 지시 2026-08-02).
  // 이전에는 OS 로케일을 따라가 한국어 macOS에서 기본이 ko가 됐는데,
  // 이 제품의 기본 표시 언어는 시스템과 무관하게 English다. 기존에
  // 저장된 "system" 값도 이 규칙으로 해석돼 즉시 영어가 된다.
  if (setting === "system") return "en";
  return setting;
}

export function setLang(l: Lang) {
  current = l;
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

/** `items` as a sentence lists them in the language shown: "a and b". */
export function listOf(items: readonly string[]): string {
	return new Intl.ListFormat(currentLang(), { type: "conjunction" }).format(items);
}

export function t(key: string, vars?: Record<string, string | number>): string {
  let s: string;
  if (SEMANTIC_ID.test(key)) {
    s = dictionaries[current]?.[key] ?? en[key] ?? key;
  } else {
    s = current === "ko" ? key : (dictionaries[current]?.[key] ?? key);
  }
  if (vars) {
    for (const [k, v] of Object.entries(vars)) s = s.split(`{${k}}`).join(String(v));
  }
  return s;
}

/** A catalog message held for a later draw: what `t()` takes, not what it
 *  returned. */
interface Message {
  readonly key: string;
  readonly vars?: Readonly<Record<string, string | number>>;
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
  if ("key" in text) return t(text.key, text.vars);
  return text.map(resolveText).join("");
}
