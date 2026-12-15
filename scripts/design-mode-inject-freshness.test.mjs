// Checks that the inject bundle (src/generated/designModeInject.js) matches its
// sources.
//
// Why: committing generated output (this repository does the same with
// src/contracts/generated) has one risk, silent drift. Change the picker or a
// collector without rebuilding the bundle, and Dure's own window (stage A) runs
// the new code while the window of the person's app (stage B) runs the old
// one. The two windows then disagree, which is what sharing the judgement in
// one module was meant to prevent.
//
// How: build the bundle again and compare the bytes. A hash written into the
// file passes when someone forgets to update it; a rebuild cannot be fooled.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const committed = join(repoRoot, "src", "generated", "designModeInject.js");
const viteCli = join(
  dirname(fileURLToPath(import.meta.resolve("vite/package.json"))),
  "bin",
  "vite.js",
);

describe("design mode inject bundle", () => {
  it("the committed bundle matches its sources", () => {
    const output = mkdtempSync(join(tmpdir(), "dure-inject-"));
    try {
      execFileSync(
        process.execPath,
        [
          viteCli,
          "build",
          "--config",
          "vite.inject.config.ts",
          "--outDir",
          output,
        ],
        {
          cwd: repoRoot,
          encoding: "utf8",
          env: withoutLocalGitOverrides(process.env),
          timeout: 180_000,
        },
      );
      const rebuilt = readFileSync(join(output, "designModeInject.js"), "utf8");
      const onDisk = readFileSync(committed, "utf8");
      if (rebuilt !== onDisk) {
        throw new Error(
          "The inject bundle differs from its sources. Run `pnpm design-mode:bundle` and commit the result.",
        );
      }
      expect(rebuilt).toBe(onDisk);
    } finally {
      rmSync(output, { recursive: true, force: true });
    }
  });

  it("the bundle is an IIFE and does not rely on the app's module system", () => {
    const bundle = readFileSync(committed, "utf8");
    // A leftover import or export would stop it from running on an arbitrary page.
    expect(bundle).not.toMatch(/^\s*import\s/m);
    expect(bundle).not.toMatch(/^\s*export\s/m);
    expect(bundle).toContain("__DURE_DESIGN_MODE__");
  });
});
