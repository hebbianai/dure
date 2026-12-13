// i18n coverage gate — every semantic ID that src/ hands to t(), or keeps as a
// message for a later draw (DeferredText), must exist in all seven catalogs, so English mode never shows an ID or Korean (2026-07-30
// user report). The reverse direction is locked too: a catalog ID that nothing
// produces is a dead copy (#1032 — 117 IDs outlived their callers in every
// catalog), and Korean source text is no longer a key at all (#1000 left only
// bundled plugin copy, which now carries its own translations, #1124).
// It scans source text statically, so it finishes in a few hundred ms.
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import { SEMANTIC_ID } from "@/lib/i18n";
import {
  BRACKETED_PARTICLE_FIX,
  hasBracketedParticle,
} from "@/test/koreanParticles";
import { en } from "./en";
import { ko } from "./ko";
import { es } from "./es";
import { fr } from "./fr";
import { ja } from "./ja";
import { pt } from "./pt";
import { zh } from "./zh";

const SRC_ROOT = join(__dirname, "..");
const KOREAN = /[가-힣]/;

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

const syntaxTrees = new Map<string, ts.SourceFile>();

/** A source's syntax tree, parsed once for both scans. */
function syntaxTree({ path, text }: SourceFile): ts.SourceFile {
  let tree = syntaxTrees.get(path);
  if (!tree) {
    tree = ts.createSourceFile(path, text, ts.ScriptTarget.Latest);
    syntaxTrees.set(path, tree);
  }
  return tree;
}

/** The semantic IDs a message kept for a later draw names: `{ key: "…" }`
 *  (DeferredText, lib/i18n), either branch of `key: a ? "…" : "…"` too. */
function messageKeys(node: ts.Expression): string[] {
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
    return SEMANTIC_ID.test(node.text) ? [node.text] : [];
  }
  if (ts.isConditionalExpression(node)) {
    return [...messageKeys(node.whenTrue), ...messageKeys(node.whenFalse)];
  }
  if (ts.isParenthesizedExpression(node)) return messageKeys(node.expression);
  return [];
}

/** 소스의 t("…") 리터럴 키를 소스 표기 그대로 수집한 뒤 JS 문자열로 해석한다.
 *  A kept message's key is a use too: its view hands it to t() when it draws. */
function collectUsedKeys(): Map<string, string[]> {
  const used = new Map<string, string[]>();
  const call = /\bt\(\s*"((?:[^"\\]|\\.)*)"/g;
  const add = (key: string, file: string) => {
    const files = used.get(key) ?? [];
    files.push(file);
    used.set(key, files);
  };
  for (const source of SOURCES) {
    for (const match of source.text.matchAll(call)) {
      // 이스케이프(\n 등)를 런타임 문자열로 — en 사전 키와 같은 형태로 만든다.
      add(JSON.parse(`"${match[1]}"`) as string, source.path);
    }
    if (source.path.startsWith("locales/")) continue;
    const visit = (node: ts.Node): void => {
      if (
        ts.isPropertyAssignment(node) &&
        ts.isIdentifier(node.name) &&
        node.name.text === "key"
      ) {
        for (const key of messageKeys(node.initializer)) add(key, source.path);
      }
      ts.forEachChild(node, visit);
    };
    visit(syntaxTree(source));
  }
  return used;
}

/** A template composes an ID only when its text before the first `${` already
 *  names a namespace (`agents.goal.status.${status}`). A bare `${scope}.expand`
 *  or `p${x}` could match any key, so it proves nothing. */
const NAMESPACED_HEAD = /^[a-z][a-zA-Z0-9]*\./;

/** `agents.goal.status.${status}` → /^agents\.goal\.status\.[a-zA-Z0-9_.]*$/
 *  The hole takes `_` because a wire value fills it (`cleanup_failed`). */
function composedIdPattern(template: ts.TemplateExpression): RegExp {
  const parts = [
    template.head.text,
    ...template.templateSpans.map((span) => span.literal.text),
  ].map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  return new RegExp(`^${parts.join("[a-zA-Z0-9_.]*")}$`);
}

/** Where a semantic ID that reaches t() comes from: a string literal in any
 *  non-test source (label tables hand their IDs to t() later, so a direct
 *  t("…") argument is not the only form) or a namespaced template. IDs that
 *  Rust or the hub carry are translated here by literal too
 *  (nativeQuitConfirmation.ts), so they need no separate scan.
 *  Catalogs and comments are not producers; the AST skips comments. */
function collectSemanticIdProducers(): (key: string) => boolean {
  const literals = new Set<string>();
  const composed: RegExp[] = [];
  for (const source of SOURCES) {
    if (source.path.startsWith("locales/")) continue;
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
    visit(syntaxTree(source));
  }
  return (key) =>
    literals.has(key) || composed.some((pattern) => pattern.test(key));
}

const USED_KEYS = collectUsedKeys();
const hasSemanticIdProducer = collectSemanticIdProducers();

const DICTIONARIES: Record<string, Record<string, string>> = { en, zh, ja, es, fr, pt };

/** semantic ID는 정본 en에 더해 명시 ko까지 일곱 카탈로그 전부에 있어야 한다. */
const SEMANTIC_DICTIONARIES: Record<string, Record<string, string>> = {
	...DICTIONARIES,
	ko,
};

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

/** 역방향: 비-semantic 키를 그대로 되돌려 주는 항목은 막는다 — t()가 이미
 *  키를 반환하므로 아무 일도 안 한다. Korean source text is never a key: no
 *  literal t() call may pass one (koreanLeakGate) and bundled plugins localize
 *  their own copy. A semantic ID that nothing produces is a dead copy, in
 *  every catalog. */
describe("catalog entries have an effect", () => {
  for (const [name, dictionary] of Object.entries(SEMANTIC_DICTIONARIES)) {
    it(`no ${name} key is Korean source text`, () => {
      const korean = Object.keys(dictionary).filter((key) => KOREAN.test(key));
      expect(
        korean,
        `${name} has ${korean.length} Korean keys. Use a semantic ID; plugin copy carries its own translations (PluginLocalizedTextV1):\n${korean.join("\n")}`,
      ).toEqual([]);
    });
  }

  for (const [name, dictionary] of Object.entries(DICTIONARIES)) {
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
        `${name} has ${dead.length} semantic IDs that no source literal or namespaced template produces. Delete them from all seven catalogs:\n${dead.join("\n")}`,
      ).toEqual([]);
    });
  }
});

describe("Korean copy", () => {
  it("no ko entry hedges a particle in brackets", () => {
    const hedged = Object.entries(ko)
      .filter(([, value]) => hasBracketedParticle(value))
      .map(([key, value]) => `${key}: ${value}`);
    expect(
      hedged,
      `${BRACKETED_PARTICLE_FIX}:\n${hedged.join("\n")}`,
    ).toEqual([]);
  });
});
