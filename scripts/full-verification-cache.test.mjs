import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { parse } from "yaml";

import {
  ARCHIVE,
  CACHED_PARTS,
  CACHE_PREFIX,
  DOWNLOAD,
  STAGING,
  WORKFLOW,
  cacheKeys,
  cleanNight,
  dependencyNames,
  leasedTarget,
  moveContents,
  newestCopy,
  packFolder,
  prune,
  reportLine,
  run,
  unpackArchive,
  weekOf,
} from "./full-verification-cache.mjs";

const MiB = 1024 ** 2;
const RUST = "0123456789abcdef";
const ZSTD = spawnSync("zstd", ["--version"]).status === 0;
// Tuesday, 22 December 2026, at the night's start; that week began on Sunday the 20th.
const TUESDAY = new Date("2026-12-22T14:23:00Z");
const SUNDAY = new Date("2026-12-27T14:23:00Z");

const lock = (packages) =>
  `version = 4\n\n${packages
    .map(({ name, version, source }) => `[[package]]\nname = "${name}"\nversion = "${version}"\n${source ? `source = "${source}"\n` : ""}`)
    .join("\n")}`;
const REGISTRY = "registry+https://github.com/rust-lang/crates.io-index";
const appLock = (overrides = {}) =>
  lock([
    { name: "dure-control-plane", version: overrides.own ?? "0.3.20" },
    { name: "proc-macro2", version: "1.0.92", source: REGISTRY },
    { name: "serde", version: overrides.serde ?? "1.0.228", source: REGISTRY },
    // Its library is `debug_unreachable`.
    { name: "new_debug_unreachable", version: "1.0.6", source: REGISTRY },
  ]);

// The desktop app builds a vendored `tauri-runtime`; the phone app's comes from crates.io.
const desktopLock = lock([{ name: "dure", version: "0.3.20" }, { name: "tauri-runtime", version: "2.9.1" }]);
const mobileLock = lock([{ name: "tauri-runtime", version: "2.9.1", source: REGISTRY }]);

const folders = [];
const scratch = () => {
  const folder = fs.mkdtempSync(path.join(os.tmpdir(), "full-verification-cache-"));
  folders.push(folder);
  return folder;
};
afterEach(() => {
  for (const folder of folders.splice(0)) fs.rmSync(folder, { recursive: true, force: true });
});
const write = (file, text = "") => {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
};
const tree = (root) =>
  fs
    .readdirSync(root, { recursive: true, withFileTypes: true })
    .filter((entry) => !entry.isDirectory())
    .map((entry) => path.relative(root, path.join(entry.parentPath, entry.name)))
    .sort();

describe("the keys of a part's copy", () => {
  const keys = (changes = {}) =>
    cacheKeys({
      part: "app-core",
      workflowText: "name: Full verification of main\n",
      lockfiles: [{ file: "crates/dure-app/Cargo.lock", text: appLock() }],
      target: `/runner/_hebbian-ci-targets-v1/verify/${RUST}/target`,
      now: TUESDAY,
      ...changes,
    });

  it("restores the newest copy for the part, toolchain, workflow file and week", () => {
    const { key, restoreKey } = keys();
    expect(restoreKey).toMatch(new RegExp(`^${CACHE_PREFIX}-app-core-[0-9a-f]{12}-${RUST}-w20261220-$`));
    expect(key).toMatch(new RegExp(`^${restoreKey}[0-9a-f]{12}$`));
    expect(keys({ part: "hmux-and-desktop" }).key).toBe(key.replace("-app-core-", "-hmux-and-desktop-"));
  });

  it("takes a new key when a dependency changes, not when the repository's own version does", () => {
    const { key, restoreKey } = keys();
    expect(keys({ lockfiles: [{ file: "crates/dure-app/Cargo.lock", text: appLock({ own: "0.3.21" }) }] }).key).toBe(key);
    const bumped = keys({ lockfiles: [{ file: "crates/dure-app/Cargo.lock", text: appLock({ serde: "1.0.229" }) }] });
    expect(bumped.key).not.toBe(key);
    expect(bumped.restoreKey).toBe(restoreKey);
  });

  it("restores nothing of another toolchain, workflow file or week", () => {
    const { restoreKey } = keys();
    expect(keys({ workflowText: "name: changed\n" }).restoreKey).not.toBe(restoreKey);
    expect(keys({ target: `/runner/_hebbian-ci-targets-v1/verify/${"f".repeat(16)}/target` }).restoreKey).not.toBe(restoreKey);
    expect(keys({ now: SUNDAY }).restoreKey).not.toBe(restoreKey);
  });

  it("starts each week on the Sunday, in UTC", () => {
    expect(weekOf(new Date("2026-12-20T00:00:00Z"))).toBe("20261220");
    expect(weekOf(new Date("2026-12-26T23:59:59Z"))).toBe("20261220");
    expect(weekOf(new Date("2027-01-02T14:23:00Z"))).toBe("20261227");
  });

  it("builds without the cache on the Sunday night run only", () => {
    expect(cleanNight({ event: "schedule", now: SUNDAY })).toBe(true);
    expect(cleanNight({ event: "schedule", now: TUESDAY })).toBe(false);
    expect(cleanNight({ event: "workflow_dispatch", now: SUNDAY })).toBe(false);
  });

  it("keeps a copy for each Mac part of the nightly", () => {
    const nightly = parse(fs.readFileSync(new URL(`../${WORKFLOW}`, import.meta.url), "utf8"));
    expect(nightly.jobs.macos.strategy.matrix.part).toEqual([...CACHED_PARTS]);
  });

  it("uses only the Cargo target that the lease gave", () => {
    const target = `/runner/_hebbian-ci-targets-v1/verify/${RUST}/target`;
    expect(leasedTarget({ CARGO_TARGET_DIR: target })).toBe(target);
    for (const other of [undefined, "", "target", `/runner/verify/${RUST}/other`, "/runner/verify/latest/target"]) {
      expect(() => leasedTarget({ CARGO_TARGET_DIR: other })).toThrow("is not a leased one");
    }
  });
});

describe("what a copy keeps", () => {
  it("keeps the builds of the dependencies from crates.io and git, in every profile, and nothing else", () => {
    const target = scratch();
    const kept = [
      "CACHEDIR.TAG",
      "debug/.fingerprint/proc-macro2-1a2b3c/lib-proc_macro2",
      "debug/build/proc-macro2-4d5e6f/out/generated.rs",
      "debug/deps/libproc_macro2-1a2b3c.rlib",
      "debug/deps/proc_macro2-1a2b3c.d",
      "debug/deps/libserde-7a8b9c.rmeta",
      "aarch64-apple-ios/debug/deps/libserde-0f0f0f.rmeta",
      "debug/.fingerprint/new_debug_unreachable-9a9a9a/lib-debug_unreachable",
      "debug/.fingerprint/new_debug_unreachable-9a9a9a/lib-debug_unreachable.json",
      "debug/deps/libdebug_unreachable-9a9a9a.rlib",
      "debug/deps/debug_unreachable-9a9a9a.d",
    ];
    const removed = [
      ".rustc_info.json",
      "debug/dure",
      "debug/.cargo-lock",
      "debug/incremental/dure_control_plane-1/s-x/dep-graph.bin",
      "debug/examples/probe",
      "debug/.fingerprint/dure-control-plane-2b3c4d/test-lib",
      "debug/deps/dure_control_plane-2b3c4d",
      "debug/deps/libdure_control_plane-2b3c4d.rlib",
      "debug/build/dure-control-plane-5e6f7a/out/x",
      "aarch64-apple-ios/debug/deps/libhmux_client-3c4d5e.rmeta",
      // A library named as a dependency's, in a profile without its fingerprint.
      "aarch64-apple-ios/debug/deps/libdebug_unreachable-1b1b1b.rmeta",
      "debug/deps/nohash",
      "tmp/scratch/file",
      // A dependency that another lockfile builds from this repository's source.
      "debug/.fingerprint/tauri-runtime-6c6c6c/lib-tauri_runtime",
      "debug/deps/libtauri_runtime-6c6c6c.rlib",
    ];
    for (const file of [...kept, ...removed]) write(path.join(target, file), "x");

    prune(target, dependencyNames([appLock(), desktopLock, mobileLock]));

    expect(tree(target)).toEqual([...kept].sort());
    expect(fs.existsSync(path.join(target, "tmp"))).toBe(false);
  });

  it("names a dependency as cargo names its builds, and no crate that a lockfile builds from this repository", () => {
    const names = dependencyNames([appLock(), desktopLock, mobileLock]);
    expect([...names].sort()).toEqual([
      "libnew_debug_unreachable",
      "libproc_macro2",
      "libserde",
      "new_debug_unreachable",
      "proc-macro2",
      "proc_macro2",
      "serde",
    ]);
  });

  it("moves a copy between its own folder and the target, leaving the target folder itself", () => {
    const root = scratch();
    const from = path.join(root, "staging");
    const to = path.join(root, "target");
    write(path.join(from, "debug/deps/libserde-1.rlib"), "x");
    fs.mkdirSync(to, { mode: 0o700 });
    moveContents(from, to);
    expect(tree(to)).toEqual(["debug/deps/libserde-1.rlib"]);
    expect(fs.readdirSync(from)).toEqual([]);
    expect(fs.statSync(to).mode & 0o777).toBe(0o700);
  });

  it("packs a copy with zstd and unpacks it whole, and says why when it can't", async () => {
    const root = scratch();
    const from = path.join(root, "staging");
    write(path.join(from, "debug/deps/libserde-1.rlib"), "x".repeat(4096));
    write(path.join(from, "CACHEDIR.TAG"), "tag");
    const archive = path.join(root, ARCHIVE);
    // As the Mac runs it, where zstd is; without it the part keeps no copy.
    if (!ZSTD) {
      await expect(packFolder(from, archive)).rejects.toThrow();
      return;
    }
    await packFolder(from, archive);
    expect(fs.statSync(archive).size).toBeLessThan(4096);
    const to = path.join(root, "unpacked");
    await unpackArchive(archive, to);
    expect(tree(to)).toEqual(["CACHEDIR.TAG", "debug/deps/libserde-1.rlib"]);
    expect(fs.readFileSync(path.join(to, "debug/deps/libserde-1.rlib"), "utf8")).toBe("x".repeat(4096));
    await expect(unpackArchive(path.join(root, "missing.tar.zst"), path.join(root, "none"))).rejects.toThrow(/missing\.tar\.zst/);
    write(path.join(root, "broken.tar.zst"), "not zstd");
    await expect(unpackArchive(path.join(root, "broken.tar.zst"), path.join(root, "none"))).rejects.toThrow();
  });
});

describe("the week's newest copy", () => {
  const repository = "hebbianai/dure";
  const environment = { GITHUB_REPOSITORY: repository, GITHUB_RUN_ID: "9", GH_TOKEN: "t" };
  const restoreKey = `${CACHE_PREFIX}-app-core-aaaaaaaaaaaa-${RUST}-w20261220-`;
  const key = `${restoreKey}bbbbbbbbbbbb`;
  const night = (id, changes = {}) => ({
    id,
    event: "schedule",
    head_branch: "main",
    path: WORKFLOW,
    repository: { full_name: repository },
    head_repository: { full_name: repository },
    ...changes,
  });
  const copy = (id, run, name = key, changes = {}) => ({ id, name, expired: false, workflow_run: { id: run }, ...changes });
  const answers = (runs, artifacts) => {
    const asked = [];
    const fetch = async (url) => {
      const { pathname, searchParams } = new URL(url);
      asked.push(`${pathname}?${searchParams}`);
      if (pathname === `/repos/${repository}/actions/workflows/full-verification-of-main.yml/runs`) {
        expect(Object.fromEntries(searchParams)).toEqual({ event: "schedule", branch: "main", per_page: "10" });
        return Response.json({ workflow_runs: runs });
      }
      const run = /^\/repos\/hebbianai\/dure\/actions\/runs\/(\d+)\/artifacts$/.exec(pathname)?.[1];
      if (run && artifacts[run] !== undefined) return Response.json({ artifacts: artifacts[run] });
      return new Response("", { status: 404 });
    };
    return { fetch, asked };
  };

  it("takes the newest earlier night of main that keeps a copy of the week, and says whether it is for these dependencies", async () => {
    const { fetch, asked } = answers([night(9), night(8), night(7)], {
      8: [copy(81, 8, `${CACHE_PREFIX}-hmux-and-desktop-aaaaaaaaaaaa-${RUST}-w20261220-bbbbbbbbbbbb`)],
      7: [copy(71, 7, `${restoreKey}cccccccccccc`), copy(72, 7, `${restoreKey}dddddddddddd`)],
    });
    // Tonight's own run is not read; the night before keeps only another part's copy.
    expect(await newestCopy(environment, { key, restoreKey, fetch })).toEqual({ runId: "7", artifactId: "71", exact: false });
    expect(asked.filter((route) => route.includes("/artifacts"))).toEqual([
      "/repos/hebbianai/dure/actions/runs/8/artifacts?per_page=100",
      "/repos/hebbianai/dure/actions/runs/7/artifacts?per_page=100",
    ]);
    const exact = answers([night(8)], { 8: [copy(81, 8)] });
    expect(await newestCopy(environment, { key, restoreKey, fetch: exact.fetch })).toEqual({ runId: "8", artifactId: "81", exact: true });
  });

  it("uses no copy of a run by hand, another branch, workflow or repository, nor one that expired or that another run lists", async () => {
    const runs = [
      night(18, { event: "workflow_dispatch" }),
      night(17, { head_branch: "agent/probe" }),
      night(16, { path: ".github/workflows/release.yml" }),
      night(15, { head_repository: { full_name: "someone/dure" } }),
      night(14, { repository: { full_name: "someone/dure" } }),
      night(13),
      night("1; rm"),
    ];
    const artifacts = Object.fromEntries([18, 17, 16, 15, 14].map((id) => [id, [copy(id * 10, id)]]));
    artifacts[13] = [
      copy(131, 13, key, { expired: true }),
      copy(132, 12),
      copy(133, 13, `${CACHE_PREFIX}-app-core-aaaaaaaaaaaa-${RUST}-w20261213-bbbbbbbbbbbb`),
      copy("x", 13),
    ];
    const { fetch, asked } = answers(runs, artifacts);
    expect(await newestCopy(environment, { key, restoreKey, fetch })).toBeNull();
    expect(asked.filter((route) => route.includes("/artifacts"))).toEqual(["/repos/hebbianai/dure/actions/runs/13/artifacts?per_page=100"]);
  });

  it("throws when the runs or a run's artifacts can't be read", async () => {
    await expect(newestCopy(environment, { key, restoreKey, fetch: async () => new Response("", { status: 503 }) })).rejects.toThrow(
      "GET /actions/workflows/full-verification-of-main.yml/runs?event=schedule&branch=main&per_page=10 answered 503",
    );
    await expect(newestCopy(environment, { key, restoreKey, fetch: async () => Response.json({}) })).rejects.toThrow(
      "the run list answered without its runs",
    );
    const { fetch } = answers([night(8)], {});
    await expect(newestCopy(environment, { key, restoreKey, fetch })).rejects.toThrow("GET /actions/runs/8/artifacts?per_page=100 answered 404");
  });
});

describe("the part's summary line", () => {
  it("says whether the copy was used, and whether tonight's was saved or why not", () => {
    const used = "Used the week's newest copy; cargo rebuilt what changed since";
    expect(reportLine({ state: { used, save: true, size: 812 * MiB }, saved: true })).toBe(`**Build cache:** ${used}. Saved tonight's copy, 812 MiB.`);
    expect(reportLine({ state: { used, save: true, size: 812 * MiB }, saved: false })).toBe(
      `**Build cache:** ${used}. The save of tonight's copy did not finish.`,
    );
    expect(reportLine({ state: { used, save: false, reason: "No copy saved: a run started by hand saves none" } })).toBe(
      `**Build cache:** ${used}. No copy saved: a run started by hand saves none.`,
    );
    expect(reportLine({ state: { used }, jobStatus: "cancelled" })).toBe(`**Build cache:** ${used}. No copy saved: the part did not run to its end.`);
    expect(reportLine({ state: {}, jobStatus: "success" })).toBe("**Build cache:** Not used: the cache step failed. No copy saved: the cache step failed.");
  });
});

describe("a night of a Mac part", () => {
  // The archive as tar alone, so that these run where zstd is not; the test
  // above packs with zstd.
  const tarred = (args) =>
    new Promise((resolve, reject) => {
      const { status, stderr } = spawnSync("tar", args, { encoding: "utf8" });
      if (status === 0) resolve();
      else reject(new Error(stderr.trim().split("\n")[0] || `tar exited with ${status}`));
    });
  const pack = (folder, archive) => tarred(["-cf", archive, "-C", folder, "."]);
  const unpack = (archive, folder) => {
    fs.mkdirSync(folder, { recursive: true, mode: 0o700 });
    return tarred(["-xf", archive, "-C", folder]);
  };
  const night = ({ event = "schedule", now = TUESDAY, copies = [] } = {}) => {
    const root = scratch();
    const cwd = path.join(root, "repository");
    write(path.join(cwd, WORKFLOW), "name: Full verification of main\n");
    write(path.join(cwd, "crates/dure-app/Cargo.lock"), appLock());
    execFileSync("git", ["init", "-q"], { cwd });
    execFileSync("git", ["add", "."], { cwd });
    const target = path.join(root, `work/_hebbian-ci-targets-v1/verify/${RUST}/target`);
    fs.mkdirSync(target, { recursive: true, mode: 0o700 });
    const temp = path.join(root, "temp");
    fs.mkdirSync(temp);
    const environment = {
      RUNNER_TEMP: temp,
      CARGO_TARGET_DIR: target,
      GITHUB_EVENT_NAME: event,
      GITHUB_REPOSITORY: "hebbianai/dure",
      GITHUB_RUN_ID: "9",
      GITHUB_OUTPUT: path.join(temp, "output"),
      GITHUB_STEP_SUMMARY: path.join(temp, "summary"),
      GH_TOKEN: "t",
    };
    // Last night's run, 8, keeps `copies`, by name.
    const network = { down: false };
    const fetch = async (url) => {
      if (network.down) return new Response("", { status: 503 });
      const { pathname } = new URL(url);
      if (pathname.endsWith("/runs")) {
        const run = { id: 8, event: "schedule", head_branch: "main", path: WORKFLOW };
        return Response.json({ workflow_runs: [{ ...run, repository: { full_name: "hebbianai/dure" }, head_repository: { full_name: "hebbianai/dure" } }] });
      }
      return Response.json({ artifacts: copies.map((name, index) => ({ id: 80 + index, name, expired: false, workflow_run: { id: 8 } })) });
    };
    const step = (command, extra = {}) => run(command, "app-core", { environment: { ...environment, ...extra }, now, fetch, cwd, pack, unpack });
    const outputs = () =>
      Object.fromEntries(
        fs
          .readFileSync(environment.GITHUB_OUTPUT, "utf8")
          .trim()
          .split("\n")
          .map((line) => line.split(/=(.*)/s).slice(0, 2)),
      );
    const summary = () => fs.readFileSync(environment.GITHUB_STEP_SUMMARY, "utf8").trim();
    // What the restore step downloads: a copy packed as the pack step packs it.
    const download = async (files) => {
      const from = path.join(root, "last-night");
      for (const [file, text] of Object.entries(files)) write(path.join(from, file), text);
      fs.mkdirSync(path.join(temp, DOWNLOAD));
      await pack(from, path.join(temp, DOWNLOAD, ARCHIVE));
    };
    const keys = cacheKeys({ part: "app-core", workflowText: "name: Full verification of main\n", lockfiles: [], target, now });
    return { step, outputs, summary, target, temp, download, network, restoreKey: keys.restoreKey };
  };

  it("takes in the week's newest copy, builds, and saves the dependencies' builds", async () => {
    const { restoreKey } = night();
    const { step, outputs, summary, target, temp, download } = night({ copies: [`${restoreKey}000000000000`] });
    await step("plan");
    expect(outputs()).toEqual({ restore: "true", key: expect.stringMatching(new RegExp(`^${restoreKey}[0-9a-f]{12}$`)), "run-id": "8", "artifact-id": "80" });
    await download({ "debug/deps/libserde-1.rlib": "restored" });
    await step("adopt");
    expect(tree(target)).toEqual(["debug/deps/libserde-1.rlib"]);
    // The download and the unpacked folder are gone.
    expect(fs.readdirSync(temp).sort()).toEqual([`${STAGING}.json`, "output"]);
    // The night's build.
    write(path.join(target, "debug/deps/libdure_control_plane-2.rlib"), "own");
    write(path.join(target, "debug/deps/libproc_macro2-3.rlib"), "built");
    await step("pack");
    expect(outputs().save).toBe("true");
    const unpacked = path.join(temp, "check");
    await unpack(path.join(temp, ARCHIVE), unpacked);
    expect(tree(unpacked)).toEqual(["debug/deps/libproc_macro2-3.rlib", "debug/deps/libserde-1.rlib"]);
    // The unpacked folder goes once it is packed, for room on the runner's disk.
    expect(fs.existsSync(path.join(temp, STAGING))).toBe(false);
    await step("report", { JOB_STATUS: "success", ARTIFACT_ID: "91" });
    expect(summary()).toBe("**Build cache:** Used the week's newest copy; cargo rebuilt what changed since. Saved tonight's copy, 0 MiB.");
  });

  it("builds clean in a week without a copy, and saves the week's first", async () => {
    const { step, outputs, summary, target, temp, restoreKey } = night();
    await step("plan");
    expect(outputs()).toEqual({ restore: "false", key: expect.stringMatching(new RegExp(`^${restoreKey}[0-9a-f]{12}$`)), "run-id": "", "artifact-id": "" });
    write(path.join(target, "debug/deps/libserde-1.rlib"), "built");
    await step("pack");
    expect(fs.existsSync(path.join(temp, ARCHIVE))).toBe(true);
    await step("report", { JOB_STATUS: "success", ARTIFACT_ID: "92" });
    expect(summary()).toBe(
      "**Build cache:** Not used: no copy yet this week for this part, toolchain and workflow, so a clean build. Saved tonight's copy, 0 MiB.",
    );
    // A save that did not finish says so.
    await step("report", { JOB_STATUS: "success", ARTIFACT_ID: "" });
    expect(summary()).toMatch(/The save of tonight's copy did not finish\.$/);
  });

  it("uses the copy for tonight's exact dependencies, and saves tonight's own", async () => {
    const probe = night();
    await probe.step("plan");
    const { step, outputs, summary, target, download } = night({ copies: [probe.outputs().key] });
    await step("plan");
    expect(outputs()).toMatchObject({ restore: "true", "artifact-id": "80" });
    await download({ "debug/deps/libserde-1.rlib": "restored" });
    await step("adopt");
    expect(tree(target)).toEqual(["debug/deps/libserde-1.rlib"]);
    await step("pack");
    expect(outputs().save).toBe("true");
    await step("report", { JOB_STATUS: "success", ARTIFACT_ID: "93" });
    expect(summary()).toBe("**Build cache:** Used the copy for these exact dependencies. Saved tonight's copy, 0 MiB.");
  });

  it("builds clean on the Sunday night run, reads no copy, and saves the week's first", async () => {
    // A copy that would fit the week is there, and is not read.
    const week = night({ now: SUNDAY }).restoreKey;
    const { step, outputs, summary, target, restoreKey } = night({ now: SUNDAY, copies: [`${week}000000000000`] });
    await step("plan");
    expect(outputs()).toEqual({
      restore: "false",
      key: expect.stringMatching(new RegExp(`^${CACHE_PREFIX}-app-core-[0-9a-f]{12}-${RUST}-w20261227-[0-9a-f]{12}$`)),
      "run-id": "",
      "artifact-id": "",
    });
    expect(restoreKey).toContain("-w20261227-");
    write(path.join(target, "debug/deps/libserde-1.rlib"), "built");
    await step("pack");
    expect(outputs().save).toBe("true");
    await step("report", { JOB_STATUS: "success", ARTIFACT_ID: "94" });
    expect(summary()).toBe("**Build cache:** Not restored: the Sunday night run builds without the cache. Saved tonight's copy, 0 MiB.");
  });

  it("saves the copy of a part that failed, but none that keeps no build", async () => {
    const failed = night();
    await failed.step("plan");
    // A command failed; the part went on and built its dependencies whole.
    write(path.join(failed.target, "debug/deps/libserde-1.rlib"), "built");
    await failed.step("pack");
    expect(failed.outputs().save).toBe("true");
    await failed.step("report", { JOB_STATUS: "failure", ARTIFACT_ID: "95" });
    expect(failed.summary()).toBe(
      "**Build cache:** Not used: no copy yet this week for this part, toolchain and workflow, so a clean build. Saved tonight's copy, 0 MiB.",
    );
    const { step, outputs, summary, target } = night();
    await step("plan");
    // The part stopped before cargo built anything but the target's tag.
    write(path.join(target, "CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55");
    write(path.join(target, "debug/.cargo-lock"), "");
    await step("pack");
    expect(outputs().save).toBe("false");
    await step("report", { JOB_STATUS: "failure" });
    expect(summary()).toBe(
      "**Build cache:** Not used: no copy yet this week for this part, toolchain and workflow, so a clean build. No copy saved: the part built none of its dependencies.",
    );
  });

  it("builds clean when the copies can't be listed, downloaded or unpacked, and fails nothing", async () => {
    const down = night();
    down.network.down = true;
    await down.step("plan");
    expect(down.outputs().restore).toBe("false");
    await down.step("report", { JOB_STATUS: "cancelled" });
    expect(down.summary()).toBe(
      "**Build cache:** Not used: the week's copies could not be listed (GET /actions/workflows/full-verification-of-main.yml/runs?event=schedule&branch=main&per_page=10 answered 503), so a clean build. No copy saved: the part did not run to its end.",
    );
    // The download failed, so the step that takes the copy in never ran.
    const lost = night({ copies: [`${down.restoreKey}000000000000`] });
    await lost.step("plan");
    expect(lost.outputs().restore).toBe("true");
    await lost.step("report", { JOB_STATUS: "success" });
    expect(lost.summary()).toMatch(/^\*\*Build cache:\*\* Not used: the week's newest copy could not be downloaded, so a clean build\./);
    // A download that is no archive.
    const broken = night({ copies: [`${down.restoreKey}000000000000`] });
    await broken.step("plan");
    write(path.join(broken.temp, DOWNLOAD, ARCHIVE), "not zstd");
    await broken.step("adopt");
    expect(tree(broken.target)).toEqual([]);
    await broken.step("report", { JOB_STATUS: "success" });
    expect(broken.summary()).toMatch(/^\*\*Build cache:\*\* Not used: the week's newest copy could not be unpacked \(.+\S\), so a clean build\./);
  });

  it("saves nothing from a run started by hand", async () => {
    const { step, outputs, summary, target, temp } = night({ event: "workflow_dispatch" });
    await step("plan");
    write(path.join(target, "debug/deps/libserde-1.rlib"), "built");
    await step("pack");
    expect(outputs().save).toBe("false");
    expect(fs.existsSync(path.join(temp, ARCHIVE))).toBe(false);
    await step("report", { JOB_STATUS: "success" });
    expect(summary()).toBe(
      "**Build cache:** Not used: no copy yet this week for this part, toolchain and workflow, so a clean build. No copy saved: a run started by hand saves none.",
    );
  });

  it("plans no cache for a target the lease did not give, and fails nothing", async () => {
    const { step, outputs, summary } = night();
    await step("plan", { CARGO_TARGET_DIR: "/tmp/elsewhere" });
    expect(outputs()).toEqual({ restore: "false" });
    await step("pack", { CARGO_TARGET_DIR: "/tmp/elsewhere" });
    expect(outputs().save).toBe("false");
    await step("report", { JOB_STATUS: "success" });
    expect(summary()).toBe(
      '**Build cache:** Not used: the cache could not be planned (the Cargo target "/tmp/elsewhere" is not a leased one). No copy saved: the cache could not be planned.',
    );
  });
});
