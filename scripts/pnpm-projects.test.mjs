// SPDX-License-Identifier: Apache-2.0
import { execFileSync } from "node:child_process";
import { realpathSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const root = realpathSync(resolve(import.meta.dirname, ".."));
const folders = execFileSync("git", ["ls-files", "-z", "pnpm-lock.yaml", "**/pnpm-lock.yaml"], { cwd: root, encoding: "utf8" })
  .split("\0").filter(Boolean).map(dirname);

describe("every folder with its own pnpm-lock.yaml", () => {
  it("includes the root and the phone", () => {
    expect(folders).toEqual(expect.arrayContaining([".", "mobile"]));
  });

  // Dependabot updates with `pnpm update -r`, and an install in a folder that
  // belongs to another project installs that one (#5485).
  it.each(folders)("%s is a pnpm project of its own", (folder) => {
    const cwd = resolve(root, folder);
    const listed = execFileSync("corepack", ["pnpm", "list", "-r", "--depth", "-1", "--json"], {
      cwd, encoding: "utf8", env: { ...process.env, npm_config_engine_strict: "false" }, shell: process.platform === "win32",
    });
    expect(JSON.parse(listed).map(({ path }) => path)).toEqual([cwd]);
  });
});
