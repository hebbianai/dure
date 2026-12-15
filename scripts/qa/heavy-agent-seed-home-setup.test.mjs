import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, test } from "vitest";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { SEED_PLAN_FILE, seedConfig, seedPlan } from "./lib/heavy-agent-seed-plan.mjs";

const script = fileURLToPath(new URL("./heavy-agent-seed-home-setup.mjs", import.meta.url));
const ZSH = "/bin/zsh";
const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

const SMALL_SEED = {
  DURE_QA_SEED_AGENTS: "8", DURE_QA_SEED_WORKING: "2", DURE_QA_SEED_WAITING: "1",
  DURE_QA_SEED_STOPPED_PANES: "1", DURE_QA_SEED_PROJECTS: "2", DURE_QA_SEED_SPACES: "2",
};

/** A disposable root as the app runner makes it, and the setup's
 * environment: this test's own, without a shell or seed setting of the
 * caller's. */
function disposableRoot(seed = SMALL_SEED) {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "dure-heavy-agent-seed-home-")));
  roots.push(root);
  const home = path.join(root, "home");
  fs.mkdirSync(home, { mode: 0o700 });
  const inherited = Object.fromEntries(Object.entries(process.env)
    .filter(([name]) => name !== "ZDOTDIR" && !name.startsWith("DURE_QA_SEED_")));
  return { root, home, env: { ...inherited, ...seed, HOME: home, DURE_QA_STATE_ROOT: root } };
}

function setUp(env) {
  return spawnSync(process.execPath, [script], { encoding: "utf8", env });
}

describe("heavy agent seed home setup", () => {
  test("writes the plan the client follows", () => {
    const { home, env } = disposableRoot();
    const setup = setUp(env);
    expect(setup.status, setup.stderr).toBe(0);
    const written = JSON.parse(fs.readFileSync(path.join(home, SEED_PLAN_FILE), "utf8"));
    const config = seedConfig(SMALL_SEED);
    expect(written).toEqual(JSON.parse(JSON.stringify({ schema: 1, config, plan: seedPlan(config) })));
  });

  test("makes every project a trusted repository with one commit", () => {
    const { home, env } = disposableRoot();
    expect(setUp(env).status).toBe(0);
    const claudeState = JSON.parse(fs.readFileSync(path.join(home, ".claude.json"), "utf8"));
    expect(fs.readFileSync(path.join(home, ".claude", ".claude.json"), "utf8")).toBe(JSON.stringify(claudeState));
    expect(claudeState.hasCompletedOnboarding).toBe(true);
    const directories = ["projects/api", "projects/web"].map((directory) => path.join(home, directory));
    expect(Object.keys(claudeState.projects).sort()).toEqual(directories);
    for (const directory of directories) {
      expect(claudeState.projects[directory].hasTrustDialogAccepted).toBe(true);
      const commits = execFileSync("git", ["rev-list", "--count", "HEAD"],
        { cwd: directory, env: withoutLocalGitOverrides(), encoding: "utf8" });
      expect(commits.trim()).toBe("1");
    }
  });

  test("puts the QA stand-in first as claude in a login shell", (context) => {
    context.skip(!fs.existsSync(ZSH), `${ZSH} is not installed; the backend resolves claude through a zsh login shell`);
    const { home, env } = disposableRoot();
    expect(setUp(env).status).toBe(0);
    const lookup = spawnSync(ZSH, ["-lc", "command -v claude && claude --version"],
      { encoding: "utf8", env, stdio: ["ignore", "pipe", "pipe"], timeout: 10_000 });
    expect(lookup.status, lookup.stderr).toBe(0);
    expect(lookup.stdout.split("\n").slice(0, 2)).toEqual([path.join(home, ".local", "bin", "claude"), "claude-code 0.0.0-dure-qa"]);
  });

  test("refuses a HOME outside its disposable root", () => {
    const { env } = disposableRoot();
    const elsewhere = disposableRoot();
    const setup = setUp({ ...env, HOME: elsewhere.home });
    expect(setup.status).not.toBe(0);
    expect(setup.stderr).toContain("escaped its isolated root");
    expect(fs.readdirSync(elsewhere.home)).toEqual([]);
  });

  test("refuses a seed the app cannot hold before it writes anything", () => {
    const { home, env } = disposableRoot({ DURE_QA_SEED_AGENTS: "10", DURE_QA_SEED_WORKING: "20" });
    const setup = setUp(env);
    expect(setup.status).not.toBe(0);
    expect(setup.stderr).toContain("exceed DURE_QA_SEED_AGENTS");
    expect(fs.readdirSync(home)).toEqual([]);
  });
});
