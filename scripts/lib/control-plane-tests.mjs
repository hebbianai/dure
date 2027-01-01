// The Rust module declarations are the only assignment of tests to builds.
// A module without a feature builds in both and runs in service.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SOURCE = fileURLToPath(new URL("../../crates/dure-app/control-plane/src/", import.meta.url));
export const LIBRARY_PARTS = ["service", "workflow"];

function declarations(file, workflow) {
  const text = readFileSync(file, "utf8");
  const modules = [];
  const pattern = /^((?:#\[[^\]]*\]\s*)*)(?:pub(?:\(\w+\))? )?mod (\w+);/gm;
  for (const [, attributes, name] of text.matchAll(pattern)) {
    const path = attributes.match(/#\[path\s*=\s*"([^"]+)"/)?.[1];
    let omit;
    if (workflow && attributes.includes('"test-')) {
      // A whole module can disappear or be replaced by just its fixture.
      const gate = attributes.replaceAll(/\s/g, "").match(
        /#\[cfg\(any\(not\(feature="test-(\w+)"\),feature="test-(\w+)"\)\)\]/,
      ) ?? attributes.replaceAll(/\s/g, "").match(
        /#\[cfg_attr\(all\(feature="test-(\w+)",not\(feature="test-(\w+)"\)\),path="[^"]+"\)\]/,
      );
      if (!LIBRARY_PARTS.every((part) => gate?.slice(1).includes(part))) throw new Error(`Unknown test selection for ${name}`);
      omit = gate[1];
    }
    modules.push({ name, path, omit });
  }
  if (workflow && modules.filter(({ omit }) => omit).length * 2 !== (text.match(/feature\s*=\s*"test-/g) ?? []).length) {
    throw new Error("Unrecognized test feature in workflow_tests.rs");
  }
  return modules;
}

export function workflowPrefixes(root = SOURCE) {
  const prefixes = declarations(join(root, "workflow_tests.rs"), true)
    .filter(({ omit }) => omit === "service")
    .map(({ name }) => `workflow_tests::${name}::`);
  if (!prefixes.length) throw new Error("No modules selected for test-workflow");
  return prefixes;
}

export function testsInPart(names, part, prefixes = workflowPrefixes()) {
  return names.filter((name) => prefixes.some((prefix) => name.startsWith(prefix)) === (part === "workflow"));
}

// Only subtract files reached exclusively through an omitted module. Count
// shared fixtures and unknown files in both parts, and include linked sources
// outside src/ even when the host platform would leave them out.
export function omittedSources(root) {
  const omitted = new Map();
  function visit(file, directory, part) {
    if (!existsSync(file)) return;
    if (omitted.has(file)) {
      if (!omitted.get(file) || omitted.get(file) === part) return;
      part = undefined;
    }
    omitted.set(file, part);
    for (const { name, path, omit } of declarations(file, file === join(root, "workflow_tests.rs"))) {
      const folder = join(directory, name);
      const child = path ? resolve(dirname(file), path) : `${folder}.rs`;
      const actual = path || existsSync(child) ? child : join(folder, "mod.rs");
      visit(actual, path ? dirname(actual) : folder, omit ?? part);
    }
  }
  visit(join(root, "lib.rs"), root);
  return omitted;
}
