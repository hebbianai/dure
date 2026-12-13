import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";
import { withoutLocalGitOverrides } from "./git-environment.mjs";
import { undeclaredRustFiles } from "./rust-module-files.mjs";

const root = resolve(fileURLToPath(new URL("../..", import.meta.url)));

it("finds the Rust files no module declares", () => {
  const library = [
    "mod plain;",
    "pub(crate) mod folder;",
    '#[path = "elsewhere/named.rs"]',
    "mod named;",
    'include!("included.rs");',
    "// mod left_out;",
    "#[cfg(test)]",
    "mod tests {",
    "    mod nested;",
    "}",
  ];
  const files = new Map([
    ["app/Cargo.toml", '[[bin]]\nname = "tool"\npath = "tools/tool.rs"\n'],
    ["app/build.rs", ""],
    ["app/src/lib.rs", library.join("\n")],
    ["app/src/plain.rs", "mod child;"],
    ["app/src/plain/child.rs", ""],
    ["app/src/folder/mod.rs", "mod sibling;"],
    ["app/src/folder/sibling.rs", ""],
    ["app/src/elsewhere/named.rs", ""],
    ["app/src/included.rs", "mod beside_it;"],
    ["app/src/beside_it.rs", ""],
    ["app/src/tests/nested.rs", ""],
    ["app/src/left_out.rs", "mod below_it;"],
    ["app/src/left_out/below_it.rs", ""],
    ["app/src/bin/command.rs", ""],
    ["app/tests/suite.rs", "mod support;"],
    ["app/tests/support/mod.rs", ""],
    ["app/tests/unused/helper.rs", ""],
    ["app/tools/tool.rs", ""],
  ]);
  expect(undeclaredRustFiles(files)).toEqual([
    "app/src/left_out.rs",
    "app/src/left_out/below_it.rs",
    "app/tests/unused/helper.rs",
  ]);
});

it("a crate compiles every Rust file of the repository", () => {
  const tracked = execFileSync("git", ["ls-files", "-z", "--", "*.rs", "*Cargo.toml"], {
    cwd: root,
    env: withoutLocalGitOverrides(),
    encoding: "utf8",
  })
    .split("\0")
    .filter((file) => file && existsSync(join(root, file)));
  expect(tracked.length).toBeGreaterThan(1000);
  const files = new Map(tracked.map((file) => [file, readFileSync(join(root, file), "utf8")]));
  const hint = "Nothing compiles these files. Declare each one with `mod`, or delete it.";
  expect(undeclaredRustFiles(files), hint).toEqual([]);
});
