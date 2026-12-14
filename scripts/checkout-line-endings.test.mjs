// SPDX-License-Identifier: Apache-2.0

// .gitattributes, not each machine's core.autocrlf, decides how every text file
// checks out. A Windows checkout once got CRLF and vitest could not load any
// test that imported a hashbang module (#1866).
import { execFileSync } from "node:child_process";
import { closeSync, openSync, readSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const ENTRY = /^i\/(\S*)\s+w\/\S*\s+attr\/(.*?)\s*\t(.*)$/s;

function trackedTextFiles() {
  return execFileSync("git", ["ls-files", "--eol", "-z"], {
    cwd: root,
    env: withoutLocalGitOverrides(),
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  })
    .split("\0")
    .filter(Boolean)
    .map((entry) => {
      const [, index, attributes, path] = ENTRY.exec(entry);
      return { index, attributes, path };
    })
    .filter((file) => file.index === "lf");
}

function startsWithHashbang(path) {
  const head = Buffer.alloc(2);
  const fd = openSync(join(root, path), "r");
  try {
    readSync(fd, head, 0, 2, 0);
  } finally {
    closeSync(fd);
  }
  return head.toString("latin1") === "#!";
}

const files = trackedTextFiles();

it("no text file leaves its checkout line ending to core.autocrlf", () => {
  expect(files.length).toBeGreaterThan(1000);
  const unpinned = files
    .filter((file) => !/(^| )eol=(lf|crlf)( |$)/.test(file.attributes))
    .map((file) => file.path);
  expect(unpinned).toEqual([]);
});

it("files that start with a hashbang check out with LF", () => {
  const hashbang = files.filter((file) => startsWithHashbang(file.path));
  expect(hashbang.map((file) => file.path)).toContain(
    "cli/lib/dure-cli-channel-launcher.mjs",
  );
  const notLf = hashbang
    .filter((file) => !/(^| )eol=lf( |$)/.test(file.attributes))
    .map((file) => `${file.path} (${file.attributes})`);
  expect(notLf).toEqual([]);
});
