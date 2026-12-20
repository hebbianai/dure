import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { runInNewContext } from "node:vm";
import { afterEach, expect, test } from "vitest";
import YAML from "yaml";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
  CACHE_WORKFLOW,
  MAIN_CACHES,
  cacheHashes,
  externalLockEntries,
  hashedCacheStale,
  readMainCaches,
  removeReplacedCopies,
  replacedCopies,
  rustCacheKey,
  rustCacheStale,
  rustInputsChanged,
} from "./lib/main-caches.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});
const workflowText = fs.readFileSync(CACHE_WORKFLOW, "utf8");
const workflow = YAML.parse(workflowText);
// The plan output that selects a job.
const planKey = (job) =>
  /needs\.plan\.outputs\.(\w+) == 'true'/.exec(workflow.jobs[job].if)[1].replace(/_(\w)/g, (_, letter) => letter.toUpperCase());
// Evaluates a GitHub expression as JavaScript, with its format().
const evaluate = (source, context) =>
  runInNewContext(String(source).replace(/^\$\{\{\s*|\s*\}\}$/g, ""), {
    ...context,
    format: (pattern, ...values) => pattern.replace(/\{(\d+)\}/g, (_, index) => values[Number(index)]),
  });

test("each cache step's key ends in the hash this module computes, named in the same job first", () => {
  const hashed = MAIN_CACHES.filter((cache) => cache.hash);
  expect(hashed.map(({ name, prefix }) => [name, prefix])).toEqual([
    ["ghostty-proof", "hmux-ghostty-vt-proof-"],
    ["hmux-runtime-build", "hmux-runtime-build-"],
  ]);
  for (const { name, prefix } of hashed) {
    const users = Object.entries(workflow.jobs).flatMap(([job, { steps = [] }]) =>
      steps
        .filter((step) => /^actions\/cache\/restore@/.test(step.uses ?? "") && String(step.with.key).startsWith(prefix))
        .map((step) => ({ job, step, steps })),
    );
    // Only the job that refills it on main uses it, besides the desktop job's
    // copy of the Ghostty proof.
    expect(new Set(users.map(({ job }) => job))).toEqual(new Set(name === "ghostty-proof" ? ["hmux", "desktop"] : ["desktop"]));
    for (const { job, step, steps } of users) {
      expect(step.with.key, job).toMatch(new RegExp(`^${prefix}[^$]*(\\$\\{\\{ runner\\.(os|arch) \\}\\}-)*\\$\\{\\{ steps\\.main-cache-keys\\.outputs\\.${name} \\}\\}$`));
      const keys = steps.findIndex((other) => other.id === "main-cache-keys");
      expect(keys, job).toBeGreaterThan(-1);
      expect(keys, job).toBeLessThan(steps.indexOf(step));
      expect(steps[keys].run).toBe("node scripts/public-ci.mjs cache-keys");
    }
  }
});

test("names the job that keeps each cache on main, and only main's runs keep them", () => {
  expect(MAIN_CACHES.map(({ name, job }) => [name, job])).toEqual([
    ["ghostty-proof", "runHmuxChecks"],
    ["hmux-runtime-build", "runDesktopChecks"],
    ["hub-protocol", "runSharedProtocolChecks"],
    ["mobile-rust", "runMobileRustChecks"],
    ["windows-check", "runWindowsChecks"],
    ["linux-lints", "runLinuxLints"],
    ["app-core", "runAppTests"],
    ["desktop", "runDesktopChecks"],
  ]);
  const main = "${{ github.ref == 'refs/heads/main' }}";
  // Two parts of the app core job share one copy, and one of them saves it.
  const oneOfMain = "${{ github.ref == 'refs/heads/main' && matrix.part == 'tests' }}";
  for (const job of ["shared-protocol", "mobile-rust", "windows", "linux-lints", "app", "desktop"]) {
    const rust = workflow.jobs[job].steps.find((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
    expect(MAIN_CACHES.some((cache) => cache.job === planKey(job) && cache.rustCache)).toBe(true);
    expect(rust.with["save-if"], job).toBe(job === "app" ? oneOfMain : main);
  }
  for (const [job, prefix] of [["hmux", "hmux-ghostty-vt-proof-"], ["desktop", "hmux-runtime-build-"]]) {
    expect(MAIN_CACHES.some((cache) => cache.job === planKey(job))).toBe(true);
    const { steps } = workflow.jobs[job];
    const restore = steps.find((step) => step.uses?.startsWith("actions/cache/restore@") && step.with.key.startsWith(prefix));
    const save = steps.find((step) => step.uses?.startsWith("actions/cache/save@") && step.with.key.includes(`steps.${restore.id}.`));
    expect(save.with.path).toBe(restore.with.path);
    expect(save.with.key).toBe(`\${{ steps.${restore.id}.outputs.cache-primary-key }}`);
    expect(save.if.startsWith("github.ref == 'refs/heads/main' && ")).toBe(true);
    expect(steps.indexOf(save)).toBeGreaterThan(steps.indexOf(restore));
  }
  // The runtime build keeps its dependencies where the restore step puts them.
  const stage = fs.readFileSync("scripts/stage-hmux-runtime.sh", "utf8");
  expect(stage).toContain('CARGO_BUILD_BUILD_DIR=${CARGO_BUILD_BUILD_DIR:-"$hmux_base_target_root/agent-tools-build"}');
  const runtime = workflow.jobs.desktop.steps.find((step) => step.id === "runtime-build-cache");
  expect(runtime.with.path).toBe("hmux/target/agent-tools-build");
  // Other runs fall back to main's newest copy; main builds a new one from
  // scratch, so a saved copy holds nothing an older key needed.
  const runner = { os: "macOS", arch: "ARM64" };
  expect(evaluate(runtime.with["restore-keys"], { github: { ref: "refs/heads/main" }, runner })).toBe("");
  for (const ref of ["refs/heads/gh-readonly-queue/main/pr-7-abc", "refs/pull/7/merge"])
    expect(evaluate(runtime.with["restore-keys"], { github: { ref }, runner })).toBe("hmux-runtime-build-macOS-ARM64-");
});

test("computes both hashes in this checkout, as the jobs' step does", () => {
  const output = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "main-caches-output-")), "output");
  roots.push(path.dirname(output));
  fs.writeFileSync(output, "");
  execFileSync(process.execPath, ["scripts/public-ci.mjs", "cache-keys"], {
    env: { ...withoutLocalGitOverrides(), GITHUB_OUTPUT: output },
    encoding: "utf8",
  });
  const hashes = cacheHashes({ cwd: process.cwd() });
  expect(Object.values(hashes).every((hash) => /^[0-9a-f]{20}$/.test(hash))).toBe(true);
  expect(fs.readFileSync(output, "utf8")).toBe(
    `ghostty-proof=${hashes["ghostty-proof"]}\nhmux-runtime-build=${hashes["hmux-runtime-build"]}\n`,
  );
});

test.each([
  ["hub-protocol", "shared-protocol"],
  ["mobile-rust", "mobile-rust"],
  ["windows-check", "windows"],
  ["app-core", "app"],
  ["desktop", "desktop"],
])("reads the %s Rust cache's prefixes, the paths its key reads and its step from the workflow", (family, name) => {
  const job = workflow.jobs[name];
  const rust = job.steps.find((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
  const systems = job.strategy?.matrix.os;
  expect(rust.with["shared-key"]).toBe(systems ? `${family}-\${{ matrix.os }}` : family);
  // Its keys start with v0-rust- only while the step sets no prefix of its own.
  expect(rust.with["prefix-key"]).toBeUndefined();
  // Its key also hashes these variables, which the plan does not compare.
  const hashedEnvironment = /^(CARGO|CC|CFLAGS|CXX|CMAKE|RUST)/;
  for (const env of [workflow.env, job.env, rust.env])
    expect(Object.keys(env ?? {}).filter((name) => hashedEnvironment.test(name))).toEqual([]);
  const folders = rust.with.workspaces.trim().split("\n");
  const key = rustCacheKey(workflowText, family);
  expect(key).toEqual({
    prefixes: systems ? systems.map((os) => `v0-rust-${family}-${os}-`) : [`v0-rust-${family}-`],
    inputs: [...folders, "rust-toolchain.toml", ".cargo/config.toml"],
    step: expect.any(String),
  });
  // The step's lines without its comments: its action and every setting.
  expect(YAML.parse(key.step)).toEqual([rust]);
  expect(key.step).not.toMatch(/^\s*#/m);
  for (const input of key.inputs) expect(fs.existsSync(input), input).toBe(true);
  for (const folder of folders) expect(fs.existsSync(`${folder}/Cargo.lock`), folder).toBe(true);
  expect(() => rustCacheKey("jobs: {}\n", family)).toThrow("main_cache_key_missing");
});

test("names every Rust cache that only main keeps, with one cache family for each job", () => {
  // A job that only restores another's copy (save-if: false) keeps none.
  const families = Object.entries(workflow.jobs).flatMap(([name, { steps = [] }]) =>
    steps
      .filter((step) => step.uses?.startsWith("Swatinem/rust-cache@") && step.with?.["shared-key"] && step.with["save-if"] !== false)
      .map((step) => [step.with["shared-key"].replace("-${{ matrix.os }}", ""), planKey(name)]),
  );
  expect(families.sort()).toEqual(
    MAIN_CACHES.filter((cache) => cache.rustCache).map(({ rustCache, job }) => [rustCache, job]).sort(),
  );
});

test("keeps only the lockfile entries of packages from a registry or git", () => {
  const lock = [
    "# This file is automatically @generated by Cargo.",
    "version = 4",
    "",
    '[[package]]\nname = "hmux-host"\nversion = "0.2.124"\ndependencies = [\n "libc",\n]',
    "",
    '[[package]]\nname = "libc"\nversion = "0.2.180"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "abc"',
    "",
    '[[package]]\nname = "vt"\nversion = "0.1.0"\nsource = "git+https://example.invalid/vt#0123"',
    "",
  ].join("\n");
  const kept = externalLockEntries(lock);
  expect(kept).toContain('name = "libc"');
  expect(kept).toContain('name = "vt"');
  expect(kept).not.toContain("hmux-host");
  expect(kept).not.toContain("version = 4");
});

test("a hashed cache is stale only while main has no copy whose key ends in its hash", () => {
  const prefix = "hmux-runtime-build-";
  const cache = (key) => ({ key, created_at: "2026-12-13T18:00:00Z" });
  expect(hashedCacheStale({ caches: [], prefix, hash: "abc" })).toBe(true);
  expect(hashedCacheStale({ caches: [cache("hmux-runtime-build-macOS-ARM64-old")], prefix, hash: "abc" })).toBe(true);
  expect(hashedCacheStale({ caches: [cache("other-macOS-ARM64-abc")], prefix, hash: "abc" })).toBe(true);
  expect(hashedCacheStale({ caches: [cache("hmux-runtime-build-macOS-ARM64-xabc")], prefix, hash: "abc" })).toBe(true);
  expect(hashedCacheStale({ caches: [cache("hmux-runtime-build-macOS-ARM64-old"), cache("hmux-runtime-build-macOS-ARM64-abc")], prefix, hash: "abc" })).toBe(false);
});

test("a Rust cache is stale when its inputs changed, or a system has no copy on main", () => {
  const prefixes = ["v0-rust-hub-protocol-ubuntu-24.04-", "v0-rust-hub-protocol-macos-15-"];
  const both = prefixes.map((prefix) => ({ key: `${prefix}Linux-x64-e-l`, created_at: "2026-12-14T00:00:00Z" }));
  expect(rustCacheStale({ caches: both, prefixes, changed: false })).toBe(false);
  expect(rustCacheStale({ caches: both, prefixes, changed: true })).toBe(true);
  expect(rustCacheStale({ caches: both.slice(0, 1), prefixes, changed: false })).toBe(true);
  // An old copy is still the one a refill would restore and keep: its age
  // alone starts no refill.
  const old = both.map((cache) => ({ ...cache, created_at: "2026-10-01T00:00:00Z" }));
  expect(rustCacheStale({ caches: old, prefixes, changed: false })).toBe(false);
});

/** A repository holding the workflow and the caches' inputs. */
function repository() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "main-caches-"));
  roots.push(root);
  const git = (...args) => execFileSync("git", args, { cwd: root, encoding: "utf8", env: withoutLocalGitOverrides() }).trim();
  git("init", "-q", "-b", "main");
  // A commit starts it in the background, where it writes while the fixture is removed.
  git("config", "maintenance.auto", "false");
  const write = (file, text) => {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), text);
  };
  const commit = (files) => {
    for (const [file, text] of Object.entries(files)) write(file, text);
    git("add", "--all");
    git("-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "change");
    return git("rev-parse", "HEAD");
  };
  const lock = (local, libc) =>
    `version = 4\n\n[[package]]\nname = "hmux-host"\nversion = "${local}"\n\n[[package]]\nname = "libc"\nversion = "${libc}"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n`;
  const first = commit({
    [CACHE_WORKFLOW]: workflowText,
    "scripts/ensure-ghostty-vt-proof.mjs": "proof 1\n",
    "hmux/crates/terminal-core-ghostty/src/lib.rs": "ghostty 1\n",
    "hmux/Cargo.lock": lock("0.2.1", "0.2.180"),
    "rust-toolchain.toml": "channel = \"1.97.1\"\n",
    ...Object.fromEntries(
      ["crates/dure-hub-protocol", "crates/dure-hub-client", "crates/dure-team-qa"].flatMap((folder) => [
        [`${folder}/Cargo.toml`, "[package]\n"],
        [`${folder}/Cargo.lock`, "version = 4\n"],
      ]),
    ),
  });
  return { root, git, write, commit, lock, first };
}

test("hashes git's copy of each cache's inputs, so the job and the plan agree", () => {
  const repo = repository();
  const at = (rev) => cacheHashes({ cwd: repo.root, rev });
  const start = at(repo.first);
  expect(Object.keys(start)).toEqual(["ghostty-proof", "hmux-runtime-build"]);
  expect(at("HEAD")).toEqual(start);
  // A file in the working tree that differs from the commit changes nothing.
  repo.write("scripts/ensure-ghostty-vt-proof.mjs", "proof 1\r\n");
  expect(at("HEAD")).toEqual(start);
  repo.git("checkout", "--", "scripts/ensure-ghostty-vt-proof.mjs");
  // A release that changes only the workspace's own versions keeps the build's key.
  const release = at(repo.commit({ "hmux/Cargo.lock": repo.lock("0.2.2", "0.2.180") }));
  expect(release).toEqual(start);
  // A dependency or the toolchain changes only the build's key.
  const dependency = at(repo.commit({ "hmux/Cargo.lock": repo.lock("0.2.2", "0.2.181") }));
  expect(dependency["ghostty-proof"]).toBe(start["ghostty-proof"]);
  expect(dependency["hmux-runtime-build"]).not.toBe(start["hmux-runtime-build"]);
  const toolchain = at(repo.commit({ "rust-toolchain.toml": "channel = \"1.98.0\"\n" }));
  expect(toolchain["hmux-runtime-build"]).not.toBe(dependency["hmux-runtime-build"]);
  // Any file of the Ghostty crate changes only the proof's key.
  const ghostty = at(repo.commit({ "hmux/crates/terminal-core-ghostty/build.rs": "fn main() {}\n" }));
  expect(ghostty["ghostty-proof"]).not.toBe(start["ghostty-proof"]);
  expect(ghostty["hmux-runtime-build"]).toBe(toolchain["hmux-runtime-build"]);
  // Reverting them gives the earlier keys back.
  repo.commit({ "hmux/Cargo.lock": repo.lock("0.2.2", "0.2.180"), "rust-toolchain.toml": "channel = \"1.97.1\"\n" });
  repo.git("rm", "-q", "hmux/crates/terminal-core-ghostty/build.rs");
  repo.git("-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "revert");
  expect(at("HEAD")).toEqual(start);
  repo.git("rm", "-q", "rust-toolchain.toml");
  repo.git("-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "drop");
  expect(() => at("HEAD")).toThrow("main_cache_input_missing: rust-toolchain.toml");
});

test("a Rust cache's inputs change with a dependency of any of its crates, not with a version of our own", () => {
  const repo = repository();
  const inputs = ["crates/dure-app", "rust-toolchain.toml", ".cargo/config.toml"];
  const manifest = (version, rest = "") => `[package]\nname = "dure-team"\n# Its own version.\nversion = "${version}"\n\n[dependencies.libc]\nversion = "0.2"\n${rest}`;
  let last = repo.commit({
    "crates/dure-app/Cargo.lock": repo.lock("0.2.1", "0.2.180"),
    "crates/dure-app/team/Cargo.toml": manifest("0.2.1"),
    ".cargo/config.toml": "[alias]\n",
  });
  const changes = (files) => {
    const from = last;
    last = repo.commit(files);
    return rustInputsChanged({ cwd: repo.root, from, to: last, inputs });
  };
  // A release changes the versions of the repository's own crates.
  expect(changes({ "crates/dure-app/Cargo.lock": repo.lock("0.2.2", "0.2.180"), "crates/dure-app/team/Cargo.toml": manifest("0.2.2") })).toBe(false);
  expect(changes({ "crates/dure-app/team/src/lib.rs": "// code\n", "crates/dure-app/team/Cargo.toml": `# A note.\n${manifest("0.2.2")}` })).toBe(false);
  // A dependency's version, in the lockfile or in a crate's own manifest.
  expect(changes({ "crates/dure-app/Cargo.lock": repo.lock("0.2.2", "0.2.181") })).toBe(true);
  expect(changes({ "crates/dure-app/team/Cargo.toml": manifest("0.2.2").replace('"0.2"', '"0.3"') })).toBe(true);
  expect(changes({ "crates/dure-app/team/Cargo.toml": manifest("0.2.2", '\n[features]\nhub = []\n') })).toBe(true);
  // A new crate, the toolchain and the Cargo configuration.
  expect(changes({ "crates/dure-app/sqlite/Cargo.toml": manifest("0.2.2") })).toBe(true);
  expect(changes({ "rust-toolchain.toml": 'channel = "1.98.0"\n' })).toBe(true);
  expect(changes({ ".cargo/config.toml": "[net]\nretry = 3\n" })).toBe(true);
  // The action hashes those two whole, comments included.
  expect(changes({ "rust-toolchain.toml": '# The pinned toolchain.\nchannel = "1.98.0"\n' })).toBe(true);
  expect(changes({ ".cargo/config.toml": "# Downloads.\n[net]\nretry = 3\n" })).toBe(true);
  // Another workspace's lockfile is not one of its inputs, nor is the manifest of
  // a vendored copy, which no workspace has as a member.
  expect(changes({ "hmux/Cargo.lock": repo.lock("0.2.2", "0.2.182") })).toBe(false);
  expect(changes({ "crates/dure-app/vendor/tauri-runtime/Cargo.toml": manifest("2.0.0") })).toBe(false);
});

test("a Rust cache's inputs changed when a commit on the way changed them, also when a later one took it back", () => {
  // The run on the first of the two may have saved a copy before it failed, and
  // the cleanup then removed the copy that fits again after the second.
  const repo = repository();
  const lock = (version) => ({ "crates/dure-app/Cargo.lock": repo.lock("0.2.1", version) });
  const inputs = ["crates/dure-app", "rust-toolchain.toml", ".cargo/config.toml"];
  const from = repo.commit(lock("0.2.180"));
  const bump = repo.commit(lock("0.2.181"));
  const revert = repo.commit(lock("0.2.180"));
  const later = repo.commit({ "README.md": "later\n" });
  const changed = (start, to) => rustInputsChanged({ cwd: repo.root, from: start, to, inputs });
  expect(changed(from, revert)).toBe(true);
  expect(changed(from, later)).toBe(true);
  expect(changed(bump, revert)).toBe(true);
  expect(changed(revert, later)).toBe(false);
  expect(changed(later, later)).toBe(false);
});

test("reads main's caches by the hash their keys end in, and the Rust cache's inputs since main's last checked run", () => {
  const repo = repository();
  const hashes = cacheHashes({ cwd: repo.root, rev: repo.first });
  const created_at = "2026-12-14T12:00:00Z";
  const current = [
    { key: `hmux-ghostty-vt-proof-aarch64-apple-darwin-macOS-ARM64-${hashes["ghostty-proof"]}`, created_at },
    { key: `hmux-runtime-build-macOS-ARM64-${hashes["hmux-runtime-build"]}`, created_at },
    ...["ubuntu-24.04-Linux-x64", "windows-2025-Windows_NT-x64", "macos-15-Darwin-arm64"].map((system) => ({ key: `v0-rust-hub-protocol-${system}-e-l`, created_at })),
    ...["ubuntu-24.04-Linux-x64", "macos-15-Darwin-arm64"].map((system) => ({ key: `v0-rust-mobile-rust-${system}-e-l`, created_at })),
    { key: "v0-rust-windows-check-windows-2025-Windows_NT-x64-e-l", created_at },
    { key: "v0-rust-linux-lints-Linux-x64-e-l", created_at },
    { key: "v0-rust-app-core-Linux-x64-e-l", created_at },
    { key: "v0-rust-desktop-Darwin-arm64-e-l", created_at },
  ];
  const routes = [];
  const read = ({ head, lastRun, caches = current, readable = true }) =>
    Object.fromEntries(
      readMainCaches({
        cwd: repo.root,
        head,
        lastRun,
        repository: "hebbianai/dure",
        api: (route) => {
          routes.push(route);
          return readable ? { actions_caches: caches } : {};
        },
      }).map((cache) => [cache.name, cache.error ? `${cache.stale}: ${cache.error}` : cache.stale]),
    );
  let head = repo.commit({ "README.md": "1\n" });
  expect(read({ head, lastRun: repo.first })).toEqual({
    "ghostty-proof": false,
    "hmux-runtime-build": false,
    "hub-protocol": false,
    "mobile-rust": false,
    "windows-check": false,
    "linux-lints": false,
    "app-core": false,
    "desktop": false,
  });
  // One listing for all of them: a GitHub that hangs holds the run only once.
  expect(routes).toEqual(["repos/hebbianai/dure/actions/caches?ref=refs%2Fheads%2Fmain&sort=created_at&direction=desc&per_page=100"]);
  // A change to one cache's inputs makes only that cache stale.
  head = repo.commit({ "hmux/crates/terminal-core-ghostty/src/lib.rs": "ghostty 2\n" });
  expect(read({ head, lastRun: repo.first })).toEqual({
    "ghostty-proof": true,
    "hmux-runtime-build": false,
    "hub-protocol": false,
    "mobile-rust": false,
    "windows-check": false,
    "linux-lints": false,
    "app-core": false,
    "desktop": false,
  });
  // The Rust cache refills when the range since main's last checked run touches
  // what its key reads, and not again once a run there finished.
  const protocol = repo.commit({ "crates/dure-hub-protocol/Cargo.lock": repo.lock("0.2.1", "0.2.180") });
  expect(read({ head: protocol, lastRun: head })["hub-protocol"]).toBe(true);
  expect(read({ head: repo.commit({ "README.md": "2\n" }), lastRun: protocol })["hub-protocol"]).toBe(false);
  // Each Rust cache reads the files of its own workspaces.
  expect(read({ head: protocol, lastRun: head })["mobile-rust"]).toBe(false);
  const phone = repo.commit({ "mobile/src-tauri/Cargo.lock": repo.lock("0.2.1", "0.2.180") });
  expect(read({ head: phone, lastRun: protocol })).toMatchObject({ "hub-protocol": false, "mobile-rust": true });
  const desktop = repo.commit({ "src-tauri/Cargo.lock": repo.lock("0.2.1", "0.2.180") });
  expect(read({ head: desktop, lastRun: phone })).toMatchObject({ "mobile-rust": false, "windows-check": true, "linux-lints": true, "app-core": false, "desktop": true });
  // So does a change to the step's settings, but not to its comments.
  const workflowAt = (edit) => repo.commit({ [CACHE_WORKFLOW]: edit(fs.readFileSync(path.join(repo.root, CACHE_WORKFLOW), "utf8")) });
  const commented = workflowAt((text) => text.replace("shared-key: hub-protocol-", "# A note.\n          shared-key: hub-protocol-"));
  expect(read({ head: commented, lastRun: protocol })["hub-protocol"]).toBe(false);
  const setting = workflowAt((text) => text.replace("shared-key: hub-protocol-", "cache-on-failure: true\n          shared-key: hub-protocol-"));
  expect(read({ head: setting, lastRun: commented })["hub-protocol"]).toBe(true);
  // So does a missing copy for one system, or an unknown last run.
  const noWindows = current.filter((cache) => !cache.key.includes("windows"));
  expect(read({ head: setting, lastRun: setting, caches: noWindows })["hub-protocol"]).toBe(true);
  // The copy of a cache whose name starts the same is no copy of this one.
  const noAppCore = current.map((cache) => ({ ...cache, key: cache.key.replace("-app-core-", "-app-core-lints-") }));
  expect(read({ head: setting, lastRun: setting, caches: noAppCore })).toMatchObject({ "hub-protocol": false, "app-core": true });
  expect(read({ head: setting, lastRun: null })["hub-protocol"]).toBe(true);
  // When the caches can't be read, a hashed one waits for the next push. A Rust
  // cache refills, since that push's range would no longer hold the change.
  expect(read({ head: setting, lastRun: setting, readable: false })).toEqual({
    ...Object.fromEntries(["ghostty-proof", "hmux-runtime-build"].map((name) => [name, "false: main_cache_listing_invalid"])),
    ...Object.fromEntries(
      ["hub-protocol", "mobile-rust", "windows-check", "linux-lints", "app-core", "desktop"].map((name) => [name, "true: main_cache_listing_invalid"]),
    ),
  });
});

// main's caches on 2026-12-20, when six of them were older copies of another.
const copies = [
  ["2026-12-20T03:03:14.273473Z", 503, "v0-rust-windows-check-windows-2025-Windows_NT-x64-f2435387-a1dd9cfd"],
  ["2026-12-19T09:26:59.174125Z", 533, "v0-rust-hmux-Darwin-arm64-33d7b076-92191774"],
  ["2026-12-19T09:13:08.382292Z", 862, "v0-rust-linux-lints-Linux-x64-ecf7c4e2-8c5626ac"],
  ["2026-12-19T09:12:39.380935Z", 107, "hmux-ghostty-vt-proof-aarch64-apple-darwin-macOS-ARM64-cea009126aa003c1cf11"],
  ["2026-12-19T06:26:36.152914Z", 533, "v0-rust-hmux-Darwin-arm64-33d7b076-a7537264", "replaced"],
  ["2026-12-19T06:12:12.793545Z", 107, "hmux-ghostty-vt-proof-aarch64-apple-darwin-macOS-ARM64-79e8562863af4b4a77b6", "replaced"],
  ["2026-12-19T06:00:26.992757Z", 860, "v0-rust-linux-lints-Linux-x64-ecf7c4e2-fd17b575", "replaced"],
  ["2026-12-19T03:19:27.922455Z", 498, "v0-rust-windows-check-windows-2025-Windows_NT-x64-f2435387-75c4903d", "replaced"],
  ["2026-12-17T08:09:28.482090Z", 214, "hmux-runtime-build-macOS-ARM64-0955f49e963107a87df2"],
  ["2026-12-17T07:44:52.665322Z", 847, "v0-rust-linux-lints-Linux-x64-ecf7c4e2-ad72af77", "replaced"],
  ["2026-12-15T22:21:45.569383Z", 1922, "v0-rust-desktop-Darwin-arm64-33d7b076-fbd64e7d"],
  ["2026-12-15T22:06:58.757947Z", 620, "v0-rust-app-Linux-x64-ecf7c4e2-e3b8ba9b"],
  ["2026-12-15T08:04:30.547752Z", 595, "v0-rust-mobile-rust-macos-15-Darwin-arm64-33d7b076-dbb05bfe"],
  ["2026-12-15T08:04:27.150230Z", 1254, "v0-rust-mobile-rust-ubuntu-24.04-Linux-x64-ecf7c4e2-dbb05bfe"],
  ["2026-12-15T02:52:41.596385Z", 145, "v0-rust-hub-protocol-macos-15-Darwin-arm64-33d7b076-4a5fbbd1"],
  ["2026-12-15T02:42:28.261968Z", 148, "v0-rust-hub-protocol-windows-2025-Windows_NT-x64-f2435387-4a5fbbd1"],
  ["2026-12-15T02:42:06.775864Z", 177, "v0-rust-hub-protocol-ubuntu-24.04-Linux-x64-ecf7c4e2-4a5fbbd1"],
  ["2026-12-15T01:01:15.687641Z", 502, "v0-rust-hmux-Darwin-arm64-33d7b076-67bb3a6f", "replaced"],
  ["2026-12-14T20:06:00.104540Z", 135, "hmux-ghostty-vt-provenance-v2-macOS-ARM64"],
  ["2026-12-12T16:00:36.379845Z", 84, "v0-rust-relay-Linux-x64-ecf7c4e2-15c7fde4"],
  ["2026-12-08T18:09:59.105272Z", 4, "zsh-packages-ubuntu-24.04-X64"],
].map(([created_at, megabytes, key, replaced], id) => ({ id, key, created_at, last_accessed_at: replaced ? created_at : "2026-12-20T15:24:00Z", size_in_bytes: megabytes * 1e6, replaced: Boolean(replaced) }));

test("a copy of one of main's caches is replaced once a newer one of the same job and system exists", () => {
  const expected = copies.filter((copy) => copy.replaced).map((copy) => copy.key);
  expect(expected).toHaveLength(6);
  expect(replacedCopies(copies).map((copy) => copy.key)).toEqual(expected);
  // Whatever order they are listed in, the newest copy stays.
  expect(replacedCopies(copies.toReversed()).map((copy) => copy.key)).toEqual(expected);
  expect(replacedCopies(copies.filter((copy) => !copy.replaced))).toEqual([]);
  // A new toolchain changes the first of a Rust key's two hashes.
  const [older, newer] = ["ecf7c4e2", "0badc0de"].map((toolchain, day) => ({
    key: `v0-rust-relay-Linux-x64-${toolchain}-15c7fde4`,
    created_at: `2026-12-1${day}T00:00:00Z`,
    last_accessed_at: `2026-12-1${day}T00:00:00Z`,
  }));
  expect(replacedCopies([older, newer])).toEqual([older]);
});

test("the copy runs read last stays beside the newest, because its key is the one that fits main", () => {
  // After a revert main's key is an older copy's again. A refill that finds it
  // reads it and saves nothing, so it never becomes the newest.
  const copy = (hash, created, read) => ({
    key: `v0-rust-relay-Linux-x64-ecf7c4e2-${hash}`,
    created_at: `2026-12-${created}T00:00:00Z`,
    last_accessed_at: `2026-12-${read}T00:00:00Z`,
  });
  const [first, reverted, newest] = [copy("15c7fde4", 10, 11), copy("a1dd9cfd", 12, 16), copy("75c4903d", 14, 15)];
  expect(replacedCopies([first, reverted, newest])).toEqual([first]);
  // Once runs read the newest again, only that one stays.
  const readAgain = { ...newest, last_accessed_at: "2026-12-17T00:00:00Z" };
  expect(replacedCopies([first, reverted, readAgain]).map(({ key }) => key).toSorted()).toEqual([first.key, reverted.key].toSorted());
});

test("removes main's replaced copies, says what main keeps, and goes on after a failure", () => {
  const trim = (caches, refused = []) => {
    const routes = [];
    const removed = [];
    const result = removeReplacedCopies({
      repository: "hebbianai/dure",
      api: (route) => {
        routes.push(route);
        return { actions_caches: caches };
      },
      remove: (id) => {
        if (refused.includes(id)) throw new Error("HTTP 502");
        removed.push(id);
      },
    });
    return { ...result, routes, removed };
  };
  const all = trim(copies);
  // Only main's copies: a pull request's are its own.
  expect(all.routes).toEqual(["repos/hebbianai/dure/actions/caches?ref=refs%2Fheads%2Fmain&sort=created_at&direction=desc&per_page=100"]);
  expect(all.removed).toEqual(copies.filter((copy) => copy.replaced).map((copy) => copy.id));
  expect(all.failures).toBe(0);
  expect(all.summary).toContain("Main keeps 15 copies, 7.30 GB.");
  const [first] = all.removed;
  const one = trim(copies, [first]);
  expect(one.removed).toEqual(all.removed.slice(1));
  expect(one.failures).toBe(1);
  expect(one.summary).toContain(`Could not remove \`${copies[first].key}\`: HTTP 502`);
  expect(one.summary).toContain("Main keeps 16 copies, 7.84 GB.");
  expect(trim(copies.slice(0, 4))).toMatchObject({ removed: [], failures: 0 });
  expect(() => trim(undefined)).toThrow("main_cache_listing_invalid");
});

test("a cleanup that could not look or remove warns, and fails no run", () => {
  const bin = fs.mkdtempSync(path.join(os.tmpdir(), "dure-trim-caches-"));
  roots.push(bin);
  const trim = (gh) => {
    fs.writeFileSync(path.join(bin, "gh"), `#!/bin/sh\n${gh}\n`, { mode: 0o755 });
    return spawnSync(process.execPath, [path.resolve("scripts/public-ci.mjs"), "trim-caches"], {
      encoding: "utf8",
      env: { ...process.env, PATH: `${bin}${path.delimiter}${process.env.PATH}`, GITHUB_REPOSITORY: "hebbianai/dure", GITHUB_STEP_SUMMARY: "" },
    });
  };
  const unreadable = trim("echo 'HTTP 502' >&2; exit 1");
  expect(unreadable.status, unreadable.stderr).toBe(0);
  expect(unreadable.stdout).toContain("::warning::Could not look for replaced copies of main's caches");
  // Another run, or GitHub itself, may have removed a copy in between.
  fs.writeFileSync(path.join(bin, "caches.json"), JSON.stringify({ actions_caches: copies }));
  const gone = trim(`case "$*" in *DELETE*) echo 'HTTP 404' >&2; exit 1 ;; *) cat "${bin}/caches.json" ;; esac`);
  expect(gone.status, gone.stderr).toBe(0);
  expect(gone.stdout).toContain("::warning::6 replaced copies of main's caches could not be removed.");
});
