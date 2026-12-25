import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { parse } from "yaml";

import {
  CACHE_PREFIX,
  CACHED_PARTS,
  HELD_BYTES,
  MARGIN_BYTES,
  STAGING,
  aheadSizes,
  archiveSize,
  cacheKeys,
  cleanNight,
  dependencyNames,
  folderSize,
  leasedTarget,
  moveContents,
  packedSize,
  prune,
  readBudget,
  reportLine,
  roomDecision,
  run,
  weekOf,
} from "./full-verification-cache.mjs";

const MiB = 1024 ** 2;
const GB = 1e9;
const nightly = parse(fs.readFileSync(new URL("../.github/workflows/full-verification-of-main.yml", import.meta.url), "utf8"));
const RUST = "0123456789abcdef";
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

  it("measures the packed copy, or the folder when it can't be packed", async () => {
    const folder = scratch();
    write(path.join(folder, "debug/deps/libserde-1.rlib"), "x".repeat(4096));
    expect(await archiveSize(folder, { pack: async () => 812 })).toBe(812);
    expect(await archiveSize(folder, { pack: async () => Number.NaN })).toBe(4096);
    expect(folderSize(folder)).toBe(4096);
    // As the Mac runs it, where zstd is.
    const packed = await packedSize(folder);
    if (spawnSync("zstd", ["--version"]).status === 0) expect(packed).toBeLessThan(4096);
    else expect(packed).toBeNaN();
  });
});

describe("whether a part saves its copy", () => {
  const key = (part) => `${CACHE_PREFIX}-${part}-aaaaaaaaaaaa-${RUST}-w20261220-bbbbbbbbbbbb`;
  const budget = (usageGb, keys = []) => ({ limitBytes: 15 * GB, usageBytes: usageGb * GB, copies: keys.map((name) => ({ key: name, size: MiB })) });
  const decide = (part, size, changes = {}) => roomDecision({ part, key: key(part), size, budget: budget(9), byHand: false, ...changes });

  it("saves when the copy fits under the limit beside every other cache", () => {
    const free = 6 * GB - MARGIN_BYTES;
    expect(decide("app-core", free)).toEqual({ save: true, free, reason: expect.stringContaining("free under the 15 GB limit") });
    expect(decide("app-core", free + 1)).toMatchObject({ save: false, reason: expect.stringMatching(/^Skipped for room: tonight's copy takes/) });
  });

  it("keeps free as much as another workflow's largest cache, which may be saved again meanwhile", () => {
    const free = 6 * GB - 2000 * MiB;
    const wide = { ...budget(9), largestBytes: 2000 * MiB };
    expect(decide("app-core", free, { budget: wide })).toMatchObject({ save: true, free });
    expect(decide("app-core", free + 1, { budget: wide }).save).toBe(false);
    // Under the least margin, the least margin.
    expect(decide("app-core", 6 * GB - MARGIN_BYTES, { budget: { ...budget(9), largestBytes: MiB } }).save).toBe(true);
  });

  it("leaves room for app-core's copy until app-core has saved tonight's", () => {
    const free = 6 * GB - MARGIN_BYTES;
    expect(decide("hmux-and-desktop", free - HELD_BYTES)).toMatchObject({ save: true, reason: expect.stringContaining("kept for app-core") });
    expect(decide("hmux-and-desktop", free - HELD_BYTES + 1)).toMatchObject({ save: false, reason: expect.stringContaining("kept for app-core") });
    const saved = budget(9, [key("app-core")]);
    expect(decide("hmux-and-desktop", free, { budget: saved })).toMatchObject({ save: true, reason: expect.not.stringContaining("kept for") });
  });

  it("keeps for app-core as much as its last copy took, when that is more than the least it keeps", () => {
    const free = 6 * GB - MARGIN_BYTES;
    const ahead = aheadSizes("hmux-and-desktop", {
      copies: [
        { key: `${CACHE_PREFIX}-app-core-old-1`, size: 2000 * MiB },
        { key: `${CACHE_PREFIX}-app-core-old-2`, size: 1500 * MiB },
        { key: `${CACHE_PREFIX}-hmux-and-desktop-old`, size: 9000 * MiB },
      ],
    });
    expect(ahead).toEqual({ "app-core": 2000 * MiB });
    expect(aheadSizes("app-core", { copies: [] })).toEqual({});
    expect(decide("hmux-and-desktop", free - 2000 * MiB, { ahead }).save).toBe(true);
    expect(decide("hmux-and-desktop", free - 2000 * MiB + 1, { ahead }).save).toBe(false);
    expect(decide("hmux-and-desktop", free - HELD_BYTES, { ahead: { "app-core": 10 } }).save).toBe(true);
  });

  it("saves nothing from a run started by hand, and says what it would take", () => {
    expect(decide("app-core", 812 * MiB, { byHand: true })).toMatchObject({
      save: false,
      reason: expect.stringMatching(/^No copy saved: a run started by hand saves none\. Tonight's would take 812 MiB, with /),
    });
  });

  it("saves nothing when the room can't be read or tonight's copy is saved already", () => {
    expect(decide("app-core", 1, { budget: { error: "GET /actions/cache/usage answered 500" } })).toEqual({
      save: false,
      reason: "No copy saved: the room under the cache limit could not be read (GET /actions/cache/usage answered 500)",
    });
    expect(decide("app-core", 1, { budget: budget(9, [key("app-core")]) })).toEqual({ save: false, reason: "No copy saved: tonight's copy is saved already" });
  });

  it("adds up every cache of every ref, page by page", async () => {
    const environment = { GITHUB_REPOSITORY: "hebbianai/dure", GITHUB_REF: "refs/heads/main", GH_TOKEN: "t" };
    const caches = [
      { key: key("app-core"), ref: "refs/heads/main", size_in_bytes: 4 * GB },
      { key: key("app-core"), ref: "refs/heads/other", size_in_bytes: 2 * GB },
      { key: "v0-rust-desktop-Darwin-arm64-1", ref: "refs/heads/main", size_in_bytes: 2 * GB },
      { key: "full-verification", ref: "refs/heads/main", size_in_bytes: 1 * GB },
    ];
    const answers = (pages = { 1: caches.slice(0, 3), 2: caches.slice(3) }, total = caches.length) => async (url) => {
      const { pathname, searchParams } = new URL(url);
      expect(pathname).toBe("/repos/hebbianai/dure/actions/caches");
      expect(searchParams.get("per_page")).toBe("100");
      return Response.json({ total_count: total, actions_caches: pages[searchParams.get("page")] ?? [] });
    };
    expect(await readBudget(environment, { fetch: answers() })).toEqual({
      limitBytes: 15 * GB,
      usageBytes: 9 * GB,
      largestBytes: 2 * GB,
      copies: [{ key: key("app-core"), ref: "refs/heads/main", size: 4 * GB }],
    });
    // A list that can't be read whole, or a cache without its size, gives no room.
    expect(await readBudget(environment, { fetch: answers({ 1: caches.slice(0, 3) }) })).toEqual({
      error: "the cache list changed while it was read",
    });
    const unsized = { 1: [{ key: "v0-rust-x", ref: "refs/heads/main" }] };
    expect(await readBudget(environment, { fetch: answers(unsized, 1) })).toEqual({ error: "the cache list answered a cache without its size" });
    const down = async () => new Response("", { status: 503 });
    expect(await readBudget(environment, { fetch: down })).toEqual({ error: "GET /actions/caches?per_page=100&page=1 answered 503" });
  });
});

describe("the part's summary line", () => {
  it("says whether the copy was used, and whether tonight's was saved, skipped for room or not saved", () => {
    const used = "Used the week's newest copy; cargo rebuilt what changed since";
    expect(reportLine({ state: { used, save: true, room: "5,000 MiB free under the 15 GB limit" }, saved: { size: 812 * MiB } })).toBe(
      `**Build cache:** ${used}. Saved tonight's copy, 812 MiB; there was 5,000 MiB free under the 15 GB limit.`,
    );
    expect(reportLine({ state: { used, save: true, room: "x" }, saved: null })).toContain("The save of tonight's copy did not finish");
    expect(reportLine({ state: { used, save: false, room: "Skipped for room: tonight's copy takes 3 MiB" } })).toBe(
      `**Build cache:** ${used}. Skipped for room: tonight's copy takes 3 MiB.`,
    );
    expect(reportLine({ state: { used }, jobStatus: "cancelled" })).toBe(`**Build cache:** ${used}. No copy saved: the part did not run to its end.`);
    expect(reportLine({ state: {}, jobStatus: "success" })).toBe("**Build cache:** Not used: the cache step failed. No copy saved: the cache step failed.");
  });
});

describe("a night of a Mac part", () => {
  const night = ({ event = "schedule", now = TUESDAY, listed = [] } = {}) => {
    const root = scratch();
    const cwd = path.join(root, "repository");
    write(path.join(cwd, ".github/workflows/full-verification-of-main.yml"), "name: Full verification of main\n");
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
      GITHUB_REF: "refs/heads/main",
      GITHUB_RUN_ID: "7",
      GITHUB_RUN_ATTEMPT: "1",
      GITHUB_OUTPUT: path.join(temp, "output"),
      GITHUB_STEP_SUMMARY: path.join(temp, "summary"),
      GH_TOKEN: "t",
    };
    // Other workflows' caches take 9 GB.
    const others = Array.from({ length: 9 }, (_, index) => ({ key: `v0-rust-${index}`, ref: "refs/heads/main", size_in_bytes: GB }));
    const network = { down: false };
    const fetch = async () => {
      if (network.down) return new Response("", { status: 503 });
      const caches = [...others, ...listed];
      return Response.json({ total_count: caches.length, actions_caches: caches });
    };
    const packed = [];
    const pack = async (folder) => {
      packed.push(folder);
      return Number.NaN;
    };
    const step = (command, extra = {}) =>
      run(command, "app-core", { environment: { ...environment, ...extra }, now, fetch, cwd, pack, pause: async () => {} });
    const outputs = () =>
      Object.fromEntries(
        fs
          .readFileSync(environment.GITHUB_OUTPUT, "utf8")
          .trim()
          .split("\n")
          .map((line) => line.split(/=(.*)/s).slice(0, 2)),
      );
    const summary = () => fs.readFileSync(environment.GITHUB_STEP_SUMMARY, "utf8").trim();
    return { step, outputs, summary, target, staging: path.join(temp, STAGING), listed, packed, network };
  };

  it("takes in the week's newest copy, builds, and saves the dependencies' builds", async () => {
    const { step, outputs, summary, target, staging, listed, packed } = night();
    await step("plan");
    const { restore, key, "restore-from": from, "restore-key": restoreKey } = outputs();
    expect(restore).toBe("true");
    expect(from).toBe(key);
    expect(key.startsWith(restoreKey)).toBe(true);
    // What the restore step put in the copy's folder.
    write(path.join(staging, "debug/deps/libserde-1.rlib"), "restored");
    await step("adopt", { CACHE_HIT: "false", MATCHED_KEY: `${restoreKey}000000000000` });
    expect(tree(target)).toEqual(["debug/deps/libserde-1.rlib"]);
    // The Linux job may delete the older copies now.
    expect(outputs().done).toBe("true");
    // The night's build.
    write(path.join(target, "debug/deps/libdure_control_plane-2.rlib"), "own");
    write(path.join(target, "debug/deps/libproc_macro2-3.rlib"), "built");
    await step("room");
    expect(outputs().save).toBe("true");
    expect(tree(staging)).toEqual(["debug/deps/libproc_macro2-3.rlib", "debug/deps/libserde-1.rlib"]);
    // A folder that fits is not packed twice.
    expect(packed).toEqual([]);
    listed.push({ key, ref: "refs/heads/main", size_in_bytes: 2 * MiB });
    await step("report", { JOB_STATUS: "success" });
    expect(summary()).toMatch(
      /^\*\*Build cache:\*\* Used the week's newest copy; cargo rebuilt what changed since\. Saved tonight's copy, 2 MiB; there was [\d,]+ MiB free under the 15 GB limit\.$/,
    );
  });

  it("builds clean on the Sunday night run, with a restore that can find no copy, and still saves the week's first copy", async () => {
    const { step, outputs, summary, target, staging, listed } = night({ now: SUNDAY });
    await step("plan");
    expect(outputs()).toEqual({
      restore: "true",
      key: expect.stringMatching(new RegExp(`^${CACHE_PREFIX}-app-core-[0-9a-f]{12}-${RUST}-w20261227-[0-9a-f]{12}$`)),
      "restore-from": `${CACHE_PREFIX}-app-core-clean-7-1`,
      "restore-key": "",
    });
    const { key } = outputs();
    await step("adopt", { CACHE_HIT: "false", MATCHED_KEY: "" });
    expect(fs.existsSync(staging)).toBe(false);
    // Last week's copies go, as on other nights.
    expect(outputs().done).toBe("true");
    write(path.join(target, "debug/deps/libserde-1.rlib"), "built");
    await step("room");
    expect(outputs().save).toBe("true");
    listed.push({ key, ref: "refs/heads/main", size_in_bytes: MiB });
    await step("report", { JOB_STATUS: "success" });
    expect(summary()).toMatch(
      /^\*\*Build cache:\*\* Not restored: the Sunday night run builds without the cache\. Saved tonight's copy, 1 MiB; there was [\d,]+ MiB free under the 15 GB limit\.$/,
    );
  });

  it("says a part that found no copy built clean, and saves the copy of a part that failed", async () => {
    const { step, outputs, summary, target, staging, listed } = night();
    await step("plan");
    const { key } = outputs();
    write(path.join(staging, "partial"), "half a download");
    await step("adopt", { CACHE_HIT: "false", MATCHED_KEY: "" });
    expect(fs.existsSync(staging)).toBe(false);
    // The week had no copy, so the older ones are other weeks'.
    expect(outputs().done).toBe("true");
    // A command failed; the part went on and built its dependencies whole.
    write(path.join(target, "debug/deps/libserde-1.rlib"), "built");
    await step("room");
    expect(outputs().save).toBe("true");
    listed.push({ key, ref: "refs/heads/main", size_in_bytes: 2 * MiB });
    await step("report", { JOB_STATUS: "failure" });
    expect(summary()).toMatch(
      /^\*\*Build cache:\*\* Not used: no copy yet this week for this part, toolchain and workflow, so a clean build\. Saved tonight's copy, 2 MiB; there was [\d,]+ MiB free under the 15 GB limit\.$/,
    );
  });

  it("saves no copy that keeps no build", async () => {
    const { step, outputs, summary, target } = night();
    await step("plan");
    await step("adopt", { CACHE_HIT: "false", MATCHED_KEY: "" });
    // The part stopped before cargo built anything but the target's tag.
    write(path.join(target, "CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55");
    write(path.join(target, "debug/.cargo-lock"), "");
    await step("room");
    expect(outputs().save).toBe("false");
    await step("report", { JOB_STATUS: "failure" });
    expect(summary()).toBe(
      "**Build cache:** Not used: no copy yet this week for this part, toolchain and workflow, so a clean build. No copy saved: the part built none of its dependencies.",
    );
  });

  it("keeps the week's copies when the week had one that the restore did not bring", async () => {
    // actions/cache answers a download that failed with a warning and no match.
    const { step, outputs, summary, listed, network } = night();
    await step("plan");
    listed.push({ key: `${outputs()["restore-key"]}ffffffffffff`, ref: "refs/heads/main", size_in_bytes: MiB });
    await step("plan");
    await step("adopt", { CACHE_HIT: "false", MATCHED_KEY: "" });
    expect(outputs().done).toBe("false");
    await step("report", { JOB_STATUS: "cancelled" });
    expect(summary()).toBe("**Build cache:** Not used: the week's copy could not be restored, so a clean build. No copy saved: the part did not run to its end.");
    // Nor when the plan could not see whether the week had one.
    network.down = true;
    await step("plan");
    await step("adopt", { CACHE_HIT: "false", MATCHED_KEY: "" });
    expect(outputs().done).toBe("false");
  });

  it("keeps the copy for tonight's exact dependencies, and does not save it again", async () => {
    const { step, outputs, summary, target, staging, listed } = night();
    // The copy a night of the week saved for these dependencies.
    await step("plan");
    const { key } = outputs();
    listed.push({ key, ref: "refs/heads/main", size_in_bytes: 2 * MiB });
    await step("plan");
    write(path.join(staging, "debug/deps/libserde-1.rlib"), "restored");
    await step("adopt", { CACHE_HIT: "true", MATCHED_KEY: key });
    expect(tree(target)).toEqual(["debug/deps/libserde-1.rlib"]);
    // The Linux job deletes nothing: the copy is tonight's, and none older is read.
    expect(outputs().done).toBe("false");
    await step("room");
    expect(outputs().save).toBe("false");
    await step("report", { JOB_STATUS: "success" });
    expect(summary()).toBe("**Build cache:** Used the copy for these exact dependencies. No copy saved: tonight's copy is saved already.");
  });

  it("measures a run by hand's copy, keeps it, and says what it would take", async () => {
    const { step, outputs, summary, target, packed, staging } = night({ event: "workflow_dispatch" });
    await step("plan");
    write(path.join(target, "debug/deps/libserde-1.rlib"), "x".repeat(2 * MiB));
    await step("room");
    expect(outputs().save).toBe("false");
    expect(packed).toEqual([staging]);
    await step("report", { JOB_STATUS: "success" });
    expect(summary()).toMatch(
      /^\*\*Build cache:\*\* Not used: the cache step failed\. No copy saved: a run started by hand saves none\. Tonight's would take 2 MiB, with [\d,]+ MiB free under the 15 GB limit\.$/,
    );
  });

  it("plans no cache for a target the lease did not give, and fails nothing", async () => {
    const { step, outputs, summary } = night();
    await step("plan", { CARGO_TARGET_DIR: "/tmp/elsewhere" });
    expect(outputs()).toEqual({ restore: "false" });
    await step("room", { CARGO_TARGET_DIR: "/tmp/elsewhere" });
    expect(outputs().save).toBe("false");
    await step("report", { JOB_STATUS: "success" });
    expect(summary()).toBe(
      '**Build cache:** Not used: the cache could not be planned (the Cargo target "/tmp/elsewhere" is not a leased one). No copy saved: the cache could not be planned.',
    );
  });
});

describe("the job that deletes a part's older copies", () => {
  const job = nightly.jobs["cache-room"];
  const script = job.steps[0].run;
  const STARTED = "2026-12-22T14:25:00Z";
  const done = { status: "completed", conclusion: "success" };
  const running = { status: "in_progress", conclusion: null };
  const pending = { status: "pending", conclusion: null };
  // Each part's job: its status, then its plan's step and its go-ahead's.
  const jobsAnswer = (parts) => ({
    jobs: Object.entries(parts).map(([part, [status, plan, go]]) => ({
      name: `Mac part (${part})`,
      status,
      steps: plan
        ? [
            { name: "Plan the build cache", ...plan },
            { name: "Restore the build cache", ...pending },
            { name: "Let the older copies of the build cache go", ...(go ?? pending) },
          ]
        : [],
    })),
  });
  const copy = (part, workflow, week) => `${CACHE_PREFIX}-${part}-${workflow}-${RUST}-w${week}-0123456789ab`;
  const main = "refs/heads/main";
  const caches = [
    { id: 1, ref: main, key: copy("app-core", "a".repeat(12), "20261213"), created_at: "2026-12-14T15:40:12.123Z" },
    { id: 2, ref: main, key: copy("app-core", "b".repeat(12), "20261220"), created_at: "2026-12-21T15:41:00.5Z" },
    { id: 3, ref: main, key: copy("hmux-and-desktop", "c".repeat(12), "20261220"), created_at: "2026-12-21T15:30:00Z" },
    // Saved after this run started, the keys of other workflows, of a part
    // whose name starts with another's, and a copy of another ref.
    { id: 4, ref: main, key: copy("app-core", "d".repeat(12), "20261220"), created_at: "2026-12-22T15:50:00Z" },
    { id: 5, ref: main, key: "v0-rust-app-core-Darwin-arm64-eee", created_at: "2026-12-20T10:00:00Z" },
    { id: 6, ref: main, key: copy("app-core-lints", "e".repeat(12), "20261220"), created_at: "2026-12-20T10:00:00Z" },
    { id: 7, ref: main, key: `${CACHE_PREFIX}-app-core-clean-7-1`, created_at: "2026-12-20T10:00:00Z" },
    { id: 8, ref: "refs/heads/other", key: copy("app-core", "f".repeat(12), "20261220"), created_at: "2026-12-20T10:00:00Z" },
  ];
  const poll = (answers, environment = {}, failing = []) => {
    const root = scratch();
    const bin = path.join(root, "bin");
    write(path.join(root, "scenario.json"), JSON.stringify({ run: { run_started_at: STARTED }, answers, caches, failing }));
    // Answers this run's jobs from the scenario, one answer a call, the last repeated.
    write(
      path.join(bin, "gh"),
      `#!/usr/bin/env node
const fs = require("node:fs");
const root = ${JSON.stringify(root)};
const args = process.argv.slice(2);
fs.appendFileSync(root + "/calls", args.join(" ") + "\\n");
const scenario = JSON.parse(fs.readFileSync(root + "/scenario.json", "utf8"));
const route = args.at(-1);
if (scenario.failing.some((pattern) => new RegExp(pattern).test(route))) process.exit(1);
if (args.includes("DELETE")) process.exit(0);
if (route.includes("/jobs")) {
  const count = fs.readFileSync(root + "/calls", "utf8").split("\\n").filter((line) => line.includes("/jobs")).length;
  process.stdout.write(JSON.stringify(scenario.answers[Math.min(count, scenario.answers.length) - 1]));
} else if (route.includes("/actions/caches")) process.stdout.write(JSON.stringify({ actions_caches: scenario.caches }));
else process.stdout.write(JSON.stringify(scenario.run));
`,
    );
    fs.chmodSync(path.join(bin, "gh"), 0o755);
    const result = spawnSync("bash", ["-e", "-c", script], {
      encoding: "utf8",
      env: {
        ...job.steps[0].env,
        PATH: `${bin}${path.delimiter}${process.env.PATH}`,
        GITHUB_REPOSITORY: "hebbianai/dure",
        GITHUB_RUN_ID: "7",
        GITHUB_RUN_ATTEMPT: "1",
        GITHUB_REF: "refs/heads/main",
        POLL_SECONDS: "0",
        WAIT_MINUTES: "1",
        ...environment,
      },
    });
    const calls = fs.readFileSync(path.join(root, "calls"), "utf8").trim().split("\n");
    return { ...result, calls, deleted: calls.filter((call) => call.includes("DELETE")).map((call) => Number(call.split("/").at(-1))) };
  };

  it("waits for each part's go-ahead and every part's plan, then deletes only that part's older nightly copies", () => {
    const { status, stdout, deleted, calls } = poll([
      jobsAnswer({ "app-core": ["queued"], "hmux-and-desktop": ["queued"] }),
      jobsAnswer({ "app-core": ["in_progress", done, running], "hmux-and-desktop": ["queued"] }),
      // app-core's go-ahead, while hmux-and-desktop still reads what app-core took.
      jobsAnswer({ "app-core": ["in_progress", done, done], "hmux-and-desktop": ["in_progress", running] }),
      jobsAnswer({ "app-core": ["in_progress", done, done], "hmux-and-desktop": ["in_progress", done] }),
      jobsAnswer({ "app-core": ["in_progress", done, done], "hmux-and-desktop": ["in_progress", done, done] }),
    ]);
    expect(status).toBe(0);
    expect(deleted).toEqual([1, 2, 3]);
    expect(stdout).toContain("app-core: deleted copy 1.");
    // Each read of the jobs, and each delete, in order.
    const order = calls.filter((call) => /\/jobs|DELETE/.test(call)).map((call) => (call.includes("DELETE") ? call.split("/").at(-1) : "jobs"));
    expect(order).toEqual(["jobs", "jobs", "jobs", "jobs", "1", "2", "jobs", "3"]);
  });

  it("deletes nothing for a part whose go-ahead was skipped, failed or never ran", () => {
    const { status, stdout, deleted } = poll([
      jobsAnswer({
        "app-core": ["in_progress", done, { status: "completed", conclusion: "skipped" }],
        "hmux-and-desktop": ["in_progress", done, { status: "completed", conclusion: "failure" }],
      }),
    ]);
    expect(status).toBe(0);
    expect(deleted).toEqual([]);
    expect(stdout).toContain("app-core: no go-ahead from its restore (skipped); nothing deleted.");
    expect(stdout).toContain("hmux-and-desktop: no go-ahead from its restore (failure); nothing deleted.");
    const ended = poll([jobsAnswer({ "app-core": ["completed"], "hmux-and-desktop": ["completed"] })]);
    expect(ended.deleted).toEqual([]);
    expect(ended.stdout).toContain("app-core: no go-ahead from its restore (never ran); nothing deleted.");
  });

  it("gives up after its wait, and a give-up fails nothing", () => {
    const { status, stdout, deleted } = poll([jobsAnswer({ "app-core": ["queued"], "hmux-and-desktop": ["queued"] })], { WAIT_MINUTES: "0" });
    expect(status).toBe(0);
    expect(deleted).toEqual([]);
    expect(stdout).toContain("No restore finished in time for: app-core hmux-and-desktop; nothing deleted for it.");
  });

  it("deletes nothing when the run or the copies can't be read, and fails nothing", () => {
    const restored = jobsAnswer({ "app-core": ["in_progress", done, done], "hmux-and-desktop": ["in_progress", done, done] });
    const noRun = poll([restored], {}, ["/actions/runs/7$"]);
    expect(noRun).toMatchObject({ status: 0, deleted: [], stdout: "The run could not be read; nothing deleted.\n" });
    const noCopies = poll([restored], {}, ["/actions/caches\\?"]);
    expect(noCopies).toMatchObject({ status: 0, deleted: [] });
    expect(noCopies.stdout).toContain("app-core: its copies could not be listed; nothing deleted.");
  });

  it("knows the Mac parts and their steps by the names the Mac job gives them", () => {
    expect(job.steps[0].env.PARTS.split(" ")).toEqual([...CACHED_PARTS]);
    expect(nightly.jobs.macos.strategy.matrix.part).toEqual([...CACHED_PARTS]);
    expect(job.steps[0].env.PREFIX).toBe(`${CACHE_PREFIX}-`);
    expect(nightly.jobs.macos.steps.map(({ name }) => name)).toEqual(expect.arrayContaining([job.steps[0].env.STEP, job.steps[0].env.PLAN_STEP]));
    expect(nightly.jobs.macos.name).toBe("Mac part");
  });
});
