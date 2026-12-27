import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import * as ts from "typescript/ast";
import { describe, expect, it } from "vitest";
import {
  forEachChild,
  isStringLiteralLike,
  parseSource,
  syntaxErrorOf,
  transpileSource,
} from "./typescript-source.mjs";

const REPOSITORY = new URL("../../", import.meta.url);
const compilerOf = (directory) =>
  JSON.parse(fs.readFileSync(new URL(`${directory}package.json`, REPOSITORY), "utf8")).devDependencies.typescript;

function stringsIn(file) {
  const strings = [];
  const visit = (node) => {
    if (isStringLiteralLike(node)) strings.push(node.text);
    forEachChild(node, visit);
  };
  visit(file);
  return strings;
}

describe("the TypeScript compiler", () => {
  it("is one exact version for the desktop and mobile clients, which check the same files", () => {
    expect(compilerOf("")).toMatch(/^\d+\.\d+\.\d+$/);
    expect(compilerOf("mobile/")).toBe(compilerOf(""));
  });
});

describe("a checkout with the packages from before TypeScript 7", () => {
  it("is told to install", () => {
    const checkout = fs.mkdtempSync(path.join(os.tmpdir(), "dure-older-typescript-"));
    try {
      const older = path.join(checkout, "node_modules", "typescript");
      fs.mkdirSync(older, { recursive: true });
      fs.writeFileSync(path.join(older, "package.json"), '{"name":"typescript","version":"5.8.3","main":"index.js"}');
      fs.writeFileSync(path.join(older, "index.js"), "");
      const script = path.join(checkout, "typescript-source.mjs");
      fs.copyFileSync(new URL("./typescript-source.mjs", import.meta.url), script);
      const run = spawnSync(process.execPath, [script], { encoding: "utf8" });
      expect(run.status).toBe(1);
      expect(run.stderr).toContain("older TypeScript or none: run `pnpm install --frozen-lockfile`.");
    } finally {
      fs.rmSync(checkout, { recursive: true, force: true });
    }
  });
});

describe("parseSource", () => {
  it("takes the language from the file name, or from the kind it is given", () => {
    const component = "const a = <b>text</b>;";
    const elementIn = (file) => {
      let found = false;
      const visit = (node) => {
        found ||= ts.isJsxElement(node);
        forEachChild(node, visit);
      };
      visit(file);
      return found;
    };
    expect(elementIn(parseSource("a.tsx", component))).toBe(true);
    expect(elementIn(parseSource("a.ts", component))).toBe(false);
    expect(elementIn(parseSource("a.ts", component, ts.ScriptKind.TSX))).toBe(true);
  });

  it("counts positions in UTF-16 units, as JavaScript strings do", () => {
    const text = 'const a = "가나😀"; const b = "last";';
    const last = parseSource("a.mjs", text).statements[1].declarationList.declarations[0].initializer;
    expect(text.slice(last.getStart(), last.end)).toBe('"last"');
  });
});

describe("forEachChild", () => {
  it("leaves out what the compiler makes from the JSDoc of a JavaScript file", () => {
    const text = '/** @type {import("./only-a-type.mjs").Kind} */\nexport const a = read("./read.mjs");\n';
    expect(stringsIn(parseSource("a.mjs", text))).toEqual(["./read.mjs"]);
  });

  it("stops at the first value a visitor returns", () => {
    const file = parseSource("a.mjs", "a; b; c;");
    const seen = [];
    const found = forEachChild(file, (node) => {
      seen.push(node.getText());
      return node.getText() === "b;" ? "found" : undefined;
    });
    expect(found).toBe("found");
    expect(seen).toEqual(["a;", "b;"]);
  });
});

describe("syntaxErrorOf", () => {
  it("says what is wrong with a file that does not parse", () => {
    expect(syntaxErrorOf("a.mjs", "const = 1;")).toMatch(/expected/);
  });

  it("accepts a module that parses, whatever its types and names", () => {
    expect(syntaxErrorOf("a.mjs", '#!/usr/bin/env node\nimport a from "./missing.mjs";\nawait a(missing);\n')).toBeNull();
    expect(syntaxErrorOf("a.cjs", "module.exports = require('./missing.cjs');\n")).toBeNull();
  });
});

describe("transpileSource", () => {
  it("removes the types and keeps modules and modern syntax", () => {
    expect(transpileSource("a.ts", "export const a = (b?: { c: number }): number => b?.c ?? 1;")).toBe(
      "export const a = (b) => b?.c ?? 1;\n",
    );
  });
});
