import { mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { isEntryPoint } from "../cli/lib/process-exit.mjs";

const started = process.argv[1];
const roots = [];
afterEach(() => {
  process.argv[1] = started;
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

describe("the module Node was started with", () => {
  it("is what Node says it is", () => {
    expect(isEntryPoint({ main: true, url: "file:///unused" })).toBe(true);
    expect(isEntryPoint({ main: false, url: pathToFileURL(started).href })).toBe(false);
  });

  // An SSH server's own Node runs the orchestration programs, and before 24.2
  // it has no `import.meta.main`.
  it("is found by its path where Node doesn't say, also through a link and with a space", () => {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "dure entry ")));
    roots.push(root);
    const program = join(root, "program.mjs");
    const other = join(root, "other.mjs");
    writeFileSync(program, "");
    writeFileSync(other, "");
    symlinkSync(root, join(root, "linked"), "junction");
    for (const path of [program, join(root, "linked", "program.mjs")]) {
      process.argv[1] = path;
      expect(isEntryPoint({ url: pathToFileURL(program).href })).toBe(true);
      expect(isEntryPoint({ url: pathToFileURL(other).href })).toBe(false);
    }
    process.argv[1] = undefined;
    expect(isEntryPoint({ url: pathToFileURL(program).href })).toBe(false);
  });
});
