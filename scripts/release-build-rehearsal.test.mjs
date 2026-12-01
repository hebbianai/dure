import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import {
  cargoBuildTimes,
  digestTree,
  RELEASE_BUILD_COMMAND,
  rehearsalReport,
  sccacheCounts,
} from "./release-build-rehearsal.mjs";

const workflow = (file) => parse(fs.readFileSync(new URL(`../.github/workflows/${file}`, import.meta.url), "utf8"));
const rehearsal = workflow("release-build-rehearsal.yml");
const release = workflow("release.yml");
const rehearsalJob = rehearsal.jobs.rehearse;
const step = (job, name) => job.steps.find((entry) => entry.name === name);

describe("release build rehearsal measurements", () => {
  it("reads every release Cargo build's time from a build log, colours and all", () => {
    const log = [
      "\u001b[1m\u001b[32m    Finished\u001b[0m `dev` profile [unoptimized + debuginfo] target(s) in 19.64s",
      "\u001b[1m\u001b[92m    Finished\u001b[0m `release` profile [optimized] target(s) in 4m 18s",
      "    Finished `release` profile [optimized] target(s) in 52.5s",
      "\u001b[1m\u001b[92m    Finished\u001b[0m `release` profile [optimized] target(s) in 14m 09s",
    ].join("\n");
    expect(cargoBuildTimes(log)).toEqual([258_000, 52_500, 849_000]);
  });

  it("digests every staged file and link under the given paths, and skips missing ones", () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-rehearsal-digest-"));
    try {
      fs.mkdirSync(path.join(root, "binaries/nested"), { recursive: true });
      fs.writeFileSync(path.join(root, "binaries/hmux"), "hmux");
      fs.writeFileSync(path.join(root, "binaries/nested/runtime"), "runtime");
      fs.symlinkSync("hmux", path.join(root, "binaries/current"));
      fs.writeFileSync(path.join(root, "dure"), "dure");
      const sha256 = (text) => createHash("sha256").update(text).digest("hex");
      expect(digestTree(root, ["binaries", "dure", "absent"])).toEqual({
        "binaries/current": "-> hmux",
        "binaries/hmux": sha256("hmux"),
        "binaries/nested/runtime": sha256("runtime"),
        dure: sha256("dure"),
      });
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("sums sccache's hits, misses and errors over every language", () => {
    expect(
      sccacheCounts({
        stats: {
          cache_hits: { counts: { Rust: 900, C: 4 } },
          cache_misses: { counts: { Rust: 120 } },
          cache_errors: { counts: {} },
          non_cacheable_compilations: 37,
        },
      }),
    ).toEqual({ hits: 904, misses: 120, errors: 0, notCacheable: 37 });
    expect(sccacheCounts({})).toBeNull();
  });

  const result = (label, overrides = {}) => ({
    label,
    ref: "main",
    commit: "a".repeat(40),
    compileCache: "sccache",
    exitCode: 0,
    durationMs: 30 * 60_000,
    cargoBuildMs: [60_000, 120_000],
    sccache: { hits: 900, misses: 100, errors: 0, notCacheable: 30 },
    freeBytesAfter: 40 * 2 ** 30,
    outputs: { "src-tauri/target/release/dure": "1".repeat(64) },
    proofs: { "artifacts/a/aarch64-apple-darwin/lib": "2".repeat(64) },
    ...overrides,
  });

  it("reports the builds and passes when one commit's builds staged identical bytes", () => {
    const { markdown, differ } = rehearsalReport([
      result("baseline", { compileCache: "none", sccache: null, durationMs: 68 * 60_000 }),
      result("fill", { commit: "b".repeat(40) }),
      result("warm"),
    ]);
    expect(differ).toBe(false);
    expect(markdown).toContain("| baseline | `aaaaaaaaaaaa` | none | 68.0 min | 3.0 min (2) | – | 40.0 GiB |");
    expect(markdown).toContain("| warm | `aaaaaaaaaaaa` | sccache | 30.0 min | 3.0 min (2) | 900 / 100 / 0 | 40.0 GiB |");
    expect(markdown).toContain("- baseline and warm built `aaaaaaaaaaaa` into identical outputs (1 files).");
    expect(markdown).toContain("- Every build produced identical Ghostty VT proofs from the pinned inputs.");
  });

  it("fails when a compile cache changed what one commit staged, and names the files", () => {
    const { markdown, differ } = rehearsalReport([
      result("baseline", { compileCache: "none", sccache: null }),
      result("warm", { outputs: { "src-tauri/target/release/dure": "3".repeat(64) }, proofs: {} }),
    ]);
    expect(differ).toBe(true);
    expect(markdown).toContain("**baseline and warm built `aaaaaaaaaaaa` into different outputs:** `src-tauri/target/release/dure`");
    expect(markdown).toContain("- The Ghostty VT proofs differ between builds (2 distinct sets).");
  });
});

describe("release build rehearsal wiring", () => {
  const build = release.jobs.build;

  it("runs only on dispatch, on the release's hosted runner, read-only and without secrets", () => {
    expect(Object.keys(rehearsal.on)).toEqual(["workflow_dispatch"]);
    expect(rehearsal.permissions).toEqual({ contents: "read" });
    expect(rehearsalJob["runs-on"]).toBe("macos-15");
    expect(rehearsalJob.environment).toBeUndefined();
    expect(JSON.stringify(rehearsal)).not.toMatch(/secrets\.|github\.token|APPLE_|TAURI_SIGNING/);
    for (const entry of rehearsalJob.steps.filter((entry) => entry.uses)) {
      expect(entry.uses).toMatch(/^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
      if (entry.uses.startsWith("actions/checkout@")) expect(entry.with["persist-credentials"]).toBe(false);
    }
  });

  it("sets up the toolchain exactly as the release build does", () => {
    const isolate = step(rehearsalJob, "Isolate release tool state").run;
    for (const line of step(build, "Isolate release tool state").run.trim().split("\n").slice(1)) {
      expect(isolate).toContain(line.trim().replace(/ \\$/, "").replace(/ >> "\$GITHUB_ENV"$/, ""));
    }
    for (const name of ["Isolate Cargo home", "Install the Ghostty VT proof toolchain", "Enable the pinned package manager"]) {
      expect(step(rehearsalJob, name).run, name).toBe(step(build, name).run);
      expect(step(rehearsalJob, name).env, name).toEqual(step(build, name).env);
    }
    const toolchain = (job) => job.steps.find((entry) => entry.uses?.startsWith("dtolnay/rust-toolchain@"));
    expect(toolchain(rehearsalJob)).toEqual(toolchain(build));
  });

  it("runs the release build's own command, only without the bundle", () => {
    const releaseBuild = step(build, "Build signed and notarized beta").run;
    expect(releaseBuild).toContain(`node ../scripts/run-with-foreground-priority.mjs --label "release build" -- ${RELEASE_BUILD_COMMAND.join(" ")} --bundles app`);
  });

  it("builds the source cold, fills the cache from the earlier commit, then builds the source warm", () => {
    const builds = rehearsalJob.steps.filter((entry) => entry.run?.startsWith("node scripts/release-build-rehearsal.mjs build"));
    expect(builds.map((entry) => entry.run.match(/--label (\S+) --ref "\$(\w+)" --compile-cache (\S+)/).slice(1))).toEqual([
      ["baseline", "SOURCE_REF", "none"],
      ["fill", "CACHE_REF", "sccache"],
      ["warm", "SOURCE_REF", "sccache"],
    ]);
    expect(rehearsalJob.env.SOURCE_REF).toBe("${{ inputs.source_ref || github.sha }}");
    expect(rehearsalJob.env.CACHE_REF).toBe("${{ inputs.cache_ref }}");
    expect(step(rehearsalJob, "Compare the builds").if).toBe("always()");
  });

  it("installs sccache only after its archive matched the pinned digest", () => {
    const installer = fs.readFileSync(new URL("./install-pinned-sccache.sh", import.meta.url), "utf8");
    expect(installer).toMatch(/^SCCACHE_VERSION=v\d+\.\d+\.\d+$/m);
    expect(installer).toMatch(/^SCCACHE_SHA256=[0-9a-f]{64}$/m);
    expect(installer.indexOf("shasum -a 256 -c")).toBeGreaterThan(-1);
    expect(installer.indexOf("shasum -a 256 -c")).toBeLessThan(installer.indexOf("tar -xzf"));
  });
});
