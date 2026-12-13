import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, expect, test } from "vitest";
import YAML from "yaml";
import {
  CACHE_WORKFLOW,
  ghosttyProofCacheKey,
  ghosttyProofCachePathspecs,
  ghosttyProofCacheStale,
  readGhosttyProofCacheStale,
} from "./lib/ghostty-proof-cache.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});
const workflowText = fs.readFileSync(CACHE_WORKFLOW, "utf8");

test("every cache step's key inputs are the ones a push watches, read from the same lines", () => {
  const { prefix, inputs } = ghosttyProofCacheKey(workflowText);
  expect(prefix).toBe("hmux-ghostty-vt-proof-aarch64-apple-darwin-");
  // Read the workflow independently: every step that restores or saves the
  // proof, in every job, must hash exactly these inputs.
  const workflow = YAML.parse(workflowText);
  const steps = Object.entries(workflow.jobs).flatMap(([job, { steps = [] }]) =>
    steps.filter((step) => String(step.with?.key ?? "").startsWith(prefix)).map((step) => ({ job, step })),
  );
  expect(new Set(steps.map(({ job }) => job))).toEqual(new Set(["hmux", "desktop"]));
  for (const { job, step } of steps) {
    const hashed = /hashFiles\(([^)]*)\)/.exec(step.with.key)[1].split(",").map((input) => input.trim().replace(/^'(.*)'$/, "$1"));
    expect(hashed, job).toEqual(inputs);
  }
  expect(ghosttyProofCachePathspecs(inputs)).toEqual(["scripts/ensure-ghostty-vt-proof.mjs", "hmux/crates/terminal-core-ghostty"]);
});

test("refuses cache steps that disagree or a key input it can't watch", () => {
  const key = (inputs) => `      - uses: actions/cache/restore@x\n        with:\n          key: hmux-ghostty-vt-proof-aarch64-apple-darwin-\${{ runner.os }}-\${{ hashFiles(${inputs}) }}\n`;
  expect(() => ghosttyProofCacheKey("jobs: {}\n")).toThrow("ghostty_proof_cache_key_missing");
  expect(() => ghosttyProofCacheKey(key("'a.mjs'") + key("'b.mjs'"))).toThrow("ghostty_proof_cache_keys_differ");
  expect(() => ghosttyProofCacheKey(key("'hmux/**/*.rs'"))).toThrow("ghostty_proof_cache_input_unsupported");
  expect(ghosttyProofCacheKey(key("'a.mjs', 'b/**'")).inputs).toEqual(["a.mjs", "b/**"]);
});

test("is stale without a cache on main newer than the last change to its inputs", () => {
  const lastChange = "2026-12-13T17:29:12Z";
  expect(ghosttyProofCacheStale({ caches: [], lastChange })).toBe(true);
  expect(ghosttyProofCacheStale({ caches: [{ created_at: "2026-12-13T17:00:00Z" }], lastChange })).toBe(true);
  expect(ghosttyProofCacheStale({ caches: [{ created_at: "2026-12-13T17:00:00Z" }, { created_at: "2026-12-13T18:10:00Z" }], lastChange })).toBe(false);
});

/** A repository holding the workflow and the key's inputs, with commits at chosen times. */
function repository() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "ghostty-proof-cache-"));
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

test("reads the last change to any key input from git, and main's caches from GitHub", () => {
  const repo = repository();
  repo.commit("scripts/ensure-ghostty-vt-proof.mjs", "2026-12-13T10:00:00Z");
  const routes = [];
  const read = (head, caches) =>
    readGhosttyProofCacheStale({
      cwd: repo.root,
      head,
      repository: "hebbianai/dure",
      api: (route) => {
        routes.push(route);
        return { actions_caches: caches };
      },
    });
  const cache = [{ key: "hmux-ghostty-vt-proof-aarch64-apple-darwin-macOS-ARM64-abc", created_at: "2026-12-13T11:00:00Z" }];
  let head = repo.commit("README.md", "2026-12-13T12:00:00Z");
  expect(read(head, cache)).toMatchObject({ stale: false, lastChange: "2026-12-13T10:00:00Z" });
  expect(routes[0]).toBe(
    "repos/hebbianai/dure/actions/caches?key=hmux-ghostty-vt-proof-aarch64-apple-darwin-&ref=refs%2Fheads%2Fmain&per_page=100",
  );
  // A change under either input makes that cache old.
  head = repo.commit("hmux/crates/terminal-core-ghostty/src/lib.rs", "2026-12-13T13:00:00Z");
  expect(read(head, cache)).toMatchObject({ stale: true, lastChange: "2026-12-13T13:00:00Z" });
  head = repo.commit("scripts/ensure-ghostty-vt-proof.mjs", "2026-12-13T14:00:00Z");
  expect(read(head, [{ created_at: "2026-12-13T14:30:00Z" }])).toMatchObject({ stale: false });
  expect(() =>
    readGhosttyProofCacheStale({ cwd: repo.root, head, repository: "hebbianai/dure", api: () => ({}) }),
  ).toThrow("ghostty_proof_cache_listing_invalid");
});
