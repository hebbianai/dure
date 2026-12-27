import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { STORES } from "./lib/store-steps.mjs";

const script = path.resolve(import.meta.dirname, "check-store-steps.mjs");
const temporaryDirectories = [];
const [APP, TEAM] = STORES;

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) {
    expect(directory.startsWith(path.join(os.tmpdir(), "dure-store-steps-"))).toBe(true);
    fs.rmSync(directory, { force: true, recursive: true });
  }
});

function git(root, ...args) {
  return execFileSync("git", ["-c", "commit.gpgsign=false", ...args], {
    cwd: root,
    encoding: "utf8",
    env: withoutLocalGitOverrides(),
  }).trim();
}

const APP_MAIN = [
  "-- The app store's steps.",
  "",
  "-- version 1",
  "CREATE TABLE agents (id TEXT PRIMARY KEY);",
  "",
  "-- step 1 -> 2 (oldest reader 1, oldest writer 1)",
  "CREATE TABLE notes (id TEXT PRIMARY KEY);",
  "",
].join("\n");
const TEAM_MAIN = "-- The team store's steps.\n\n-- step 0 -> 1\nCREATE TABLE organization (id TEXT);\n";

const APP_ROWS = "-- The app store's sample rows.\n\n-- version 1\nINSERT INTO agents (id) VALUES ('agents.id');\n";

function write(root, store, text, file = store.steps) {
  fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
  fs.writeFileSync(path.join(root, file), text);
}

// A repository whose main holds both stores' lists, or none.
function repository({ lists = true } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-store-steps-"));
  temporaryDirectories.push(root);
  git(root, "init", "--initial-branch=main");
  git(root, "config", "user.name", "Store Steps Test");
  git(root, "config", "user.email", "store-steps@example.com");
  if (lists) {
    write(root, APP, APP_MAIN);
    write(root, APP, APP_ROWS, APP.rows);
    write(root, TEAM, TEAM_MAIN);
  }
  git(root, "add", "-A");
  git(root, "commit", "--allow-empty", "-m", "main");
  return { root, main: git(root, "rev-parse", "HEAD") };
}

function check(root, environment) {
  const env = { ...withoutLocalGitOverrides(), ...environment };
  for (const [name, value] of Object.entries(env)) if (value === undefined) delete env[name];
  const result = spawnSync(process.execPath, [script], { cwd: root, encoding: "utf8", env });
  return { status: result.status, output: `${result.stdout}${result.stderr}` };
}

describe("check-store-steps", () => {
  it("passes a new step that follows main's newest, says it is additive and writes the summary", () => {
    const { root, main } = repository();
    write(root, APP, `${APP_MAIN}\n-- step 2 -> 3 (oldest reader 1, oldest writer 1)\nALTER TABLE notes ADD COLUMN body TEXT;\n`);
    const summary = path.join(root, "summary.md");
    const { status, output } = check(root, { DURE_STORE_STEPS_BASE: main, GITHUB_STEP_SUMMARY: summary });
    expect(output).toContain(`Store steps are compared with main at ${main.slice(0, 12)} (DURE_STORE_STEPS_BASE).`);
    expect(output).toContain("  main's newest step: 1 -> 2\n  step 2 -> 3: additive\n");
    expect(output).toContain("Team store (crates/dure-app/team-sqlite/store-steps.sql)\n  main's newest step: 0 -> 1\n  no new step; the next one is 1 -> 2\n");
    expect(output).toContain("Store steps check passed.");
    expect(status).toBe(0);
    expect(fs.readFileSync(summary, "utf8")).toContain("| 2 -> 3 | additive | — |");
  });

  it("says why a new step needs the lead without refusing it", () => {
    const { root, main } = repository();
    write(root, TEAM, `${TEAM_MAIN}\n-- step 1 -> 2\nUPDATE organization SET id = lower(id);\n`);
    const { status, output } = check(root, { DURE_STORE_STEPS_BASE: main });
    expect(output).toContain("  step 1 -> 2: needs the lead\n    - rewrites rows of organization\n");
    expect(status).toBe(0);
  });

  it("refuses a change to a step that is on main, and one numbered like main's newest", () => {
    const { root, main } = repository();
    write(root, APP, APP_MAIN.replace("CREATE TABLE notes (id TEXT PRIMARY KEY);", "CREATE TABLE notes (id TEXT);"));
    write(root, TEAM, `${TEAM_MAIN}\n-- step 0 -> 1\nCREATE TABLE marks (id TEXT);\n`);
    const summary = path.join(root, "summary.md");
    const { status, output } = check(root, { DURE_STORE_STEPS_BASE: main, GITHUB_STEP_SUMMARY: summary });
    expect(output).toContain("  refused: Step 1 -> 2 here is not main's: a step on main never changes.");
    expect(output).toContain("  refused: This change's step 0 -> 1 must be 1 -> 2, the next free one. Step 0 -> 1 is taken on main.");
    expect(output).toContain("Store steps check failed.");
    expect(status).toBe(1);
    expect(fs.readFileSync(summary, "utf8")).toContain("- **Refused:** This change's step 0 -> 1 must be 1 -> 2");
  });

  it("refuses a change to the sample rows of a step on main, and passes new rows under a new step", () => {
    const { root, main } = repository();
    write(root, APP, APP_ROWS.replace("'agents.id'", "'agent'"), APP.rows);
    const changed = check(root, { DURE_STORE_STEPS_BASE: main });
    expect(changed.output).toContain("  refused: The sample rows of version 1 here are not main's: those of a step on main never change");
    expect(changed.status).toBe(1);
    write(root, APP, `${APP_MAIN}\n-- step 2 -> 3 (oldest reader 1, oldest writer 1)\nCREATE TABLE marks (id TEXT);\n`);
    write(root, APP, `${APP_ROWS}\n-- step 2 -> 3\nINSERT INTO marks (id) VALUES ('marks.id');\n`, APP.rows);
    write(root, TEAM, "-- The team store's sample rows.\n\n-- step 0 -> 1\nINSERT INTO organization (id) VALUES ('o');\n", TEAM.rows);
    const added = check(root, { DURE_STORE_STEPS_BASE: main });
    expect(added.output).toContain("Store steps check passed.");
    expect(added.status).toBe(0);
  });

  it("compares a contributor's checkout with the fetched upstream main", () => {
    const { root, main } = repository();
    git(root, "remote", "add", "origin", "https://github.com/hebbianai/dure.git");
    git(root, "update-ref", "refs/remotes/origin/main", main);
    write(root, APP, APP_MAIN.replace("-- step 1 -> 2", "-- step 1 -> 3"));
    const { status, output } = check(root, { DURE_STORE_STEPS_BASE: undefined });
    expect(output).toContain(`compared with main at ${main.slice(0, 12)} (refs/remotes/origin/main).`);
    expect(output).toContain("refused: Main's step 1 -> 2 is step 1 -> 3 here");
    expect(status).toBe(1);
  });

  it("checks only a list's own numbering without a base, or where main has no list yet", () => {
    const { root, main } = repository({ lists: false });
    write(root, APP, APP_MAIN);
    write(root, TEAM, TEAM_MAIN);
    const compared = check(root, { DURE_STORE_STEPS_BASE: main });
    expect(compared.output).toContain("App store: main has no list of steps yet, so nothing on main is compared.");
    expect(compared.status).toBe(0);
    write(root, TEAM, `${TEAM_MAIN}\n-- step 2 -> 3\nCREATE TABLE marks (id TEXT);\n`);
    const unbased = check(root, { DURE_STORE_STEPS_BASE: "" });
    expect(unbased.output).toContain("Store steps are not compared with main: DURE_STORE_STEPS_BASE names no base.");
    expect(unbased.output).toContain("refused: Step 2 -> 3 should be 1 -> 2: each step follows the one before it by one.");
    expect(unbased.status).toBe(1);
  });

  it("refuses a store whose list is missing, naming how its tests write it", () => {
    const { root, main } = repository();
    fs.rmSync(path.join(root, TEAM.steps));
    const { status, output } = check(root, { DURE_STORE_STEPS_BASE: main });
    expect(output).toContain(
      "Team store: crates/dure-app/team-sqlite/store-steps.sql is missing. The store's tests write it: pnpm store:write",
    );
    expect(status).toBe(1);
  });
});
