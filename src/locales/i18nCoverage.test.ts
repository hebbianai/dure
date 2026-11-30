// i18n 커버리지 게이트 — src/ 의 모든 t("…") 키가 합성된 영어 사전에 있어야 한다.
// 영어 모드에서 한국어가 새는 회귀(2026-07-30 사용자 보고)를 push 전에 끊는다.
// 반대 방향도 잠근다: 카탈로그의 한국어 키는 실제로 그 키를 만드는 곳이 있어야
// 한다 (#1000 — 생산자 없는 키가 언어마다 650개씩 쌓였다). semantic ID도
// 같다 (#1032 — 호출부가 사라진 ID 117개가 일곱 카탈로그에 남아 있었다).
// 소스 텍스트를 정적으로 스캔하므로 렌더 없이 수 백 ms에 끝난다.
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import { en } from "./en";
import { ko } from "./ko";
import { es } from "./es";
import { fr } from "./fr";
import { ja } from "./ja";
import { pt } from "./pt";
import { zh } from "./zh";

const SRC_ROOT = join(__dirname, "..");
const KOREAN = /[가-힣]/;
/** semantic ID(점 표기 lowerCamel) — i18n.ts와 같은 판별. */
const SEMANTIC_ID = /^[a-z][a-zA-Z0-9]*(\.[a-z][a-zA-Z0-9]*)+$/;

interface SourceFile {
  /** Path relative to src/, with "/" separators. */
  path: string;
  text: string;
}

function* walk(dir: string): Generator<string> {
  for (const entry of readdirSync(dir)) {
    const full = join(dir, entry);
    if (statSync(full).isDirectory()) {
      yield* walk(full);
    } else if (/\.tsx?$/.test(entry) && !/\.test\.tsx?$/.test(entry)) {
      yield full;
    }
  }
}

/** Every non-test source under src/, read once for both scans. */
const SOURCES: SourceFile[] = Array.from(walk(SRC_ROOT), (file) => ({
  path: relative(SRC_ROOT, file).split(sep).join("/"),
  text: readFileSync(file, "utf8"),
}));

/** 소스의 t("…") 리터럴 키를 소스 표기 그대로 수집한 뒤 JS 문자열로 해석한다. */
function collectUsedKeys(): Map<string, string[]> {
  const used = new Map<string, string[]>();
  const call = /\bt\(\s*"((?:[^"\\]|\\.)*)"/g;
  const add = (key: string, file: string) => {
    const files = used.get(key) ?? [];
    files.push(file);
    used.set(key, files);
  };
  for (const { path, text } of SOURCES) {
    for (const match of text.matchAll(call)) {
      // 이스케이프(\n 등)를 런타임 문자열로 — en 사전 키와 같은 형태로 만든다.
      add(JSON.parse(`"${match[1]}"`) as string, path);
    }
  }
  for (const { value, file } of BUNDLED_PLUGIN_STRINGS) {
    if (KOREAN.test(value)) add(value, file);
  }
  return used;
}

/** 번들 플러그인(plugins/**)의 매니페스트·기여 JSON은 title/description/label
 *  문자열을 t()의 **동적 키**로 흘려보낸다(DurePluginsPane의
 *  t(pluginDescription(...)), DurePluginSettingsDialog의 t(definition.title)).
 *  정적 스캔이 못 보는 이 키들도 사전 커버리지에 넣는다 — 2026-08-15에
 *  미사용 키 정리가 이 경로의 en 항목을 지워 영어 모드에 한국어가 새는
 *  회귀가 실제로 났다. translations 맵 안의 값은 키가 아니므로 제외한다.
 *  LocalizedText({ default, translations? })도 제외한다 — pluginLocalizedText가
 *  t()를 거치지 않고 직접 고르므로 default 문자열은 키가 아니다.
 *  The same files also carry IDs that are not catalog keys ("dure.core"), so a
 *  semantic-ID string here only counts as a producer; it is never required. */
function collectBundledPluginStrings(): { value: string; file: string }[] {
  const pluginsRoot = join(SRC_ROOT, "..", "plugins");
  const strings: { value: string; file: string }[] = [];
  const collect = (value: unknown, file: string) => {
    if (typeof value === "string") {
      strings.push({ value, file });
      return;
    }
    if (Array.isArray(value)) {
      for (const item of value) collect(item, file);
      return;
    }
    if (value && typeof value === "object" && !isLocalizedText(value)) {
      for (const [key, child] of Object.entries(value)) {
        if (key !== "translations") collect(child, file);
      }
    }
  };
  const jsonFiles: string[] = [];
  const walkJson = (dir: string) => {
    for (const entry of readdirSync(dir)) {
      const full = join(dir, entry);
      if (statSync(full).isDirectory()) walkJson(full);
      else if (entry.endsWith(".json")) jsonFiles.push(full);
    }
  };
  walkJson(pluginsRoot);
  for (const file of jsonFiles) {
    collect(
      JSON.parse(readFileSync(file, "utf8")),
      `plugins/${file.slice(pluginsRoot.length + 1)}`,
    );
  }
  return strings;
}

function isLocalizedText(value: object): boolean {
  return (
    typeof (value as { default?: unknown }).default === "string" &&
    Object.keys(value).every((key) => key === "default" || key === "translations")
  );
}

/** A template composes an ID only when its text before the first `${` already
 *  names a namespace (`agents.goal.status.${status}`). A bare `${scope}.expand`
 *  or `p${x}` could match any key, so it proves nothing. */
const NAMESPACED_HEAD = /^[a-z][a-zA-Z0-9]*\./;

/** `agents.goal.status.${status}` → /^agents\.goal\.status\.[a-zA-Z0-9.]*$/ */
function composedIdPattern(template: ts.TemplateExpression): RegExp {
  const parts = [
    template.head.text,
    ...template.templateSpans.map((span) => span.literal.text),
  ].map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  return new RegExp(`^${parts.join("[a-zA-Z0-9.]*")}$`);
}

/** Where a semantic ID that reaches t() comes from: a string literal in any
 *  non-test source (label tables hand their IDs to t() later, so a direct
 *  t("…") argument is not the only form), a namespaced template, or a bundled
 *  plugin string. IDs that Rust or the hub carry are translated here by
 *  literal too (nativeQuitConfirmation.ts), so they need no separate scan.
 *  Catalogs and comments are not producers; the AST skips comments. */
function collectSemanticIdProducers(): (key: string) => boolean {
  const literals = new Set<string>();
  const composed: RegExp[] = [];
  for (const { path, text } of SOURCES) {
    if (path.startsWith("locales/")) continue;
    const visit = (node: ts.Node): void => {
      if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
        if (SEMANTIC_ID.test(node.text)) literals.add(node.text);
      } else if (
        ts.isTemplateExpression(node) &&
        NAMESPACED_HEAD.test(node.head.text)
      ) {
        composed.push(composedIdPattern(node));
      }
      ts.forEachChild(node, visit);
    };
    visit(ts.createSourceFile(path, text, ts.ScriptTarget.Latest));
  }
  for (const { value } of BUNDLED_PLUGIN_STRINGS) {
    if (SEMANTIC_ID.test(value)) literals.add(value);
  }
  return (key) =>
    literals.has(key) || composed.some((pattern) => pattern.test(key));
}

const BUNDLED_PLUGIN_STRINGS = collectBundledPluginStrings();
const USED_KEYS = collectUsedKeys();
const hasSemanticIdProducer = collectSemanticIdProducers();

const DICTIONARIES: Record<string, Record<string, string>> = { en, zh, ja, es, fr, pt };

/** semantic ID는 정본 en에 더해 명시 ko까지 일곱 카탈로그 전부에 있어야
 *  한다. legacy 한국어-문장 키는 ko 원문이 곧 표시라 여섯 개면 된다. */
const SEMANTIC_DICTIONARIES: Record<string, Record<string, string>> = {
	...DICTIONARIES,
	ko,
};

describe("i18n coverage", () => {
  for (const [name, dictionary] of Object.entries(DICTIONARIES)) {
    it(`모든 t() 키에 ${name} 번역이 있다`, () => {
      const missing: string[] = [];
      for (const [key, files] of USED_KEYS) {
        if (!KOREAN.test(key)) continue; // 영문/기호 키는 그대로 노출돼도 무해
        if (dictionary[key] === undefined) missing.push(`${key}  ← ${files[0]}`);
      }
      expect(
        missing,
        `${name}.ts에 번역이 없는 키 ${missing.length}개:\n${missing.join("\n")}`,
      ).toEqual([]);
    });
  }
});

describe("semantic ID coverage", () => {
  for (const [name, dictionary] of Object.entries(SEMANTIC_DICTIONARIES)) {
    it(`모든 semantic ID에 ${name} 카탈로그 항목이 있다`, () => {
      const missing: string[] = [];
      for (const [key, files] of USED_KEYS) {
        if (!SEMANTIC_ID.test(key)) continue;
        if (dictionary[key] === undefined) missing.push(`${key}  ← ${files[0]}`);
      }
      expect(
        missing,
        `${name} 카탈로그에 없는 semantic ID ${missing.length}개:\n${missing.join("\n")}`,
      ).toEqual([]);
    });
  }
});

/** 역방향: legacy 체인은 데이터가 키를 공급하는 경로(en/bundledPluginKeys.ts)만
 *  남았으니, 아무것도 만들지 않는 한국어 키는 죽은 사본이다. 비-semantic 키를
 *  그대로 되돌려 주는 항목도 막는다 — t()가 이미 키를 반환하므로 아무 일도 안 한다.
 *  A semantic ID that nothing produces is a dead copy too, in every catalog. */
describe("catalog entries have an effect", () => {
  for (const [name, dictionary] of Object.entries(DICTIONARIES)) {
    it(`every Korean key in ${name} has a producer`, () => {
      const dead = Object.keys(dictionary).filter(
        (key) => KOREAN.test(key) && !USED_KEYS.has(key),
      );
      expect(
        dead,
        `${name} 카탈로그에 아무 t() 호출도, 번들 플러그인 JSON도 만들지 않는 한국어 키 ${dead.length}개 — 지워라:\n${dead.join("\n")}`,
      ).toEqual([]);
    });

    it(`no ${name} entry repeats its own non-semantic key`, () => {
      const identity = Object.entries(dictionary)
        .filter(([key, value]) => key === value && !SEMANTIC_ID.test(key))
        .map(([key]) => key);
      expect(
        identity,
        `${name} 항목이 키를 그대로 되돌린다 — t()가 이미 키를 반환하므로 지워라:\n${identity.join("\n")}`,
      ).toEqual([]);
    });
  }

  for (const [name, dictionary] of Object.entries(SEMANTIC_DICTIONARIES)) {
    it(`every semantic ID in ${name} has a producer`, () => {
      const dead = Object.keys(dictionary).filter(
        (key) => SEMANTIC_ID.test(key) && !hasSemanticIdProducer(key),
      );
      expect(
        dead,
        `${name} has ${dead.length} semantic IDs that no source literal, namespaced template or bundled plugin string produces. Delete them from all seven catalogs:\n${dead.join("\n")}`,
      ).toEqual([]);
    });
  }
});
