// SPDX-License-Identifier: Apache-2.0

// .gitattributes, not each machine's core.autocrlf, decides how every text file
// checks out. A Windows checkout once got CRLF and vitest could not load any
// test that imported a hashbang module (#1866).
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const ENTRY = /^i\/(\S*)\s+w\/\S*\s+attr\/(.*?)\s*\t(.*)$/s;
// -text checks out the committed bytes; eol= names the line ending.
const PINNED = /(^| )(-text|eol=(lf|crlf))( |$)/;
const CHECKS_OUT_LF = /(^| )(-text|eol=lf)( |$)/;

function git(args) {
  return execFileSync("git", args, {
    cwd: root,
    env: withoutLocalGitOverrides(),
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
}

/** Tracked files committed as text with LF, and their checkout attributes. */
function committedTextFiles() {
  return git(["ls-files", "--eol", "-z"])
    .split("\0")
    .filter(Boolean)
    .map((entry) => {
      const [, index, attributes, path] = ENTRY.exec(entry);
      return { index, attributes, path };
    })
    .filter((file) => file.index === "lf");
}

/** Paths whose committed content starts with "#!". */
function committedHashbangPaths() {
  // Each match prints path\0line\0text\n, and the text holds no newline.
  const [first, ...rest] = git([
    "grep", "--cached", "-I", "-n", "-z", "-e", "^#!",
  ]).split("\0");
  const paths = new Set();
  let path = first;
  for (let i = 0; i + 1 < rest.length; i += 2) {
    if (rest[i] === "1") paths.add(path);
    path = rest[i + 1].slice(rest[i + 1].indexOf("\n") + 1);
  }
  return paths;
}

const files = committedTextFiles();

it("no text file leaves its checkout line ending to core.autocrlf", () => {
  expect(files.length).toBeGreaterThan(1000);
  const unpinned = files
    .filter((file) => !PINNED.test(file.attributes))
    .map((file) => file.path);
  expect(unpinned).toEqual([]);
});

it("files that start with a hashbang check out with LF", () => {
  const hashbang = committedHashbangPaths();
  expect(hashbang).toContain("cli/lib/dure-cli-channel-launcher.mjs");
  const notLf = files
    .filter((file) => hashbang.has(file.path))
    .filter((file) => !CHECKS_OUT_LF.test(file.attributes))
    .map((file) => `${file.path} (${file.attributes})`);
  expect(notLf).toEqual([]);
});
