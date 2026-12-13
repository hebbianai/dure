import path from "node:path/posix";
import { declaredModules, moduleFiles } from "./rust-module-conditions.mjs";

// Cargo finds these targets by itself in each crate: a file, or each file and
// each folder's main.rs in a directory.
const SOURCE = "src";
const TARGET_FILES = [path.join(SOURCE, "lib.rs"), path.join(SOURCE, "main.rs"), "build.rs"];
const TARGET_DIRECTORIES = [path.join(SOURCE, "bin"), "tests", "examples", "benches"];
const NAMED_TARGET = /^\s*(?:path|build)\s*=\s*"([^"]+\.rs)"/gm;
const INCLUDED_SOURCE = /\binclude!\(\s*"([^"]+\.rs)"/g;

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
 * A declaration counts for whatever platform or feature it is, and a target
 * also when its manifest turns it off. One in a file with inline modules is
 * looked up in each one's folder as well, one level deep.
 */
export function undeclaredRustFiles(files) {
  const declared = new Set();
  const followed = new Set();
  // Each file with the folder its own modules are in. A file can be reached
  // in two ways, such as from a test by #[path], that differ in the folder.
  const pending = crateRoots(files).map((file) => [file, path.dirname(file)]);
  while (pending.length > 0) {
    const [file, folder] = pending.pop();
    const way = `${file}\0${folder}`;
    if (followed.has(way) || !files.has(file)) continue;
    followed.add(way);
    declared.add(file);
    const beside = path.dirname(file);
    const text = files.get(file);
    const modules = declaredModules(text);
    const nested = modules.filter(({ inline }) => inline).map(({ name }) => path.join(folder, name));
    for (const module of modules.filter(({ inline }) => !inline)) {
      for (const [from, own] of [[beside, folder], ...nested.map((inner) => [inner, inner])]) {
        for (const target of moduleFiles(module, from, own)) {
          pending.push([target, module.path ? path.dirname(target) : path.join(own, module.name)]);
        }
      }
    }
    for (const included of captures(text, INCLUDED_SOURCE)) {
      const target = path.join(beside, included);
      pending.push([target, path.dirname(target)]);
    }
  }
  return [...files.keys()].filter((file) => file.endsWith(".rs") && !declared.has(file)).sort();
}
