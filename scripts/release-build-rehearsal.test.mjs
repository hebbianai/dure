import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import { spawnSync } from "node:child_process";
import {
  cargoBuildTimes,
  digestTree,
  guardedBuildCommand,
  RELEASE_BUILD_COMMAND,
  rehearsalReport,
  sccacheCounts,
} from "./release-build-rehearsal.mjs";

const workflow = (file) => parse(fs.readFileSync(new URL(`../.github/workflows/${file}`, import.meta.url), "utf8"));
const rehearsal = workflow("release-build-rehearsal.yml");
const rehearsalBuild = workflow("release-build-rehearsal-build.yml");
const release = workflow("release.yml");
const rehearsalJob = rehearsalBuild.jobs.build;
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

  it("runs its own sccache server in the guarded tree, builds once it listens, then records and stops it", () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-rehearsal-sccache-"));
    try {
      const executable = (name, body) => fs.writeFileSync(path.join(root, name), `#!/bin/sh\n${body}\n`, { mode: 0o755 });
      // A foreground server that listens after a moment and runs until asked to stop.
      executable(
        "sccache",
        [
          'dir=$(dirname "$0")',
          'if [ "${SCCACHE_START_SERVER:-}" = 1 ]; then',
          '  [ "$SCCACHE_IDLE_TIMEOUT" = 0 ] || exit 9',
          '  sleep 0.3; touch "$dir/up"',
          '  while [ ! -e "$dir/stop" ]; do sleep 0.05; done',
          '  echo server-stopped >> "$dir/events"; exit 0',
          "fi",
          'case "$*" in',
          '  "--show-stats --stats-format json") echo \'{"stats":{"cache_hits":{"counts":{"Rust":5}}}}\' ;;',
          '  "--stop-server") touch "$dir/stop" ;;',
          "  *) exit 7 ;;",
          "esac",
        ].join("\n"),
      );
      executable("nc", '[ -e "$(dirname "$0")/up" ]');
      const stats = path.join(root, "stats.json");
      const [shell, ...wrapper] = guardedBuildCommand("sccache", stats).slice(0, 5);
      expect(guardedBuildCommand("sccache", stats).slice(5)).toEqual([...RELEASE_BUILD_COMMAND, "--no-bundle"]);
      const build = ["sh", "-c", `test -e "${root}/up" && echo build >> "${root}/events"; exit 3`];
      const result = spawnSync(shell, [...wrapper, ...build], {
        encoding: "utf8",
        env: { PATH: `${root}:/usr/bin:/bin` },
      });
      expect(result.status, result.stderr).toBe(3);
      expect(fs.readFileSync(path.join(root, "events"), "utf8").trim().split("\n")).toEqual(["build", "server-stopped"]);
      expect(sccacheCounts(JSON.parse(fs.readFileSync(stats, "utf8")))).toMatchObject({ hits: 5 });
      expect(guardedBuildCommand("none", stats)).toEqual([...RELEASE_BUILD_COMMAND, "--no-bundle"]);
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
    expect(Object.keys(rehearsalBuild.on)).toEqual(["workflow_call"]);
    for (const definition of [rehearsal, rehearsalBuild]) {
      expect(definition.permissions).toEqual({ contents: "read" });
      expect(JSON.stringify(definition)).not.toMatch(/secrets\.|github\.token|APPLE_|TAURI_SIGNING/);
      for (const job of Object.values(definition.jobs)) {
        expect(job.environment).toBeUndefined();
        for (const entry of (job.steps ?? []).filter((entry) => entry.uses)) {
          expect(entry.uses).toMatch(/^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
          if (entry.uses.startsWith("actions/checkout@")) expect(entry.with["persist-credentials"]).toBe(false);
        }
      }
    }
    expect(rehearsalJob["runs-on"]).toBe("macos-15");
  });

  it("sets up the toolchain exactly as the release build does", () => {
    const isolate = step(rehearsalJob, "Isolate release tool state").run;
    for (const line of step(build, "Isolate release tool state").run.trim().split("\n").slice(1)) {
      expect(isolate).toContain(line.trim().replace(/ \\$/, "").replace(/ >> "\$GITHUB_ENV"$/, ""));
    }
    for (const name of ["Isolate Cargo home", "Install the Ghostty VT proof toolchain", "Enable the pinned package manager"]) {
      // The release build runs beside the workflow's commit, in its source folder.
      const release = step(build, name).run.replace("node ../scripts/", "node scripts/");
      expect(step(rehearsalJob, name).run, name).toBe(release);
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
    const source = "${{ inputs.source_ref || github.sha }}";
    const { baseline, fill, warm, report } = rehearsal.jobs;
    for (const job of [baseline, fill, warm]) expect(job.uses).toBe("./.github/workflows/release-build-rehearsal-build.yml");
    expect(baseline.with).toEqual({ label: "baseline", ref: source, compile_cache: "none" });
    expect(fill.with).toEqual({ label: "fill", ref: "${{ inputs.cache_ref }}", compile_cache: "sccache", save_cache: true });
    expect(warm.with).toEqual({ label: "warm", ref: source, compile_cache: "sccache", restore_cache: true });
    // One build after another, so main and release runs can take the runner between them.
    expect([baseline.needs, fill.needs, warm.needs]).toEqual([undefined, "baseline", "fill"]);
    expect(report.needs).toEqual(["baseline", "fill", "warm"]);
    expect(report.if).toBe("always()");
    expect(step(rehearsalJob, "Build").run).toBe(
      'node scripts/release-build-rehearsal.mjs build --label "$LABEL" --ref "$REF" --compile-cache "$COMPILE_CACHE" --out "$RUNNER_TEMP/rehearsal/$LABEL.json"',
    );
    // The warm build starts from exactly the cache the fill build saved in this run.
    const saved = step(rehearsalJob, "Save the cache for a later build");
    const restored = step(rehearsalJob, "Restore the cache an earlier build saved");
    expect(saved.with.name).toBe(restored.with.name);
    expect(saved.with.path).toBe(restored.with.path);
    expect(rehearsalBuild.env.CACHE_ARTIFACT).toBe("release-build-rehearsal-cache-${{ github.run_id }}");
  });

  it("compares only the builds' records, in order, and only those a build wrote", () => {
    const compare = step(rehearsal.jobs.report, "Compare the builds");
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-rehearsal-report-"));
    try {
      const results = path.join(root, "rehearsal");
      const bin = path.join(root, "bin");
      fs.mkdirSync(results);
      fs.mkdirSync(bin);
      // What the artifacts hold once merged when the fill build failed: it
      // still wrote its record and its cache statistics, and the warm build,
      // which needs it, never ran.
      for (const name of ["baseline.json", "baseline.log", "fill.json", "fill.sccache.json", "fill.log"]) {
        fs.writeFileSync(path.join(results, name), "{}");
      }
      const node = path.join(bin, "node");
      fs.writeFileSync(node, '#!/bin/sh\nprintf "%s\\n" "$@"\n');
      fs.chmodSync(node, 0o755);
      const ran = spawnSync("bash", ["-e", "-c", compare.run], {
        encoding: "utf8",
        env: { PATH: `${bin}:${process.env.PATH}`, RUNNER_TEMP: root },
      });
      expect(ran.status, ran.stderr).toBe(0);
      expect(ran.stdout.trim().split("\n")).toEqual([
        "scripts/release-build-rehearsal.mjs",
        "report",
        path.join(results, "baseline.json"),
        path.join(results, "fill.json"),
      ]);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("gives every artifact transfer a bounded second attempt, so a transient timeout loses no build", () => {
    const transfers = rehearsalJob.steps.filter((entry) => /^actions\/(upload|download)-artifact@/.test(entry.uses ?? ""));
    const first = transfers.filter((entry) => entry.id);
    expect(first.map((entry) => entry.id).sort()).toEqual(["restore", "result", "save"]);
    for (const attempt of first) {
      expect(attempt["continue-on-error"], attempt.id).toBe(true);
      expect(attempt["timeout-minutes"], attempt.id).toBeGreaterThan(0);
      const retry = rehearsalJob.steps[rehearsalJob.steps.indexOf(attempt) + 1];
      expect(retry.if, attempt.id).toContain(`steps.${attempt.id}.outcome == 'failure'`);
      expect(retry.uses, attempt.id).toBe(attempt.uses);
      expect(retry["timeout-minutes"], attempt.id).toBe(attempt["timeout-minutes"]);
      expect(retry["continue-on-error"], attempt.id).toBeUndefined();
      // An upload's second attempt replaces whatever the first one left.
      const overwrite = attempt.uses.startsWith("actions/upload-artifact@") ? { overwrite: true } : {};
      expect(retry.with, attempt.id).toEqual({ ...attempt.with, ...overwrite });
    }
  });

  it("installs sccache only after its archive matched the pinned digest", () => {
    const installer = fs.readFileSync(new URL("./install-pinned-sccache.sh", import.meta.url), "utf8");
    expect(installer).toMatch(/^SCCACHE_VERSION=v\d+\.\d+\.\d+$/m);
    expect(installer).toMatch(/^SCCACHE_SHA256=[0-9a-f]{64}$/m);
    expect(installer.indexOf("shasum -a 256 -c")).toBeGreaterThan(-1);
    expect(installer.indexOf("shasum -a 256 -c")).toBeLessThan(installer.indexOf("tar -xzf"));
  });
});
