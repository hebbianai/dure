import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { LEAD_APPROVED_LABEL } from "../cli/lib/lead-run-prompt.mjs";
import { MAX_RUN_PROMPT_BYTES } from "../cli/lib/run-prompt.mjs";
import { nodeProgram, program } from "./lib/dure-cli-local-backend-fixture.mjs";
import { scriptTestEnvironment } from "./lib/script-test-environment.mjs";

const cli = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

const repository = "Owner/Project";
const repo = ["--repo", repository];
const queue = { url: "https://github.com/Owner/Project/queue/trunk" };
const branch = { name: "trunk" };
const review = ["--merge-policy", "review"];
const claimed = "lead:claimed";
const founder = "needs:founder";

// Run the real CLI. Only gh is on PATH, including on Windows.
function lead(args, fixture = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-lead-"));
  roots.push(root);
  const env = scriptTestEnvironment({
    PATH: root, HOME: root, USERPROFILE: root, DURE_HOME: join(root, "dure"),
    HMUX_DISCOVERY_ROOT: join(root, "hmux"), FIXTURE: JSON.stringify(fixture),
  });
  if (!fixture.missing) nodeProgram(join(root, program("gh")), `
    const fs = require("node:fs");
    const f = JSON.parse(process.env.FIXTURE);
    const args = process.argv.slice(2);
    fs.appendFileSync("calls", JSON.stringify(args) + "\\n");
    function finish(value, status = 0) {
      fs.writeSync(status ? 2 : 1, typeof value === "string" ? value : JSON.stringify(value));
      process.exit(status);
    }
    if (f.timeout) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 45000);
    if (f.error) finish(f.error, f.code ?? 1);
    if (args[0] === "repo") finish({ nameWithOwner: f.checkout ?? "Owner/Project" });
    if (args[1] === "graphql") {
      finish(f.response ?? { data: { repository: { defaultBranchRef: { name: "trunk" }, mergeQueue: null } } });
    }
    if (args[0] === "api") {
      const name = args[1].split("/").pop();
      if (f.present?.includes(name) || fs.existsSync(name.replace(":", "-"))) finish("");
      finish("gh: Not Found (HTTP 404)", 1);
    }
    if (args[0] === "label" && args[1] === "create") {
      if (args[2] === f.refused) finish("gh: Forbidden (HTTP 403)", 1);
      fs.writeFileSync(args[2].replace(":", "-"), "");
      if (args[2] === f.race) finish("gh: Label already exists (HTTP 422)", 1);
      finish("created");
    }
    finish("Unexpected gh call", 1);
  `, env);
  const result = spawnSync(process.execPath, [cli, "lead", ...args], {
    cwd: root, env, encoding: "utf8", timeout: 30_000,
  });
  expect(result.error).toBeUndefined();
  expect(existsSync(env.DURE_HOME)).toBe(false);
  const log = join(root, "calls");
  const calls = existsSync(log) ? readFileSync(log, "utf8").trim().split("\n").map(JSON.parse) : [];
  return { ...result, calls };
}

function refused(result, reason) {
  expect(result.status).toBe(1);
  expect(result.stdout).toBe("");
  expect(result.stderr).toMatch(/^[^\n]+\.\n$/);
  expect(result.stderr).toMatch(reason);
}

describe("dure lead", () => {
  it("shows the two commands, examples and guide on one screen without running gh", () => {
    const help = lead(["--help"]);
    expect(help.status).toBe(0);
    expect(help.calls).toEqual([]);
    expect(lead([]).stdout).toBe(help.stdout);
    expect(help.stdout.split("\n").length).toBeLessThanOrEqual(24);
    for (const form of ["brief ISSUE", "labels", "brief 123", "labels --merge-policy review"]) {
      expect(help.stdout).toContain(`dure lead ${form}`);
    }
    expect(help.stdout).toContain("dure skills get dure-lead");
  });

  it.each([
    [["brief"], /positive/],
    [["brief", "0"], /positive/],
    [["brief", "-1"], /positive/],
    [["brief", "3.5"], /positive/],
    [["brief", "1e3"], /positive/],
    [["brief", "9007199254740993"], /positive/],
    [["brief", "1", "--repo", "bad/.."], /--repo OWNER\/REPO/],
    [["labels", "--repo", "github.com/a/b"], /OWNER\/REPO/],
    [["labels", "--repo", "a/b;echo"], /OWNER\/REPO/],
    [["brief", "1", "--worktree", "../other"], /--worktree.*lowercase/],
    [["brief", "1", "--worktree", "Uppercase"], /--worktree.*lowercase/],
    [["brief", "1", "--worktree", "a".repeat(65)], /--worktree.*64/],
    [["brief", "1", "--merge-policy", "manual"], /auto or review/],
    [["labels", "--merge-policy", "AUTO"], /auto or review/],
    [["labels", "--checks", "lint"], /--checks/],
    [["labels", "--repo"], /--repo needs OWNER\/REPO/],
    [["labels", "--merge-policy"], /--merge-policy needs a merge policy/],
    [["brief", "1", "--repo"], /--repo needs OWNER\/REPO/],
    [["brief", "1", "--checks"], /--checks needs .*commands/],
    [["brief", "1", "--worktree"], /--worktree needs a worktree name/],
    [["brief", "1", "--merge-policy"], /--merge-policy needs a merge policy/],
    [["brief", "1", "--checks", "--json"], /--checks needs/],
    [["brief", "1", "--checks", "   "], /--checks needs/],
    [["brief", "1", "--checks", "a\u0007b"], /--checks.*control/],
    [["brief", "1", "--merge-policy", "review", "--merge-policy", "auto"], /--merge-policy.*once/],
  ])("refuses %j before starting gh", (args, reason) => {
    const result = lead(args);
    refused(result, reason);
    expect(result.calls).toEqual([]);
  });
});

describe("dure lead brief", () => {
  it("checks the repository returned by gh repo view before using it", () => {
    const result = lead(["brief", "123"], { checkout: "../../other" });
    refused(result, /OWNER\/REPO/);
    expect(result.calls).toHaveLength(1);
  });

  it("writes only the worker prompt, with the checkout and project defaults", () => {
    const result = lead(["brief", "123"]);
    expect(result.status, result.stderr).toBe(0);
    expect(result.stderr).toBe("");
    expect(result.calls).toEqual([["repo", "view", "--json", "nameWithOwner"], expect.any(Array)]);
    expect(result.stdout).toMatch(/^You are a worker agent started by a Dure lead for Owner\/Project issue #123\./);
    expect(result.stdout).toContain("Project checks: the checks that AGENTS.md or CONTRIBUTING.md names.");
    expect(result.stdout).toContain("(`agent/work-123`), created from trunk.");
    expect(result.stdout).toMatch(/out of every public comment\.\n$/);
    const json = lead(["brief", "123", ...repo, "--json"]);
    expect(JSON.parse(json.stdout).brief).toBe(result.stdout);
  });

  it.each([
    ["auto", null, "gh pr merge <pr> --squash --delete-branch"],
    ["auto", queue, "enqueuePullRequest"],
    ["review", queue, "do not merge"],
    ["review", null, "do not merge"],
  ])("fills the %s brief with queue %j from a single GitHub read", (mergePolicy, mergeQueue, step) => {
    const checks = "pnpm lint, 'a' \"b\" \\path $& $1\npnpm typecheck";
    const result = lead(["brief", "123", ...repo, "--checks", checks, "--merge-policy", mergePolicy,
      "--worktree", "work-123-2", "--json"], { response: { data: { repository: { defaultBranchRef: branch, mergeQueue } } } });
    expect(result.status, result.stderr).toBe(0);
    expect(result.calls).toHaveLength(1);
    const [call] = result.calls;
    expect(call.slice(0, 2)).toEqual(["api", "graphql"]);
    expect(call).toContain("owner=Owner");
    expect(call).toContain("name=Project");
    const query = call.find((arg) => arg.startsWith("query="));
    expect(query).toContain("defaultBranchRef { name }");
    expect(query).toContain("mergeQueue { url }");
    expect(query).not.toContain("mutation");
    const report = JSON.parse(result.stdout);
    expect(report).toEqual({
      schemaVersion: 1, apiVersion: "dure.lead/v1", kind: "dure.lead.brief",
      repository, base: "trunk", mergeQueue: Boolean(mergeQueue), mergePolicy, issue: 123,
      branch: "agent/work-123-2", brief: expect.any(String),
    });
    const { brief } = report;
    for (const text of ["gh issue view 123 --repo Owner/Project --comments", "(`agent/work-123-2`), created from trunk",
      `Project checks: ${checks}.`, "against trunk", "Closes #123", "gh pr checks <pr> --watch", step]) {
      expect(brief).toContain(text);
    }
    expect(brief).not.toMatch(/<[A-Z]+>/);
    expect(brief.includes("--squash --delete-branch")).toBe(mergePolicy === "auto" && !mergeQueue);
    expect(brief.includes("enqueuePullRequest")).toBe(mergePolicy === "auto" && Boolean(mergeQueue));
    expect(brief.includes("do not merge")).toBe(mergePolicy === "review");
    expect(Buffer.byteLength(brief)).toBeLessThanOrEqual(MAX_RUN_PROMPT_BYTES);
  });

  it("keeps the queue state, removal reason and failed run in the worker's instructions", () => {
    const { stdout } = lead(["brief", "123", ...repo], {
      response: { data: { repository: { defaultBranchRef: branch, mergeQueue: queue } } },
    });
    const query = stdout.match(/`gh api graphql [^\n]*query='query[^\n]*'`/)?.[0];
    for (const field of ["--repo Owner/Project", " state ", " isInMergeQueue ", "REMOVED_FROM_MERGE_QUEUE_EVENT", "reason", "beforeCommit"]) {
      expect(query).toContain(field);
    }
    expect(stdout).toContain("gh run list --repo Owner/Project --event merge_group --commit <oid>");
  });

  it.each([
    [{ missing: true }, /install gh/i],
    [{ error: "To get started with GitHub CLI, please run: gh auth login", code: 4 }, /gh auth login/],
    [{ error: "gh: not authenticated" }, /gh auth login/],
    [{ error: "gh: Could not resolve to a Repository" }, /access/],
    [{ timeout: true }, /timed out|time limit/],
    [{ response: "not JSON" }, /read|invalid/i],
    [{ response: { data: { repository: null } } }, /access/],
    [{ response: { data: { repository: { defaultBranchRef: null, mergeQueue: null } } } }, /branch/],
    [{ response: { data: { repository: { defaultBranchRef: { name: "bad\nbranch" }, mergeQueue: null } } } }, /branch/],
    [{ response: { data: { repository: { defaultBranchRef: branch } } } }, /queue/],
    [{ response: { data: { repository: { defaultBranchRef: branch, mergeQueue: { url: [queue.url] } } } } }, /queue/],
    [{ response: { data: { repository: { defaultBranchRef: branch, mergeQueue: {} } } } }, /queue/],
    [{ response: { data: { repository: { defaultBranchRef: branch, mergeQueue: null } },
      errors: [{ message: "Cannot read merge queue" }] } }, /queue/],
  ])("prints no brief when gh cannot establish the merge rules (%j)", (fixture, reason) => {
    refused(lead(["brief", "123", ...repo], fixture), reason);
  });

  it("prints no JSON brief if gh exits with a GraphQL error", () => {
    refused(lead(["brief", "123", ...repo, ...review, "--json"], { error: "gh: mergeQueue unavailable" }), /queue/);
  });

  it("refuses a brief too large for a Run without truncating checks", () => {
    refused(lead(["brief", "123", "--checks", "é".repeat(MAX_RUN_PROMPT_BYTES / 2)]), /--checks/);
  });
});

describe("dure lead labels", () => {
  const create = (name, color, description) =>
    ["label", "create", name, ...repo, "--color", color, "--description", description];
  const created = (result) => result.calls.filter(([command]) => command === "label");

  it("stops on a missing sign-in before creating anything", () => {
    const result = lead(["labels", ...repo], { error: "HTTP 401: Bad credentials" });
    refused(result, /gh auth login/);
    expect(created(result)).toEqual([]);
  });

  it("makes both missing labels for auto in the current checkout", () => {
    const result = lead(["labels"]);
    expect(result.status, result.stderr).toBe(0);
    expect(result.stdout).toBe("lead:claimed made\nneeds:founder made\n");
    expect(created(result)).toEqual([
      create(claimed, "0E8A16", "A lead agent has started a worker on this issue"),
      create(founder, "D93F0B", "Needs a product decision from a person"),
    ]);
    expect(result.calls.flat()).not.toContain(LEAD_APPROVED_LABEL);
  });

  it("creates only the labels a repository lacks, so an existing label keeps its own text", () => {
    const result = lead(["labels", ...repo, ...review, "--json"], { present: [claimed] });
    expect(result.status, result.stderr).toBe(0);
    expect(result.calls.filter(([command]) => command === "api")).toEqual(
      [claimed, founder, LEAD_APPROVED_LABEL].map((name) => ["api", `repos/${repository}/labels/${name}`, "--silent"]),
    );
    expect(created(result)).toEqual([
      create(founder, "D93F0B", "Needs a product decision from a person"),
      create(LEAD_APPROVED_LABEL, "1D76DB", "A person approved this pull request for the lead to merge"),
    ]);
    expect(result.calls.flat()).not.toContain("--force");
    expect(JSON.parse(result.stdout)).toEqual({
      schemaVersion: 1, apiVersion: "dure.lead/v1", kind: "dure.lead.labels", repository, mergePolicy: "review",
      labels: [{ name: claimed, status: "already there" }, { name: founder, status: "made" },
        { name: LEAD_APPROVED_LABEL, status: "made" }],
    });
  });

  it("creates nothing when the repository cannot be read", () => {
    const result = lead(["labels", ...repo], { error: "gh: Forbidden (HTTP 403)" });
    refused(result, /access/);
    expect(created(result)).toEqual([]);
  });

  it("leaves all three existing labels alone", () => {
    const result = lead(["labels", ...repo, ...review], { present: [claimed, founder, LEAD_APPROVED_LABEL] });
    expect(result.status).toBe(0);
    expect(created(result)).toEqual([]);
    expect(result.stdout).toBe("lead:claimed already there\nneeds:founder already there\nlead:approved already there\n");
  });

  it("recognizes a concurrent creation after the first read", () => {
    const result = lead(["labels", ...repo], { race: claimed });
    expect(result.status, result.stderr).toBe(0);
    expect(result.stdout).toBe("lead:claimed already there\nneeds:founder made\n");
  });

  it("reports a refused label and still makes the others", () => {
    const result = lead(["labels", ...repo, ...review], { refused: founder });
    expect(result.status).toBe(1);
    expect(result.stderr).toMatch(/needs:founder.*access|access.*needs:founder/);
    expect(result.stdout).toContain("lead:claimed made");
    expect(result.stdout).toContain("lead:approved made");
    expect(created(result).map((call) => call[2])).toEqual([claimed, founder, LEAD_APPROVED_LABEL]);
  });
});
