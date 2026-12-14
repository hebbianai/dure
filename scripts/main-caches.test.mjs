import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, expect, test } from "vitest";
import YAML from "yaml";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
  CACHE_WORKFLOW,
  MAIN_CACHES,
  cachePathspecs,
  hashedCacheKey,
  mainCacheStale,
  readMainCaches,
  rustCacheKey,
} from "./lib/main-caches.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});
const workflowText = fs.readFileSync(CACHE_WORKFLOW, "utf8");
const workflow = YAML.parse(workflowText);
const planKey = (job) => `run${job.replace(/(^|-)(\w)/g, (_, __, letter) => letter.toUpperCase())}Checks`;

test("every cache step's key inputs are the ones a push watches, read from the same lines", () => {
  const hashed = (prefix) =>
    Object.entries(workflow.jobs).flatMap(([job, { steps = [] }]) =>
      steps
        .filter((step) => String(step.with?.key ?? "").startsWith(prefix))
        .map((step) => ({ job, inputs: /hashFiles\(([^)]*)\)/.exec(step.with.key)[1].split(",").map((input) => input.trim().replace(/^'(.*)'$/, "$1")) })),
    );
  // Read the workflow independently: every step that restores or saves a cache
  // hashes exactly the inputs a push watches, and only the job that refills it
  // on main uses it, besides the desktop job's copy of the Ghostty proof.
  const ghostty = hashedCacheKey(workflowText, "hmux-ghostty-vt-proof-");
  expect(ghostty.prefixes).toEqual(["hmux-ghostty-vt-proof-aarch64-apple-darwin-"]);
  expect(cachePathspecs(ghostty.inputs)).toEqual(["scripts/ensure-ghostty-vt-proof.mjs", "hmux/crates/terminal-core-ghostty"]);
  const runtime = hashedCacheKey(workflowText, "hmux-runtime-build-");
  expect(runtime).toEqual({ prefixes: ["hmux-runtime-build-"], inputs: ["hmux/Cargo.lock", "rust-toolchain.toml"] });
  for (const [{ prefixes, inputs }, jobs] of [[ghostty, ["hmux", "desktop"]], [runtime, ["desktop"]]]) {
    const steps = hashed(prefixes[0]);
    expect(new Set(steps.map(({ job }) => job))).toEqual(new Set(jobs));
    for (const step of steps) expect(step.inputs, step.job).toEqual(inputs);
  }
  // The Rust cache's own key: one prefix per matrix OS, and what it hashes.
  const sharedProtocol = workflow.jobs["shared-protocol"];
  const rust = sharedProtocol.steps.find((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
  expect(rust.with["shared-key"]).toBe("hub-protocol-${{ matrix.os }}");
  const folders = rust.with.workspaces.trim().split("\n");
  expect(rustCacheKey(workflowText, "hub-protocol")).toEqual({
    prefixes: sharedProtocol.strategy.matrix.os.map((name) => `v0-rust-hub-protocol-${name}-`),
    inputs: [...folders.flatMap((folder) => [`${folder}/Cargo.toml`, `${folder}/Cargo.lock`]), "rust-toolchain.toml"],
  });
  for (const input of rustCacheKey(workflowText, "hub-protocol").inputs) expect(fs.existsSync(input), input).toBe(true);
});

test("names the job that keeps each cache on main, and only main's runs keep them", () => {
  expect(MAIN_CACHES.map(({ name, job }) => [name, job])).toEqual([
    ["ghostty-proof", "runHmuxChecks"],
    ["hmux-runtime-build", "runDesktopChecks"],
    ["hub-protocol", "runSharedProtocolChecks"],
  ]);
  const main = "${{ github.ref == 'refs/heads/main' }}";
  const sharedProtocol = workflow.jobs["shared-protocol"].steps.find((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
  expect(sharedProtocol.with["save-if"]).toBe(main);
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
});

test("refuses cache steps that disagree or a key input it can't watch", () => {
  const key = (inputs) => `      - uses: actions/cache/restore@x\n        with:\n          key: hmux-ghostty-vt-proof-aarch64-apple-darwin-\${{ runner.os }}-\${{ hashFiles(${inputs}) }}\n`;
  const family = "hmux-ghostty-vt-proof-";
  expect(() => hashedCacheKey("jobs: {}\n", family)).toThrow("main_cache_key_missing");
  expect(() => hashedCacheKey(key("'a.mjs'") + key("'b.mjs'"), family)).toThrow("main_cache_keys_differ");
  expect(() => hashedCacheKey(key("'hmux/**/*.rs'"), family)).toThrow("main_cache_input_unsupported");
  expect(hashedCacheKey(key("'a.mjs', 'b/**'"), family).inputs).toEqual(["a.mjs", "b/**"]);
  expect(() => rustCacheKey("jobs: {}\n", "hub-protocol")).toThrow("main_cache_key_missing");
});

test("is stale while any prefix has no cache on main newer than the last change to its inputs", () => {
  const lastChange = "2026-12-13T17:29:12Z";
  const prefixes = ["v0-rust-hub-protocol-ubuntu-24.04-", "v0-rust-hub-protocol-macos-15-"];
  const cache = (os, created_at) => ({ key: `v0-rust-hub-protocol-${os}-Linux-x64-abc`, created_at });
  expect(mainCacheStale({ caches: [], prefixes, lastChange })).toBe(true);
  expect(mainCacheStale({ caches: [cache("ubuntu-24.04", "2026-12-13T18:00:00Z")], prefixes, lastChange })).toBe(true);
  expect(
    mainCacheStale({ caches: [cache("ubuntu-24.04", "2026-12-13T18:00:00Z"), cache("macos-15", "2026-12-13T17:00:00Z")], prefixes, lastChange }),
  ).toBe(true);
  expect(
    mainCacheStale({
      caches: [cache("ubuntu-24.04", "2026-12-13T18:00:00Z"), cache("macos-15", "2026-12-13T17:00:00Z"), cache("macos-15", "2026-12-13T18:10:00Z")],
      prefixes,
      lastChange,
    }),
  ).toBe(false);
});

/** A repository holding the workflow and the keys' inputs, with commits at chosen times. */
function repository() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "main-caches-"));
  roots.push(root);
  const git = (env, ...args) =>
    execFileSync("git", args, { cwd: root, encoding: "utf8", env: { ...withoutLocalGitOverrides(), ...env } }).trim();
  git({}, "init", "-q", "-b", "main");
  const commit = (file, when) => {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), `${when}\n`);
    git({}, "add", "--all");
    git(
      { GIT_AUTHOR_DATE: when, GIT_COMMITTER_DATE: when, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" },
      "-c", "commit.gpgsign=false", "commit", "-q", "-m", file,
    );
    return git({}, "rev-parse", "HEAD");
  };
  fs.mkdirSync(path.join(root, ".github/workflows"), { recursive: true });
  fs.writeFileSync(path.join(root, CACHE_WORKFLOW), workflowText);
  return { root, commit };
}

test("reads the last change to each cache's inputs from git, and main's caches from GitHub", () => {
  const repo = repository();
  repo.commit("scripts/ensure-ghostty-vt-proof.mjs", "2026-12-13T10:00:00Z");
  repo.commit("hmux/Cargo.lock", "2026-12-13T10:00:00Z");
  repo.commit("crates/dure-hub-protocol/Cargo.lock", "2026-12-13T10:00:00Z");
  const fresh = "2026-12-13T11:00:00Z";
  const all = [
    { key: "hmux-ghostty-vt-proof-aarch64-apple-darwin-macOS-ARM64-abc", created_at: fresh },
    { key: "hmux-runtime-build-macOS-ARM64-abc", created_at: fresh },
    ...["ubuntu-24.04", "windows-2025", "macos-15"].map((name) => ({ key: `v0-rust-hub-protocol-${name}-x-abc`, created_at: fresh })),
  ];
  const routes = [];
  const read = (head, caches = all) =>
    Object.fromEntries(
      readMainCaches({
        cwd: repo.root,
        head,
        repository: "hebbianai/dure",
        api: (route) => {
          routes.push(route);
          const prefix = decodeURIComponent(/key=([^&]*)/.exec(route)[1]);
          return { actions_caches: caches.filter((cache) => cache.key.startsWith(prefix)) };
        },
      }).map((cache) => [cache.job, cache.stale]),
    );
  let head = repo.commit("README.md", "2026-12-13T12:00:00Z");
  expect(read(head)).toEqual({ runHmuxChecks: false, runDesktopChecks: false, runSharedProtocolChecks: false });
  expect(routes.slice(0, 3)).toEqual([
    "repos/hebbianai/dure/actions/caches?key=hmux-ghostty-vt-proof-aarch64-apple-darwin-&ref=refs%2Fheads%2Fmain&per_page=100",
    "repos/hebbianai/dure/actions/caches?key=hmux-runtime-build-&ref=refs%2Fheads%2Fmain&per_page=100",
    "repos/hebbianai/dure/actions/caches?key=v0-rust-hub-protocol-&ref=refs%2Fheads%2Fmain&per_page=100",
  ]);
  // A change to one cache's inputs makes only that cache old.
  head = repo.commit("hmux/crates/terminal-core-ghostty/src/lib.rs", "2026-12-13T13:00:00Z");
  expect(read(head)).toEqual({ runHmuxChecks: true, runDesktopChecks: false, runSharedProtocolChecks: false });
  head = repo.commit("rust-toolchain.toml", "2026-12-13T14:00:00Z");
  expect(read(head)).toEqual({ runHmuxChecks: true, runDesktopChecks: true, runSharedProtocolChecks: true });
  // So does a missing copy for one OS.
  head = repo.commit("README.md", "2026-12-13T15:00:00Z");
  const later = all.map((cache) => ({ ...cache, created_at: "2026-12-13T14:30:00Z" })).filter((cache) => !cache.key.includes("windows"));
  expect(read(head, later)).toEqual({ runHmuxChecks: false, runDesktopChecks: false, runSharedProtocolChecks: true });
  expect(() =>
    readMainCaches({ cwd: repo.root, head, repository: "hebbianai/dure", api: () => ({}) }),
  ).toThrow("main_cache_listing_invalid: ghostty-proof");
});
