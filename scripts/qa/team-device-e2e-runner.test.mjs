import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, test } from "vitest";

const runner = path.join(path.dirname(fileURLToPath(import.meta.url)), "team-device-e2e-runner.sh");

// Stands in for the desktop's test binary: it takes a filter, --exact, --skip
// and --list as libtest does (and, like it, --exact only once), and each test
// it runs notes its root and whether another ran there before.
const TEST_BINARY = `#!/usr/bin/env node
const fs = require("node:fs"), path = require("node:path");
const args = process.argv.slice(2), filters = [], skips = [];
const tests = { "team::e2e_tests::chat": 1, "team::e2e_tests::restart": 1, "team::e2e_tests::restart_twice": 1, "team::watch::stops": 0 };
for (let at = 0; at < args.length; at += 1) {
  if (args[at] === "--skip") skips.push(args[(at += 1)]);
  else if (!args[at].startsWith("--")) filters.push(args[at]);
}
const count = (flag) => args.filter((each) => each === flag).length;
if (count("--exact") > 1) { console.error("error: Option 'exact' given more than once"); process.exit(1); }
const matches = (name, filter) => (count("--exact") ? name === filter : name.includes(filter));
const chosen = Object.keys(tests).filter((name) => tests[name] === (count("--ignored") ? 1 : 0)
  && (filters.length === 0 || filters.some((each) => matches(name, each))) && !skips.some((each) => matches(name, each)));
if (count("--list")) { for (const name of chosen) console.log(name + ": test"); process.exit(0); }
const { DURE_QA_TEAM_E2E_ROOT: root, HOME, DURE_HOME, HMUX_DISCOVERY_ROOT } = process.env;
let failed = false;
for (const name of chosen) {
  const marker = path.join(root, "scenario");
  fs.appendFileSync(process.env.STAND_IN_LOG, JSON.stringify({ name, root, HOME, DURE_HOME, HMUX_DISCOVERY_ROOT,
    shared: fs.existsSync(marker), made: fs.existsSync(DURE_HOME) && fs.existsSync(HMUX_DISCOVERY_ROOT) }) + "\\n");
  fs.writeFileSync(marker, name);
  failed = failed || name === process.env.STAND_IN_FAILS;
}
process.exit(failed ? 101 : 0);
`;

describe.skipIf(process.platform === "win32")("the team e2e runner", () => {
  let directory;
  beforeEach(() => {
    directory = fs.mkdtempSync(path.join(os.tmpdir(), "team-e2e-runner-test-"));
    fs.writeFileSync(path.join(directory, "tests"), TEST_BINARY, { mode: 0o755 });
    fs.mkdirSync(path.join(directory, "tmp"));
  });
  afterEach(() => fs.rmSync(directory, { recursive: true, force: true }));

  const run = (args, env = {}) => {
    const log = path.join(directory, "log");
    const ended = spawnSync("sh", [runner, path.join(directory, "tests"), ...args], {
      encoding: "utf8",
      env: { ...process.env, TMPDIR: path.join(directory, "tmp"), STAND_IN_LOG: log, ...env },
    });
    const ran = fs.existsSync(log)
      ? fs.readFileSync(log, "utf8").trim().split("\n").map((line) => JSON.parse(line))
      : [];
    const kept = fs.existsSync(path.join(directory, "tmp")) ? fs.readdirSync(path.join(directory, "tmp")) : [];
    return { status: ended.status, stderr: ended.stderr, stdout: ended.stdout, ran, names: ran.map(({ name }) => name), kept };
  };
  const all = ["team::e2e_tests::chat", "team::e2e_tests::restart", "team::e2e_tests::restart_twice"];

  test("gives each scenario a root of its own and leaves nothing of one that passes", () => {
    const { status, ran, names, kept } = run(["team::e2e_tests", "--ignored", "--nocapture"]);
    expect(status).toBe(0);
    expect(names).toEqual(all);
    expect(new Set(ran.map(({ root }) => root)).size).toBe(3);
    for (const { root, HOME, DURE_HOME, HMUX_DISCOVERY_ROOT, shared, made } of ran) {
      expect(root.startsWith(path.join(directory, "tmp"))).toBe(true);
      expect([HOME, DURE_HOME, HMUX_DISCOVERY_ROOT]).toEqual(
        [`${root}/home`, `${root}/home/.dure`, `${root}/home/hmux-discovery`]);
      expect({ shared, made }).toEqual({ shared: false, made: true });
    }
    expect(kept).toEqual([]);
  });

  test("runs the scenarios a command line names, also by exact names, each alone", () => {
    expect(run(["team::e2e_tests::restart", "--exact", "--ignored"]).names).toEqual([all[1]]);
    fs.rmSync(path.join(directory, "log"));
    const two = run([all[0], all[1], "--exact", "--ignored"]);
    expect(two.names).toEqual([all[0], all[1]]);
    expect(two.ran.some(({ shared }) => shared)).toBe(false);
  });

  test("goes on after a failure, keeps that root and ends as it did", () => {
    const { status, names, ran, kept, stderr } = run(["team::e2e_tests", "--ignored"], { STAND_IN_FAILS: all[0] });
    expect(status).toBe(101);
    expect(names).toEqual(all);
    expect(kept).toEqual([path.basename(ran[0].root)]);
    expect(stderr).toContain(`kept this run's root: ${ran[0].root}`);
  });

  test("runs nothing without a scenario, with another test, or without a root", () => {
    for (const args of [["team::e2e_tests"], ["no_such", "--ignored"], ["team::", "--nocapture"]]) {
      expect(run(args)).toMatchObject({ status: 2, names: [] });
    }
    fs.rmSync(path.join(directory, "tmp"), { recursive: true });
    const rootless = run(["team::e2e_tests", "--ignored"]);
    expect(rootless.status).not.toBe(0);
    expect(rootless.names).toEqual([]);
  });

  test("lists the tests as the binary does", () => {
    const { status, stdout, names } = run(["team::e2e_tests", "--ignored", "--list"]);
    expect(status).toBe(0);
    expect(stdout.trim().split("\n")).toEqual(all.map((name) => `${name}: test`));
    expect(names).toEqual([]);
  });
});
