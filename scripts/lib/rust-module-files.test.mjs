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
    "    mod deeper {",
    "        mod deepest;",
    "    }",
    "}",
    '#[path = "other"]',
    "mod renamed {",
    "    mod inside;",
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
    ["app/src/named.rs", "// left over: the module is elsewhere"],
    ["app/src/included.rs", "mod beside_it;"],
    ["app/src/beside_it.rs", ""],
    ["app/src/tests/nested.rs", ""],
    ["app/src/tests/deeper/deepest.rs", "mod child;"],
    ["app/src/tests/deeper/deepest/child.rs", ""],
    ["app/src/tests/deepest.rs", "// left over: the module is one folder deeper"],
    ["app/src/other/inside.rs", ""],
    ["app/src/renamed/inside.rs", "// left over: the module is in other"],
    ["app/src/left_out.rs", "mod below_it;"],
    ["app/src/left_out/below_it.rs", ""],
    ["app/src/bin/command.rs", ""],
    // Reaches plain.rs in another way than the library does.
    ["app/tests/suite.rs", 'mod support;\n#[path = "../src/plain.rs"]\nmod plain;\nconst TEXT: &str = include_str!("../src/read.rs");'],
    ["app/src/read.rs", "// only read as text"],
    ["app/tests/support/mod.rs", ""],
    ["app/tests/unused/helper.rs", ""],
    ["app/tools/tool.rs", ""],
  ]);
  expect(undeclaredRustFiles(files)).toEqual([
    "app/src/left_out.rs",
    "app/src/left_out/below_it.rs",
    "app/src/named.rs",
    "app/src/read.rs",
    "app/src/renamed/inside.rs",
    "app/src/tests/deepest.rs",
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
  const hint =
    "No crate seems to compile these files. Declare each one with `mod`, or delete it if it is left over. If it is declared, teach rust-module-files.mjs how.";
  expect(undeclaredRustFiles(files), hint).toEqual([]);
});
