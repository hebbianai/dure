// Reads which modules a Rust source declares, in which files, and on which
// platforms. rust-module-files.mjs builds on it to list the files a crate compiles.
import { join } from "node:path/posix";

// The attributes in front of an item, read backwards from it: comments, doc
// comments and attributes that span lines may stand between them.
function attributesBefore(source, end) {
  const attributes = [];
  let rest = source.slice(0, end).trimEnd();
  for (;;) {
    const line = rest.slice(rest.lastIndexOf("\n") + 1).trim();
    if (line.startsWith("//")) {
      rest = rest.slice(0, rest.lastIndexOf(line)).trimEnd();
      continue;
    }
    const comment = /\]\s*(\/\/.*)$/.exec(line);
    if (comment) rest = rest.slice(0, rest.length - comment[1].length).trimEnd();
    if (!rest.endsWith("]")) return attributes;
    let depth = 0;
    let at = rest.length;
    do {
      at -= 1;
      if (rest[at] === "]") depth += 1;
      if (rest[at] === "[") depth -= 1;
    } while (depth > 0 && at > 0);
    if (rest[at - 1] !== "#") return attributes;
    attributes.push(rest.slice(at + 1, -1).replaceAll(/\s+/g, " ").trim());
    rest = rest.slice(0, at - 1).trimEnd();
  }
}

/**
 * The modules a Rust source declares: { name, inline, path, conditions }. `path`
 * is its #[path], `conditions` the text of its cfg attributes.
 */
export function declaredModules(source) {
  return [...source.matchAll(/^[ \t]*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*([;{])/gm)].map((match) => {
    const attributes = attributesBefore(source, match.index);
    return {
      name: match[1],
      inline: match[2] === "{",
      path: attributes.map((text) => /^path = "([^"]+)"$/.exec(text)?.[1]).find(Boolean) ?? null,
      conditions: attributes.filter((text) => text.startsWith("cfg(")).join(" "),
    };
  });
}

/**
 * The files a declared module may be in: its #[path] from the folder `beside`
 * which it is declared, or its name in the `folder` of the declaring file's
 * modules.
 */
export function moduleFiles({ name, path }, beside, folder) {
  return path ? [join(beside, path)] : [join(folder, `${name}.rs`), join(folder, name, "mod.rs")];
}
