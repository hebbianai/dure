import path from "node:path/posix";
import { declaredModules } from "./rust-module-conditions.mjs";

// Cargo finds these targets by itself: a file, or each file and each folder's
// main.rs in a directory.
const TARGET_FILES = ["src/lib.rs", "src/main.rs", "build.rs"];
const TARGET_DIRECTORIES = ["src/bin", "tests", "examples", "benches"];
const NAMED_TARGET = /^\s*(?:path|build)\s*=\s*"([^"]+\.rs)"/gm;
const INCLUDED_FILE = /\binclude(?:_str|_bytes)?!\(\s*"([^"]+\.rs)"/g;

const captures = (text, pattern) => [...text.matchAll(pattern)].map((match) => match[1]);

function crateRoots(files) {
  const roots = [];
  for (const [manifest, text] of files) {
    if (path.basename(manifest) !== "Cargo.toml") continue;
    const crate = path.dirname(manifest);
    roots.push(...[...TARGET_FILES, ...captures(text, NAMED_TARGET)].map((target) => path.join(crate, target)));
    for (const directory of TARGET_DIRECTORIES) {
      const prefix = `${path.join(crate, directory)}/`;
      const targets = [...files.keys()].filter(
        (file) => file.startsWith(prefix) && /^(?:[^/]+|[^/]+\/main)\.rs$/.test(file.slice(prefix.length)),
      );
      roots.push(...targets);
    }
  }
  return roots;
}

/**
 * The Rust files no crate compiles, because nothing declares them as a module:
 * their code and tests are left out without a word. `files` maps the path of
 * every Cargo.toml and Rust file to its text.
 *
 * A declaration counts for whatever platform or feature it is. One that stands
 * in a file with inline modules is looked up in each one's folder as well.
 */
export function undeclaredRustFiles(files) {
  const declared = new Set();
  // Each file with the folder its own modules are in.
  const pending = crateRoots(files).map((file) => [file, path.dirname(file)]);
  while (pending.length > 0) {
    const [file, folder] = pending.pop();
    if (declared.has(file) || !files.has(file)) continue;
    declared.add(file);
    const beside = path.dirname(file);
    const text = files.get(file);
    const modules = declaredModules(text);
    const folders = [folder, ...modules.filter(({ inline }) => inline).map(({ name }) => path.join(folder, name))];
    const named = captures(text, INCLUDED_FILE).map((target) => path.join(beside, target));
    for (const { name, path: target } of modules.filter(({ inline }) => !inline)) {
      if (target) named.push(...[beside, ...folders].map((from) => path.join(from, target)));
      for (const own of folders.map((from) => path.join(from, name))) {
        pending.push([`${own}.rs`, own], [path.join(own, "mod.rs"), own]);
      }
    }
    pending.push(...named.map((target) => [target, path.dirname(target)]));
  }
  return [...files.keys()].filter((file) => file.endsWith(".rs") && !declared.has(file)).sort();
}
