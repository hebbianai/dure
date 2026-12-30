// i18n coverage gate. Every semantic ID that src/ hands to t(), or keeps as a
// message for a later draw (DeferredText), must have an English entry, so the
// app never shows an ID or Korean (2026-07-30 user report). Every English ID
// must be in the other six catalogs too, or wait in
// src/locales/pending-translations.json: the app shows its English text until
// a maintainer translates it, so a contributor adds English only (#1913). The
// reverse direction is locked too: a catalog ID that nothing produces is a
// dead copy (#1032: 117 IDs outlived their callers in every catalog), and
// Korean source text is no longer a key at all (#1000 left only bundled plugin
// copy, which now carries its own translations, #1124). Failures name the
// file to edit and the `pnpm i18n:add` / `pnpm i18n:remove` command that
// edits it (catalogFiles). It scans source text statically, so it finishes in
// a few hundred ms.
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import * as ts from "typescript/ast";
import { describe, expect, it } from "vitest";
import { SEMANTIC_ID } from "@/lib/ui/catalogMessage";
import {
  BRACKETED_PARTICLE_FIX,
  hasBracketedParticle,
} from "@/test/koreanParticles";
import {
  addCommand,
  DESKTOP_CATALOGS,
  englishFileFor,
  pendingFile,
  readEnglishIds,
  readPending,
  removeCommand,
  stalePending,
  translationFile,
  untranslated,
} from "@/test/catalogFiles";
import { en } from "./en";
import { ko } from "./ko";
import { es } from "./es";
import { fr } from "./fr";
import { ja } from "./ja";
import { pt } from "./pt";
import { zh } from "./zh";
import { forEachChild, parseSource } from "../../scripts/lib/typescript-source.mjs";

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
    tree = parseSource(path, text);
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

/** The literal keys of t("…") calls, read as source text and decoded as JS
 *  strings. A kept message's key is a use too: its view hands it to t() when
 *  it draws. */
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
      // Decode escapes (\n and the like) so the key matches the catalog's.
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
      forEachChild(node, visit);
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
      forEachChild(node, visit);
    };
    visit(syntaxTree(source));
  }
  return (key) =>
    literals.has(key) || composed.some((pattern) => pattern.test(key));
}

const USED_KEYS = collectUsedKeys();
const hasSemanticIdProducer = collectSemanticIdProducers();

const REPO_ROOT = join(SRC_ROOT, "..");
const SET = DESKTOP_CATALOGS;
const ENGLISH_FILES = readEnglishIds(REPO_ROOT, SET);
const PENDING = readPending(REPO_ROOT, SET);
const PENDING_FILE = pendingFile(SET);

/** The six translations, beside the canonical English catalog. */
const TRANSLATIONS: Record<string, Record<string, string>> = {
  ko,
  zh,
  ja,
  es,
  fr,
  pt,
};
const CATALOGS: Record<string, Record<string, string>> = {
  en,
  ...TRANSLATIONS,
};

/** The English file an ID is in, or belongs in. */
function englishFile(id: string): string {
  return englishFileFor(id, ENGLISH_FILES) ?? `${SET.root}/en/<fragment>.ts`;
}

describe("semantic ID coverage", () => {
  it("checks every language the app speaks", () => {
    expect(Object.keys(TRANSLATIONS).sort()).toEqual([...SET.languages].sort());
  });

  it("every semantic ID the app uses has an English entry", () => {
    const missing: string[] = [];
    for (const [key, files] of USED_KEYS) {
      if (!SEMANTIC_ID.test(key) || en[key] !== undefined) continue;
      missing.push(
        `  ${key}  ← ${files[0]}, belongs in ${englishFile(key)}\n    ${addCommand(SET, key)}`,
      );
    }
    expect(
      missing,
      `Semantic IDs with no English entry: ${missing.length}. Add each with the command under it: it writes the English file named and lists the ID in ${PENDING_FILE}, so the other six languages follow after merge.\n${missing.join("\n")}`,
    ).toEqual([]);
  });

  it(`every English ID is translated or waits in ${PENDING_FILE}`, () => {
    const gaps = new Map<string, string[]>();
    for (const [language, catalog] of Object.entries(TRANSLATIONS)) {
      for (const id of untranslated(en, catalog, PENDING)) {
        const files = gaps.get(id) ?? [];
        files.push(translationFile(SET, englishFile(id), language));
        gaps.set(id, files);
      }
    }
    const listed = [...gaps].map(
      ([id, files]) => `  ${id}\n${files.map((file) => `    ${file}`).join("\n")}`,
    );
    expect(
      listed,
      `English IDs with a missing translation that ${PENDING_FILE} does not list: ${gaps.size}. Add each ID to that list and a maintainer translates it after merge (the app shows the English text until then), or add the translation to each file named.\n${listed.join("\n")}`,
    ).toEqual([]);
  });

  it(`${PENDING_FILE} lists only IDs still waiting for a translation`, () => {
    const stale = stalePending(PENDING, en, Object.values(TRANSLATIONS));
    expect(
      stale,
      `Remove these entries from ${PENDING_FILE}:\n${stale.map((line) => `  ${line}`).join("\n")}`,
    ).toEqual([]);
  });
});

/** The reverse direction: an entry that returns its own non-semantic key does
 *  nothing, since t() already returns the key. Korean source text is never a
 *  key: no literal t() call may pass one (koreanLeakGate) and bundled plugins
 *  localize their own copy. A semantic ID that nothing produces is a dead
 *  copy, in every catalog. */
describe("catalog entries have an effect", () => {
  for (const [name, dictionary] of Object.entries(CATALOGS)) {
    it(`no ${name} key is Korean source text`, () => {
      const korean = Object.keys(dictionary).filter((key) => KOREAN.test(key));
      expect(
        korean,
        `${name} has ${korean.length} Korean keys. Use a semantic ID; plugin copy carries its own translations (PluginLocalizedTextV1):\n${korean.join("\n")}`,
      ).toEqual([]);
    });

    it(`no ${name} entry repeats its own non-semantic key`, () => {
      const identity = Object.entries(dictionary)
        .filter(([key, value]) => key === value && !SEMANTIC_ID.test(key))
        .map(([key]) => key);
      expect(
        identity,
        `${name} entries that return their own key do nothing, since t() already returns the key. Delete them:\n${identity.join("\n")}`,
      ).toEqual([]);
    });
  }

  it("every semantic ID in a catalog has a producer", () => {
    const dead = new Map<string, string[]>();
    for (const [name, dictionary] of Object.entries(CATALOGS)) {
      for (const key of Object.keys(dictionary)) {
        if (!SEMANTIC_ID.test(key) || hasSemanticIdProducer(key)) continue;
        dead.set(key, [...(dead.get(key) ?? []), name]);
      }
    }
    const listed = [...dead].map(
      ([id, names]) => `  ${id}  (${names.join(", ")})\n    ${removeCommand(SET, id)}`,
    );
    expect(
      listed,
      `Catalog IDs that no source literal or namespaced template produces: ${dead.size}. Remove each from every language with the command under it.\n${listed.join("\n")}`,
    ).toEqual([]);
  });
});

describe("Korean copy", () => {
  it("only the two prescribed Dure version phrases use a bracketed particle", () => {
    const hedged = Object.entries(ko)
      .filter(([, value]) => hasBracketedParticle(value))
      .map(([key, value]) => `${key}: ${value}`);
    expect(
      hedged,
      `${BRACKETED_PARTICLE_FIX}:\n${hedged.join("\n")}`,
    ).toEqual([
      "agents.restart.startsWith: Dure {version}(으)로 시작합니다.",
      "agents.update.paneAction: Dure {version}(으)로 업데이트",
    ]);
  });
});
