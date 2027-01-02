import { execFileSync, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, posix, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import { parse as parseToml } from "smol-toml";
import { afterEach, describe, expect, it } from "vitest";
import { parse } from "yaml";
import { testCommands } from "./app-core-tests.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { REPLACED_ENTRY_STEP } from "./lib/main-merge-queue.mjs";
import { PUSH_GATE_SCRIPTS } from "./lib/push-gate-contract.mjs";
import { MACOS_LABEL } from "./lib/pull-request-macos-checks.mjs";
import { classifyChangedPaths, onSensitiveGround, PUSH_GATE_SCOPES, SENSITIVE_GROUND, suiteOwnsPath } from "./lib/push-gate-scope.mjs";
import {
  DEADLINE_SENSITIVE_PROCESS_TEST_PATHS,
  NODE_TEST_PATHS,
  PROCESS_FIXTURE_TEST_PATHS,
  SCRIPT_TEST_GROUPS,
  scriptTestProjectForPath,
} from "./lib/script-test-projects.mjs";
import {
  checkedMainCommits,
  checkedQueueEntries,
  findPushBase,
  lastCheckedMainRun,
  LONG_JOBS,
  mainChecksReach,
  HOSTED_MACOS_JOBS,
  LINUX_LINTED_JOBS,
  PARTLY_MACOS_JOBS,
  LONG_JOB_NAMES,
  planPublicCi,
  pullRequestPasses,
  replacedEntry,
  RUST_JOB_SCOPES,
  TRUSTED_RUN_HOURS,
} from "./public-ci.mjs";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const workflow = parse(
  readFileSync(resolve(repositoryRoot, ".github/workflows/public-repository.yml"), "utf8"),
);
// Code job result -> the plan output that selects that job.
const codeResults = {
  STORE_STEPS_RESULT: "RUN_CODE_CHECKS",
  FRONTEND_TYPES_RESULT: "RUN_CODE_CHECKS",
  FRONTEND_RESULT: "RUN_CODE_CHECKS",
  SCRIPTS_VITEST_RESULT: "RUN_CODE_CHECKS",
  SCRIPTS_GROUPED_RESULT: "RUN_CODE_CHECKS",
  MOBILE_WEB_RESULT: "RUN_CODE_CHECKS",
  MACOS_TURN_RESULT: "RUN_MACOS_TURN",
  MACOS_IN_QUEUE_RESULT: "MACOS_IN_QUEUE",
  LINUX_LINTS_RESULT: "RUN_LINUX_LINTS",
  SHARED_PROTOCOL_RESULT: "RUN_SHARED_PROTOCOL_CHECKS",
  MOBILE_RUST_RESULT: "RUN_MOBILE_RUST_CHECKS",
  WINDOWS_RESULT: "RUN_WINDOWS_CHECKS",
  SAMPLER_RESULT: "RUN_SAMPLER_CHECKS",
  DEPENDENCY_ADVISORIES_RESULT: "RUN_CODE_CHECKS",
  HMUX_RESULT: "RUN_HMUX_CHECKS",
  HMUX_LINUX_RESULT: "RUN_HMUX_CHECKS",
  APP_LINTS_RESULT: "RUN_APP_CHECKS",
  APP_BUILD_RESULT: "RUN_APP_TESTS",
  APP_RESULT: "RUN_APP_TESTS",
  DESKTOP_RESULT: "RUN_DESKTOP_CHECKS",
  RELAY_RESULT: "RUN_RELAY_CHECKS",
};
const fixtures = [];
// Test the hosted branch here; ci-queue-runners.test.mjs exhausts event routing.
const hostedRunner = (job, os = "ubuntu-24.04") => job["runs-on"].startsWith("${{")
  ? runInNewContext(job["runs-on"].slice(3, -2), { vars: {}, github: {}, matrix: { os } })
  : job["runs-on"];

// Evaluates a GitHub expression as JavaScript, with GitHub's null-safe property
// access and hyphenated job ids.
const evaluateExpression = (source, context) =>
  runInNewContext(
    String(source)
      .replace(/^\$\{\{\s*|\s*\}\}$/g, "")
      .replace(/(needs|steps)\.([a-z]+(?:-[a-z]+)+)/g, '$1["$2"]')
      .replace(/([\w\]])\.(?=[A-Za-z_])/g, "$1?."),
    context,
  );

// GitHub's format(), for the expressions the tests evaluate.
const format = (template, ...values) => template.replace(/\{(\d+)\}/g, (_, index) => values[index]);

// The proof's cache root on a hosted runner, where the Actions caches apply.
const hostedProofRoot = (value) =>
  value.startsWith("${{") && value.endsWith("}}")
    ? evaluateExpression(value, { format, runner: { environment: "github-hosted", temp: "${{ runner.temp }}" } })
    : value;

afterEach(() => {
  for (const fixture of fixtures.splice(0)) {
    expect(fixture.startsWith(join(tmpdir(), "dure-public-ci-"))).toBe(true);
    rmSync(fixture, { recursive: true, force: true });
  }
});

function repositoryFixture() {
  const cwd = mkdtempSync(join(tmpdir(), "dure-public-ci-"));
  fixtures.push(cwd);
  const environment = withoutLocalGitOverrides();
  const git = (...args) =>
    execFileSync("git", ["-C", cwd, ...args], {
      env: environment,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  const write = (path, content = "changed\n") => {
    mkdirSync(dirname(join(cwd, path)), { recursive: true });
    writeFileSync(join(cwd, path), content);
  };
  const commit = () => {
    git("add", "--all");
    git(
      "-c",
      "core.hooksPath=/dev/null",
      "commit",
      "--quiet",
      "--no-gpg-sign",
      "-m",
      "fixture change",
    );
    return git("rev-parse", "HEAD");
  };
  git("init", "--quiet", "--initial-branch=main");
  git("config", "user.name", "Public CI fixture");
  git("config", "user.email", "public-ci@example.invalid");
  git("config", "commit.gpgsign", "false");
  // A commit starts it in the background, where it writes while the fixture is removed.
  git("config", "maintenance.auto", "false");
  write("README.md", "# Fixture\n");
  write("src/app.ts", "export const value = 1;\n");
  write("package.json", '{"private":true}\n');
  const base = commit();
  return { cwd, git, write, commit, base };
}

function results(
  runCodeChecks,
  {
    hmux = runCodeChecks,
    app = runCodeChecks,
    desktop = runCodeChecks,
    relay = runCodeChecks,
    sharedProtocol = runCodeChecks,
    mobileRust = runCodeChecks,
    windows = desktop,
    sampler = runCodeChecks,
    macosInQueue = false,
    linuxLints = runCodeChecks,
  } = {},
) {
  const plans = {
    RUN_CODE_CHECKS: runCodeChecks,
    RUN_MACOS_TURN: !macosInQueue && (hmux || desktop || sharedProtocol || mobileRust),
    MACOS_IN_QUEUE: macosInQueue,
    RUN_LINUX_LINTS: linuxLints,
    RUN_SHARED_PROTOCOL_CHECKS: sharedProtocol,
    RUN_MOBILE_RUST_CHECKS: mobileRust,
    RUN_WINDOWS_CHECKS: windows,
    RUN_SAMPLER_CHECKS: sampler,
    RUN_HMUX_CHECKS: hmux,
    RUN_APP_CHECKS: app,
    RUN_APP_TESTS: app,
    RUN_DESKTOP_CHECKS: desktop,
    RUN_RELAY_CHECKS: relay,
  };
  return {
    PLAN_RESULT: "success",
    DOCUMENTATION_RESULT: "success",
    GIVE_WAY_RESULT: "skipped",
    ...Object.fromEntries(Object.entries(plans).map(([key, value]) => [key, String(value)])),
    ...Object.fromEntries(
      Object.entries(codeResults).map(([key, plan]) => [key, plans[plan] ? "success" : "skipped"]),
    ),
  };
}

function runRequiredCheck(environment) {
  return spawnSync(
    "bash",
    ["-euo", "pipefail", "-c", workflow.jobs["public-repository"].steps.at(-1).run],
    {
      cwd: repositoryRoot,
      env: { ...withoutLocalGitOverrides(), ...environment },
      encoding: "utf8",
    },
  );
}

describe("public CI main pushes", () => {
  it("gives the planner no actor identity, ref or credentials to exempt a push with", () => {
    const plan = workflow.jobs.plan.steps.find((step) => step.id === "plan");
    expect(Object.keys(plan.env).sort()).toEqual([
      "CI_BASE_SHA", "CI_EVENT_NAME", "CI_HEAD_SHA", "CI_MACOS_REQUEST", "CI_MAINTAINER_BRANCH", "CI_PASSED_IN_PULL_REQUEST",
      "CI_STALE_MAIN_CACHES", "CI_TIER",
    ]);
    // Only a pull request run can have it true, and a pull request's run is evidence for no
    // commit of main: its merge queue entry and main run every check whatever it says (#2866).
    expect(plan.env.CI_MAINTAINER_BRANCH).toBe(
      "${{ github.event.pull_request.head.repo.full_name == github.repository && github.event.pull_request.user.login != 'dependabot[bot]' }}",
    );
    // Only after-merge.yml sets it. It selects what no change waited for.
    expect(plan.env.CI_TIER).toBe("${{ inputs.tier }}");
    // Only a pull request run can have it, and it only adds checks.
    expect(plan.env.CI_MACOS_REQUEST).toBe("${{ steps.macos.outputs.reason }}");
    // Only a push to main can have it, and it only adds jobs that refill main's caches (#1598).
    expect(plan.env.CI_STALE_MAIN_CACHES).toBe("${{ steps.main-caches.outputs.stale }}");
    expect(JSON.stringify(plan)).not.toMatch(/github\.(?:actor|token)|secrets\./);
    expect(JSON.stringify(workflow.jobs.plan)).not.toMatch(/github\.actor|secrets\./);
  });

  it("reads GitHub only in the push base step, on pull requests for the labels, on them and on dispatches to give way, and on pushes to main for main's caches", () => {
    const lookup = workflow.jobs.plan.steps.find((step) => step.id === "push-base");
    expect(lookup.run).toBe("node scripts/public-ci.mjs push-base");
    expect(lookup.env).toEqual({ GH_TOKEN: "${{ github.token }}", CI_HEAD_SHA: "${{ github.sha }}", CI_TIER: "${{ inputs.tier }}" });
    const labels = workflow.jobs.plan.steps.find((step) => step.id === "macos");
    expect(labels.run).toBe("node scripts/public-ci.mjs macos-request");
    expect(labels.if).toBe("github.event_name == 'pull_request'");
    expect(labels.env).toEqual({ GH_TOKEN: "${{ github.token }}", PULL_REQUEST: "${{ github.event.pull_request.number }}" });
    // It reads only main's caches, and can only add the jobs that refill them (#1598).
    const cache = workflow.jobs.plan.steps.find((step) => step.id === "main-caches");
    expect(cache.run).toBe("node scripts/public-ci.mjs main-caches");
    expect(cache.if).toBe("github.event_name == 'push' && github.ref == 'refs/heads/main'");
    expect(cache.env).toEqual({
      GH_TOKEN: "${{ github.token }}",
      CI_HEAD_SHA: "${{ github.sha }}",
      CI_LAST_RUN_SHA: "${{ steps.push-base.outputs.last-run }}",
    });
    // It reads which jobs wait for a machine, and only orders runs (pull-request-turn.test.mjs).
    const giveWay = workflow.jobs.plan.steps.find((step) => step.name === "Give way to merges and releases");
    expect(giveWay.env).toEqual({ GH_TOKEN: "${{ github.token }}" });
    expect(workflow.jobs.plan.permissions).toEqual({ contents: "read", actions: "read", "pull-requests": "read" });
    // In the merge queue it reads whether GitHub still has the entry (#2866).
    const replaced = workflow.jobs.plan.steps.find((step) => step.name === "Stop if GitHub replaced this merge queue entry");
    // And what its pull request's own run passed.
    const passed = workflow.jobs.plan.steps.find((step) => step.id === "passed");
    // The only other steps with the token cancel the run, in jobs that check nothing out:
    // a merge queue run that can't compile, and a run after the merge that gave way (#2866).
    const [cancel] = workflow.jobs["stop-early"].steps;
    const [cancelAfterMerge] = workflow.jobs["give-way"].steps;
    for (const [name, job] of Object.entries(workflow.jobs)) {
      for (const step of job.steps ?? []) {
        if (![lookup, labels, cache, giveWay, replaced, passed, cancel, cancelAfterMerge].includes(step)) expect(JSON.stringify(step), name).not.toContain("github.token");
      }
    }
    expect(lookup["continue-on-error"]).toBeUndefined();
  });

  it("keeps the lookup a step, because a skipped job also skips the jobs below it", () => {
    // Jobs whose condition has no status function wait on every job above them,
    // so a lookup job skipped on pull requests would skip their checks too. It
    // skips only for a closed pull request, whose run checks nothing (#2866).
    expect(workflow.jobs.plan.needs).toBeUndefined();
    expect(workflow.jobs.plan.if).toBe("${{ github.event.action != 'closed' }}");
    const plans = (event_name, action) => evaluateExpression(workflow.jobs.plan.if, { github: { event_name, event: { action } } });
    for (const action of ["opened", "synchronize", "reopened"]) expect(plans("pull_request", action), action).toBe(true);
    for (const [event_name, action] of [["merge_group", "checks_requested"], ["push"], ["workflow_dispatch"], ["schedule"]]) {
      expect(plans(event_name, action), event_name).toBe(true);
    }
    expect(plans("pull_request", "closed")).toBe(false);
  });

  it("looks up the base for every push and dispatch, never for a pull request or a merge queue entry", () => {
    const lookup = workflow.jobs.plan.steps.find((step) => step.id === "push-base");
    const applies = (event_name, ref) => evaluateExpression(lookup.if, { github: { event_name, ref } });
    expect(applies("push", "refs/heads/main")).toBe(true);
    // A successful main dispatch becomes a base, so it checks the range too.
    expect(applies("workflow_dispatch", "refs/heads/main")).toBe(true);
    // Tag and branch dispatches also check from a checked main commit, not HEAD alone.
    expect(applies("workflow_dispatch", "refs/tags/v0.2.74")).toBe(true);
    expect(applies("workflow_dispatch", "refs/heads/dependabot/cargo/serde")).toBe(true);
    expect(applies("pull_request", "refs/pull/49/merge")).toBe(false);
    // A merge queue entry names the commit it was put on top of.
    expect(applies("merge_group", "refs/heads/gh-readonly-queue/main/pr-49-abc")).toBe(false);
  });

  it("plans and checks whitespace from the push base, with no fallback to the pushed range", () => {
    const planBase = workflow.jobs.plan.steps.find((step) => step.id === "plan").env.CI_BASE_SHA;
    const base = (event, outputs) =>
      evaluateExpression(planBase, {
        env: { EVENT_BASE_SHA: evaluateExpression(workflow.env.EVENT_BASE_SHA, { github: { event } }) },
        steps: { "push-base": { outputs } },
      });
    expect(base({ pull_request: { base: { sha: "p".repeat(40) } } }, {})).toBe("p".repeat(40));
    expect(base({ merge_group: { base_sha: "q".repeat(40) } }, {})).toBe("q".repeat(40));
    expect(base({}, { sha: "c".repeat(40), checked: "true" })).toBe("c".repeat(40));
    // An unchecked window fallback, or no lookup, plans every check.
    expect(base({}, { sha: "o".repeat(40), checked: "false" })).toBe("");
    expect(base({}, {})).toBe("");
    expect(workflow.jobs.plan.outputs.push_base).toBe("${{ steps.push-base.outputs.sha }}");
    expect(workflow.jobs.documentation.needs).toBe("plan");
    const whitespace = workflow.jobs.documentation.steps.find((step) => step.env?.BASE_SHA);
    expect(whitespace.env.BASE_SHA).toBe("${{ env.EVENT_BASE_SHA || needs.plan.outputs.push_base }}");
    expect(JSON.stringify(workflow)).not.toContain("github.event.before");
  });

  it("runs the job that refills each of main's caches on a push to main that its copy no longer fits (#1598)", () => {
    const fixture = repositoryFixture();
    fixture.write("src/app.ts");
    const head = fixture.commit();
    // Checked by the merge queue: a push plans nothing, unless one of main's caches is stale.
    const checked = { cwd: fixture.cwd, eventName: "push", base: head, head };
    const refilled = ["runHmuxChecks", "runDesktopChecks", "runSharedProtocolChecks"];
    const afterMerge = (job) => job !== "runSharedProtocolChecks";
    expect(planPublicCi(checked)).toMatchObject({
      ...Object.fromEntries(refilled.map((job) => [job, false])),
      runMacosTurn: false,
      reason: "checked-in-merge-queue",
    });
    for (const job of refilled) {
      expect(planPublicCi({ ...checked, staleMainCacheJobs: [job], afterMerge: afterMerge(job) }), job).toMatchObject({
        ...Object.fromEntries(refilled.map((other) => [other, other === job])),
        runMacosTurn: true,
        macosInQueue: false,
        reason: "main-cache-refill",
      });
    }
    // The Windows compile check's cache refills on Windows alone: no Mac, no
    // macOS turn, no other job.
    expect(planPublicCi({ ...checked, staleMainCacheJobs: ["runWindowsChecks"] })).toMatchObject({
      ...Object.fromEntries(refilled.map((job) => [job, false])),
      runWindowsChecks: true,
      runLinuxLints: false,
      runMacosTurn: false,
      macosInQueue: false,
      reason: "main-cache-refill",
    });
    // The other run on main leaves each of them alone.
    for (const job of refilled) {
      const other = planPublicCi({ ...checked, staleMainCacheJobs: [job], afterMerge: !afterMerge(job) });
      expect(other, job).toMatchObject({
        ...Object.fromEntries(refilled.map((name) => [name, false])),
        runLinuxLints: false,
        runMacosTurn: false,
      });
    }
    // The lints on Linux have a cache of their own.
    expect(planPublicCi({ ...checked, staleMainCacheJobs: ["runLinuxLints"] })).toMatchObject({
      ...Object.fromEntries(refilled.map((name) => [name, false])),
      runLinuxLints: true,
      runMacosTurn: false,
      reason: "main-cache-refill",
    });
    // The app core's refills on Linux, without a Mac.
    expect(planPublicCi({ ...checked, staleMainCacheJobs: ["runAppTests"], afterMerge: true })).toMatchObject({
      runAppTests: true,
      runAppChecks: false,
      runCodeChecks: false,
      runMacosTurn: false,
      reason: "main-cache-refill",
    });
    // An unknown name adds nothing.
    expect(planPublicCi({ ...checked, staleMainCacheJobs: ["runCodeChecks", "nope"] })).toMatchObject({ reason: "checked-in-merge-queue" });
    // Pull requests and merge queue entries never fill main's caches.
    for (const eventName of ["pull_request", "merge_group"]) {
      const event = { ...checked, eventName, base: fixture.base };
      expect(planPublicCi({ ...event, staleMainCacheJobs: refilled }), eventName).toEqual(planPublicCi(event));
    }
  });

  it("looks for main's caches only on a push to main, and plans with what it found", () => {
    const steps = workflow.jobs.plan.steps;
    const look = steps.find((step) => step.id === "main-caches");
    expect(look.if).toBe("github.event_name == 'push' && github.ref == 'refs/heads/main'");
    expect(look.run).toBe("node scripts/public-ci.mjs main-caches");
    expect(look.env.GH_TOKEN).toBe("${{ github.token }}");
    expect(steps.find((step) => step.id === "plan").env.CI_STALE_MAIN_CACHES).toBe("${{ steps.main-caches.outputs.stale }}");
    expect(workflow.jobs.plan.permissions.actions).toBe("read");
  });

  it("plans a push to main from its complete change", () => {
    const fixture = repositoryFixture();
    const push = { cwd: fixture.cwd, eventName: "push" };
    fixture.write("README.md");
    const documentation = fixture.commit();
    expect(planPublicCi({ ...push, base: fixture.base, head: documentation })).toMatchObject({
      runCodeChecks: false,
      reason: "documentation-only",
    });
    fixture.write("src/app.ts");
    const code = fixture.commit();
    expect(planPublicCi({ ...push, base: documentation, head: code })).toMatchObject({
      runCodeChecks: true,
      reason: "code-or-shared-inputs",
    });
  });

  it("never lets the plan skip documentation checks", () => {
    expect(workflow.jobs.documentation.if).toBeUndefined();
  });
});

describe("public CI required result admission", () => {
  const admitted = (name, outputs, { eventName = "push", action, cancelled = false } = {}) =>
    runInNewContext(workflow.jobs[name].if.replace(/^\$\{\{\s*|\s*\}\}$/g, ""), {
      github: { event_name: eventName, event: { action } },
      needs: { plan: { outputs } },
      always: () => true,
      cancelled: () => cancelled,
    });

  it("still runs the required result when the plan fails or its output is missing", () => {
    // A status function opts out of GitHub's implicit success() over needs.
    expect(workflow.jobs["public-repository"].if).toMatch(/\b(?:always|cancelled)\(\)/);
    for (const eventName of ["pull_request", "merge_group", "push", "workflow_dispatch"]) {
      expect(admitted("public-repository", {}, { eventName }), eventName).toBe(true);
      expect(admitted("public-repository", { run_code_checks: "true" }, { eventName }), eventName).toBe(true);
    }
  });

  it("fails a cancelled pull request or merge queue run but leaves a cancelled push or dispatch run cancelled", () => {
    // GitHub counts a skipped required check as passed, so these two must run and fail.
    for (const eventName of ["pull_request", "merge_group"]) {
      expect(admitted("public-repository", {}, { eventName, cancelled: true }), eventName).toBe(true);
    }
    for (const eventName of ["push", "workflow_dispatch"]) {
      expect(admitted("public-repository", {}, { eventName, cancelled: true }), eventName).toBe(false);
    }
  });

  it("reports nothing for a closed pull request, whose run checks nothing (#2866)", () => {
    for (const cancelled of [false, true]) {
      expect(admitted("public-repository", {}, { eventName: "pull_request", action: "closed", cancelled })).toBe(false);
    }
    for (const action of ["opened", "synchronize", "reopened"]) {
      expect(admitted("public-repository", {}, { eventName: "pull_request", action, cancelled: true }), action).toBe(true);
    }
  });
});

describe("a pull request that closes (#2866)", () => {
  // GitHub leaves a pull request's runs going when it merges or closes; they
  // would still take their turn for hosted runners. A run started by the
  // close joins the pull request's concurrency group, which cancels the one still
  // going, and itself runs no job.
  const pullRequestWorkflows = ["public-repository.yml", "windows-desktop.yml", "linux-desktop.yml", "macos-shared-app.yml"].map((file) => [
    file,
    parse(readFileSync(resolve(repositoryRoot, ".github/workflows", file), "utf8")),
  ]);
  const github = (action) => ({
    event_name: "pull_request",
    event: { action, pull_request: { number: 7, user: { login: "contributor" } } },
    repository: "hebbianai/dure",
    ref_name: "7/merge",
    run_id: action === "closed" ? "2" : "1",
    run_attempt: "1",
  });

  it.each(pullRequestWorkflows)("%s starts on a close as well, in the pull request's own group", (file, pullRequestWorkflow) => {
    expect(pullRequestWorkflow.on.pull_request.types).toEqual(["opened", "synchronize", "reopened", "closed"]);
    const { group, "cancel-in-progress": cancels } = pullRequestWorkflow.concurrency;
    // The group is text with expressions in it.
    const groupOf = (action) =>
      group.replace(/\$\{\{(.*?)\}\}/g, (_, source) => String(evaluateExpression(source.trim(), { github: github(action), inputs: {} })));
    expect(groupOf("closed")).toBe(groupOf("synchronize"));
    expect(groupOf("closed")).toMatch(/-7$/);
    expect(evaluateExpression(cancels, { github: github("closed") })).toBe(true);
  });

  it.each(pullRequestWorkflows)("%s runs no job for a close", (file, pullRequestWorkflow) => {
    // Every job either needs another one, which GitHub then skips as well, or
    // has a condition that is false for a close.
    const skipped = new Proxy({}, { get: () => ({ result: "skipped", outputs: new Proxy({}, { get: () => "" }) }) });
    for (const [name, job] of Object.entries(pullRequestWorkflow.jobs)) {
      const statusFunction = /\b(?:always|cancelled|failure|success)\(\)/.test(String(job.if ?? ""));
      if (job.needs && !statusFunction) continue;
      expect(job.if, `${file} ${name}`).toBeDefined();
      for (const cancelled of [false, true]) {
        const context = {
          github: github("closed"),
          inputs: {},
          needs: skipped,
          vars: {},
          always: () => true,
          cancelled: () => cancelled,
          failure: () => false,
          success: () => false,
        };
        expect(evaluateExpression(job.if, context), `${file} ${name}`).toBe(false);
      }
    }
  });
});

describe("public CI concurrency", () => {
  const evaluate = (source, github, inputs = {}) =>
    runInNewContext(String(source).replace(/^\$\{\{\s*|\s*\}\}$/g, ""), { github, inputs });
  // GitHub expressions read the absent pull_request of other events as null.
  const run = (eventName, runId, pullRequest = {}, attempt = "1", inputs = {}) => {
    const github = {
      event_name: eventName,
      ref: pullRequest.number ? `refs/pull/${pullRequest.number}/merge` : "refs/heads/main",
      ref_name: pullRequest.number ? `${pullRequest.number}/merge` : "main",
      run_id: runId,
      run_attempt: attempt,
      event: { pull_request: pullRequest },
    };
    return {
      group: workflow.concurrency.group.replace(/\$\{\{(.*?)\}\}/g, (_, source) =>
        String(evaluate(source.trim(), github, inputs)),
      ),
      cancelInProgress: evaluate(workflow.concurrency["cancel-in-progress"], github, inputs),
    };
  };

  it("never lets a main push or a later dispatch cancel a manual dispatch", () => {
    const dispatch = run("workflow_dispatch", "35325609914");
    expect(dispatch.cancelInProgress).toBe(false);
    expect(run("push", "35326566538").group).not.toBe(dispatch.group);
    expect(run("workflow_dispatch", "35326600000").group).not.toBe(dispatch.group);
  });

  it("lets every merge queue entry finish on its own", () => {
    const entry = run("merge_group", "7");
    expect(entry.cancelInProgress).toBe(false);
    expect(run("merge_group", "8").group).not.toBe(entry.group);
    expect(run("push", "9").group).not.toBe(entry.group);
  });

  it("keeps superseding older runs of the same pull request", () => {
    const pullRequest = run("pull_request", "1", { number: 49 });
    expect(run("pull_request", "2", { number: 49 })).toEqual(pullRequest);
    expect(pullRequest.cancelInProgress).toBe(true);
    expect(run("pull_request", "3", { number: 50 }).group).not.toBe(pullRequest.group);
  });

  it("lets a newer main push replace only the waiting push run, never the running one", () => {
    // GitHub keeps one running and one pending run per group and cancels an
    // older pending run when a newer one arrives.
    const push = run("push", "4");
    expect(push.cancelInProgress).toBe(false);
    expect(run("push", "5")).toEqual(push);
    expect(push.group).not.toBe(run("pull_request", "6", { number: 49 }).group);
  });

  it("keeps a rerun of an older push run out of the shared group, so HEAD's waiting run stays", () => {
    const head = run("push", "5");
    const rerun = run("push", "4", {}, "2");
    expect(rerun.group).not.toBe(head.group);
    expect(rerun.cancelInProgress).toBe(false);
    expect(run("push", "4", {}, "3").group).toBe(rerun.group);
  });

  it("never lets the run after a merge take the place of a push run, or wait for one", () => {
    const after = run("push", "6", {}, "1", { tier: "after-merge" });
    expect(after.group).not.toBe(run("push", "5").group);
    // after-merge.yml puts its runs in one line. A group shared with its caller would end both.
    expect(run("push", "7", {}, "1", { tier: "after-merge" }).group).not.toBe(after.group);
    expect(after.cancelInProgress).toBe(false);
  });
});

describe("the run after the merge", () => {
  const after = parse(readFileSync(resolve(repositoryRoot, ".github/workflows/after-merge.yml"), "utf8"));

  it("runs the public checks' own jobs on main, one run at a time, and the newest of those that wait", () => {
    expect(after.on).toEqual({ push: { branches: ["main"] }, workflow_dispatch: null });
    expect(after.concurrency["cancel-in-progress"]).toBe(false);
    const group = (github) => evaluateExpression(/\$\{\{(.*)\}\}/.exec(after.concurrency.group)[0], { github });
    expect(group({ event_name: "push", run_attempt: "1", ref_name: "main", run_id: "7" })).toBe("main");
    // A rerun of an older run replaces nothing, and no push replaces a dispatch.
    expect(group({ event_name: "push", run_attempt: "2", ref_name: "main", run_id: "7" })).toBe("7");
    expect(group({ event_name: "workflow_dispatch", run_attempt: "1", ref_name: "main", run_id: "8" })).toBe("8");
    const { checks } = after.jobs;
    expect(checks.uses).toBe("./.github/workflows/public-repository.yml");
    expect(checks.with).toEqual({ tier: "after-merge" });
    expect(Object.keys(workflow.on.workflow_call.inputs)).toEqual(Object.keys(checks.with));
    expect(readFileSync(resolve(repositoryRoot, "scripts/public-ci.mjs"), "utf8")).toContain(`const AFTER_MERGE = "${checks.with.tier}";`);
  });

  it("opens an issue when a run on main did not pass, with the changes it covered", () => {
    const { report } = after.jobs;
    const reports = (result, repository = "hebbianai/dure", ref = "refs/heads/main") =>
      evaluateExpression(report.if, { always: () => true, github: { ref, repository }, needs: { checks: { result } } });
    expect(reports("failure")).toBe(true);
    // A run that was cancelled, or whose plan selected nothing, has seen nothing wrong.
    for (const result of ["success", "cancelled", "skipped"]) expect(reports(result), result).toBe(false);
    expect(reports("failure", "somebody/fork")).toBe(false);
    // A dispatch on a branch tries the jobs of that branch.
    expect(reports("failure", "hebbianai/dure", "refs/heads/ci-change")).toBe(false);
    expect(report.uses).toBe("./.github/workflows/report-failed-night.yml");
    // A run whose plan failed names no base, so the issue names no changes. It
    // blames a change only for a test that failed.
    expect(report.with.body).toContain("${{ needs.checks.outputs.base && format(");
    expect(report.with.body).toContain("compare/{2}...{3}).', github.server_url, github.repository, needs.checks.outputs.base, github.sha) || '' }}");
    expect(report.with.body).toContain("If a test failed, the author of the change that broke it fixes or reverts it first.");
    expect(workflow.on.workflow_call.outputs.base.value).toBe("${{ jobs.plan.outputs.push_base }}");
  });
});

describe("public CI main push base", () => {
  const sha = (character) => character.repeat(40);
  const mainRun = (head, overrides = {}) => ({
    head_branch: "main",
    head_sha: head,
    event: "push",
    status: "completed",
    conclusion: "success",
    ...overrides,
  });

  it("counts only successful push and dispatch runs on main as checked", () => {
    const checked = checkedMainCommits({
      workflow_runs: [
        mainRun(sha("a")),
        mainRun(sha("B"), { event: "workflow_dispatch" }),
        mainRun(sha("c"), { conclusion: "failure" }),
        mainRun(sha("d"), { conclusion: "cancelled" }),
        mainRun(sha("e"), { status: "in_progress", conclusion: null }),
        mainRun(sha("f"), { event: "pull_request" }),
        mainRun(sha("2"), { event: "merge_group", head_branch: `gh-readonly-queue/main/pr-49-${sha("a")}` }),
        mainRun(sha("1"), { head_branch: "v0.2.74", event: "workflow_dispatch" }),
        mainRun("not-a-commit"),
      ],
    });
    expect([...checked].sort()).toEqual([sha("a"), sha("b")]);
    expect(() => checkedMainCommits({})).toThrow(/incomplete/);
  });

  // A chain of commits on main, each changing src/app.ts unless a path is given.
  const mainHistory = (count) => {
    const fixture = repositoryFixture();
    const commits = [fixture.base];
    for (let index = 0; index < count; index += 1) {
      fixture.write("src/app.ts", `export const value = ${index + 2};\n`);
      commits.push(fixture.commit());
    }
    return { fixture, commits };
  };
  const pushBase = (fixture, head, checked, options = {}) =>
    findPushBase({ cwd: fixture.cwd, head, checkedCommits: new Set(checked), ...options });

  it("names main's newest checked run, which the merge queue's checks never move", () => {
    const { fixture, commits } = mainHistory(4);
    const lastRun = (head, checked) =>
      lastCheckedMainRun({ cwd: fixture.cwd, head, checkedCommits: new Set(checked) });
    expect(lastRun(commits[4], [commits[1], commits[2], commits[4]])).toBe(commits[2]);
    expect(lastRun(commits[4], [commits[4]])).toBeNull();
    expect(() => lastRun("main", [])).toThrow("full head commit");
  });

  it("starts from the newest earlier checked commit, never from its own", () => {
    const { fixture, commits } = mainHistory(4);
    // commits[2] failed and commits[3]'s run was replaced: neither is checked.
    const [older, green, , , head] = commits;
    expect(pushBase(fixture, head, [older, green])).toEqual({ base: green, checked: true });
    // A rerun of a green head plans from an earlier commit, not from itself.
    expect(pushBase(fixture, head, [older, green, head])).toEqual({ base: green, checked: true });
  });

  it("falls back to the oldest commit searched, unchecked, so every check runs", () => {
    const { fixture, commits } = mainHistory(4);
    expect(pushBase(fixture, commits[4], [])).toEqual({ base: commits[0], checked: false });
    // Beyond the search window a checked commit is not used.
    expect(pushBase(fixture, commits[4], [commits[0]], { depth: 2 })).toEqual({
      base: commits[2],
      checked: false,
    });
    expect(pushBase(fixture, commits[4], [commits[2]], { depth: 2 })).toEqual({
      base: commits[2],
      checked: true,
    });
    // A root commit has nothing before it; the whitespace check then reads HEAD.
    expect(pushBase(fixture, commits[0], [])).toEqual({ base: null, checked: false });
  });

  // What the queue's green runs say: each entry's commit and the commit it was
  // put on top of, as the branch GitHub makes for the entry names it.
  const queueRun = (head, base, overrides = {}) =>
    mainRun(head, { event: "merge_group", head_branch: `gh-readonly-queue/main/pr-49-${base}`, ...overrides });

  it("reads a queue entry and the commit it was put on top of from successful queue runs", () => {
    const entries = checkedQueueEntries({
      workflow_runs: [
        queueRun(sha("A"), sha("b")),
        queueRun(sha("c"), sha("d"), { conclusion: "failure" }),
        queueRun(sha("d"), sha("e"), { conclusion: "cancelled" }),
        queueRun(sha("e"), sha("f"), { status: "in_progress", conclusion: null }),
        queueRun(sha("f"), sha("1"), { event: "push" }),
        queueRun(sha("1"), sha("2"), { head_branch: `gh-readonly-queue/release/pr-49-${sha("2")}` }),
        queueRun(sha("2"), sha("3"), { head_branch: "gh-readonly-queue/main/pr-49-abc" }),
        queueRun("not-a-commit", sha("4")),
      ],
    });
    expect([...entries]).toEqual([[sha("a"), sha("b")]]);
    expect(() => checkedQueueEntries({})).toThrow(/incomplete/);
  });

  it("repeats nothing for a push whose commits the merge queue checked on top of a checked one", () => {
    const { fixture, commits } = mainHistory(3);
    const [green, first, second, head] = commits;
    const queue = new Map([[first, green], [second, first], [head, second]]);
    // Three entries landed in one push.
    expect(pushBase(fixture, head, [green], { queueEntries: queue })).toEqual({ base: head, checked: true });
    expect(planPublicCi({ cwd: fixture.cwd, eventName: "push", base: head, head })).toMatchObject({
      runCodeChecks: false,
      runHmuxChecks: false,
      runMacosTurn: false,
      reason: "checked-in-merge-queue",
    });
    // A dispatch asks for the complete checks, whatever the queue checked.
    expect(planPublicCi({ cwd: fixture.cwd, eventName: "workflow_dispatch", base: head, head })).toMatchObject({
      runCodeChecks: true,
      runHmuxChecks: true,
    });
  });

  it("tells a Beta whether main's checks reached its commit, whatever main's other runs say (#2866)", () => {
    const { fixture, commits } = mainHistory(4);
    const [green, first, direct, third, head] = commits;
    const reach = (checked, queue) =>
      mainChecksReach({ cwd: fixture.cwd, head, checkedCommits: new Set(checked), queueEntries: new Map(queue) });
    // Every commit above main's newest green run came through the queue on top of its parent;
    // main's own runs on them failed or haven't finished.
    const queued = [[first, green], [direct, first], [third, direct], [head, third]];
    expect(reach([green], queued)).toEqual({ reached: true, base: head, checked: true });
    // A commit put on main outside the queue holds it until main's run on it, or above it, succeeds.
    const outside = queued.filter(([commit]) => commit !== direct);
    expect(reach([green], outside)).toEqual({ reached: false, base: first, checked: true });
    expect(reach([green, direct], outside)).toEqual({ reached: true, base: head, checked: true });
    expect(reach([green, head], outside)).toEqual({ reached: true, base: head, checked: true });
    // A queue entry counts only on top of the parent it has on main.
    expect(reach([green], [[first, green], [direct, green], [third, direct], [head, third]]).reached).toBe(false);
    // No green run of main within reach.
    expect(reach([], queued)).toEqual({ reached: false, base: green, checked: false });
  });

  it("checks everything since the last checked commit once one commit skipped the queue", () => {
    const { fixture, commits } = mainHistory(4);
    const [green, entry, direct, after, head] = commits;
    const base = (queueEntries, checked = [green], at = head) =>
      pushBase(fixture, at, checked, { queueEntries: new Map(queueEntries) });
    // The direct push itself: from the entry below it, which the queue checked.
    expect(base([[entry, green]], [green], direct)).toEqual({ base: entry, checked: true });
    // Entries put on top of an unchecked direct push say nothing about it.
    const entries = [[entry, green], [after, direct], [head, after]];
    expect(base(entries)).toEqual({ base: entry, checked: true });
    // Once the direct push's own run succeeded, they do.
    expect(base(entries, [green, direct])).toEqual({ base: head, checked: true });
    // Queue runs alone, with no checked commit below them, prove nothing.
    expect(base(entries, [])).toEqual({ base: green, checked: false });
  });

  it("does not count a queue run that compared with another commit than its parent on main", () => {
    const { fixture, commits } = mainHistory(2);
    const [green, entry, head] = commits;
    // The head's run did not check what lies between its base and its parent.
    for (const other of [sha("9"), green]) {
      const queueEntries = new Map([[entry, green], [head, other]]);
      expect(pushBase(fixture, head, [green], { queueEntries }), other).toEqual({ base: entry, checked: true });
    }
  });

  it("fails closed on a missing head or an unreadable history", () => {
    const { fixture } = mainHistory(1);
    expect(() => pushBase(fixture, "", [])).toThrow(/full head commit/);
    expect(() => pushBase(fixture, "f".repeat(40), [])).toThrow();
  });

  it("ignores a checked commit that is not a first-parent ancestor of head", () => {
    const { fixture, commits } = mainHistory(2);
    // A commit main no longer contains, as after a force-push, never counts.
    fixture.git("switch", "--quiet", "-c", "rewritten", commits[1]);
    fixture.write("src/app.ts", "export const value = 99;\n");
    const rewritten = fixture.commit();
    fixture.git("switch", "--quiet", "main");
    expect(pushBase(fixture, commits[2], [rewritten])).toEqual({ base: commits[0], checked: false });
    // A success on a merged branch's second parent is not main's history either.
    fixture.git(
      "-c", "core.hooksPath=/dev/null", "merge", "--quiet", "--no-ff", "--no-gpg-sign", "rewritten",
      "-X", "theirs", "-m", "merge fixture",
    );
    const merge = fixture.git("rev-parse", "HEAD");
    fixture.write("README.md", "# After the merge\n");
    const head = fixture.commit();
    expect(pushBase(fixture, head, [rewritten])).toEqual({ base: commits[0], checked: false });
    expect(pushBase(fixture, head, [rewritten, merge])).toEqual({ base: merge, checked: true });
  });

  it("lets a successful main dispatch after a replaced push run check that range", () => {
    // R(B) is replaced by R(C); a dispatch at C checks from A, so B's range is
    // checked before the dispatch becomes the next run's base.
    const { fixture, commits } = mainHistory(3);
    const [a, , c, d] = commits;
    expect(pushBase(fixture, c, [a])).toEqual({ base: a, checked: true });
    expect(pushBase(fixture, d, [a, c])).toEqual({ base: c, checked: true });
  });

  it("covers every change since the base, including the replaced run's range", () => {
    const fixture = repositoryFixture();
    fixture.write("README.md");
    const green = fixture.commit();
    fixture.write("hmux/src/lib.rs", "pub fn changed() {}\n");
    fixture.commit();
    fixture.write("README.md", "# Later\n");
    const head = fixture.commit();
    const { base } = pushBase(fixture, head, [green]);
    expect(base).toBe(green);
    expect(planPublicCi({ cwd: fixture.cwd, eventName: "push", base, head })).toMatchObject({
      runCodeChecks: true,
      runHmuxChecks: true,
    });
    // Without a checked commit the push runs every check.
    expect(planPublicCi({ cwd: fixture.cwd, eventName: "push", base: "", head })).toMatchObject({
      runCodeChecks: true,
      runHmuxChecks: true,
      runDesktopChecks: true,
      reason: "missing-comparison",
    });
  });

  it("plans from the net change, so a change reverted within the range selects nothing", () => {
    // The trees of the base and head match for Hmux, so the base's checks still hold.
    const fixture = repositoryFixture();
    fixture.write("README.md");
    const green = fixture.commit();
    fixture.write("hmux/src/lib.rs", "pub fn changed() {}\n");
    fixture.commit();
    fixture.git("rm", "--quiet", "hmux/src/lib.rs");
    fixture.commit();
    fixture.write("README.md", "# Later\n");
    const head = fixture.commit();
    expect(planPublicCi({ cwd: fixture.cwd, eventName: "push", base: green, head })).toMatchObject({
      runCodeChecks: false,
      runHmuxChecks: false,
      reason: "documentation-only",
    });
  });

  describe("push-base command", () => {
    // Queue runs are on the branches GitHub makes for the entries, not on main.
    const route = (event) =>
      "repos/hebbianai/dure/actions/workflows/public-repository.yml/runs" +
      `?event=${event}&status=success&per_page=100${event === "merge_group" ? "" : "&branch=main"}`;
    const runCommand = (fixture, head, ghScript) => {
      const bin = join(fixture.cwd, ".fake-bin");
      mkdirSync(bin);
      writeFileSync(join(bin, "gh"), `#!/bin/sh\nprintf '%s\\n' "$@" >> "${bin}/args"\n${ghScript}\n`, {
        mode: 0o755,
      });
      const output = join(fixture.cwd, ".github-output");
      writeFileSync(output, "");
      const result = spawnSync(process.execPath, [resolve(repositoryRoot, "scripts/public-ci.mjs"), "push-base"], {
        cwd: fixture.cwd,
        env: {
          ...withoutLocalGitOverrides(),
          PATH: `${bin}:${process.env.PATH}`,
          GITHUB_REPOSITORY: "hebbianai/dure",
          GITHUB_OUTPUT: output,
          GH_TOKEN: "fixture-token",
          CI_HEAD_SHA: head,
        },
        encoding: "utf8",
      });
      const args = existsSync(join(bin, "args")) ? readFileSync(join(bin, "args"), "utf8") : "";
      return { result, output: readFileSync(output, "utf8"), args };
    };

    it("writes the checked base found through the push and dispatch runs", () => {
      const { fixture, commits } = mainHistory(3);
      const success = (head, event) => ({ head_branch: "main", head_sha: head, event, status: "completed", conclusion: "success" });
      // The push listing knows only commits[1]; the dispatch listing adds commits[2].
      const listings = {
        push: JSON.stringify({ workflow_runs: [success(commits[1], "push"), success(commits[3], "push")] }),
        workflow_dispatch: JSON.stringify({ workflow_runs: [success(commits[2], "workflow_dispatch")] }),
        merge_group: JSON.stringify({ workflow_runs: [] }),
      };
      const answer = (listings) =>
        Object.entries(listings)
          .map(([event, listing]) => `case "$2" in *event=${event}\\&*) printf '%s' '${listing}' ;; esac`)
          .join("\n");
      const { result, output, args } = runCommand(fixture, commits[3], answer(listings));
      expect(result.status, result.stderr).toBe(0);
      expect(args).toBe(["push", "workflow_dispatch", "merge_group"].map((event) => `api\n${route(event)}\n`).join(""));
      // main's last checked run is the dispatch run of commits[2].
      expect(output).toBe(`sha=${commits[2]}\nchecked=true\nlast-run=${commits[2]}\n`);

      // The queue checked the head on top of that commit, so it is its own base.
      rmSync(join(fixture.cwd, ".fake-bin"), { recursive: true });
      const queued = { ...listings, merge_group: JSON.stringify({ workflow_runs: [queueRun(commits[3], commits[2])] }) };
      const landed = runCommand(fixture, commits[3], answer(queued));
      expect(landed.result.status, landed.result.stderr).toBe(0);
      // The queue's check moves the base, but not main's last checked run.
      expect(landed.output).toBe(`sha=${commits[3]}\nchecked=true\nlast-run=${commits[2]}\n`);
    });

    it("looks once more when GitHub can't be read", () => {
      const { fixture, commits } = mainHistory(2);
      const runs = JSON.stringify({ workflow_runs: [{ head_branch: "main", head_sha: commits[1], event: "push", status: "completed", conclusion: "success" }] });
      const { result, output } = runCommand(
        fixture,
        commits[2],
        `[ -e "${fixture.cwd}/.failed" ] || { touch "${fixture.cwd}/.failed"; echo 'HTTP 502' >&2; exit 1; }\nprintf '%s' '${runs}'`,
      );
      expect(result.status, result.stderr).toBe(0);
      expect(result.stdout).toContain("::warning::Could not read which commits were checked, so looking once more");
      expect(output).toBe(`sha=${commits[1]}\nchecked=true\nlast-run=${commits[1]}\n`);
    });

    it.each([
      ["the runs API fails", "echo 'HTTP 502' >&2\nexit 1"],
      ["the listing is malformed", "printf '{}'"],
    ])("goes on and checks everything when %s twice", (_, answer) => {
      const { fixture, commits } = mainHistory(1);
      const { result, output } = runCommand(fixture, commits[1], answer);
      expect(result.status, result.stderr).toBe(0);
      expect(result.stdout).toContain("so this run counts nothing as checked");
      // An unchecked base plans every check, also for the range below this commit.
      expect(output).toBe(`sha=${commits[0]}\nchecked=false\nlast-run=\n`);
    });
  });
});

describe("public CI workflow wiring", () => {
  it("runs for pull requests, main, main's merge queue and manual dispatches", () => {
    // The queue waits for the required check on its own commit, so without this
    // trigger nothing would ever merge.
    // after-merge.yml calls it for what no change waited for.
    expect(Object.keys(workflow.on).sort()).toEqual(["merge_group", "pull_request", "push", "workflow_call", "workflow_dispatch"]);
  });

  const jobs = Object.entries(workflow.jobs);
  // A job that calls a reusable workflow lists no steps of its own.
  const steps = jobs.flatMap(([, job]) => job.steps ?? []);
  const summary = workflow.jobs["public-repository"];
  const summaryEnvironment = summary.steps.at(-1).env;
  const packageScripts = JSON.parse(readFileSync(resolve(repositoryRoot, "package.json"), "utf8"))
    .scripts;

  // A job's limit on an event: a number, or an expression of the event's name
  // (the plan has time to give way on pull requests and dispatches, #2866).
  const EVENTS = ["pull_request", "merge_group", "push", "workflow_dispatch"];
  const timeoutOf = (job, eventName) =>
    typeof job["timeout-minutes"] === "number"
      ? job["timeout-minutes"]
      : runInNewContext(String(job["timeout-minutes"]).replace(/^\$\{\{\s*|\s*\}\}$/g, ""), {
          github: { event_name: eventName },
        });

  it("pins every action to a full commit and never persists checkout credentials", () => {
    for (const step of steps.filter((step) => step.uses)) {
      expect(step.uses).toMatch(/^[\w.-]+(?:\/[\w.-]+)+@[0-9a-f]{40}$/);
      if (step.uses.startsWith("actions/checkout@")) {
        expect(step.with["persist-credentials"], step.uses).toBe(false);
      }
    }
    for (const [name, job] of jobs.filter(([, job]) => !job.uses)) {
      for (const eventName of EVENTS) expect(timeoutOf(job, eventName), `${name} ${eventName}`).toBeGreaterThan(0);
    }
  });

  it("stops each job it defines within an hour, and a hung macOS check within 45 minutes", () => {
    // The merge queue merges nothing while the entry at its front waits for a
    // job. A hung Hmux test once held it for the old 120-minute limit; green
    // Hmux runs take up to 31 minutes, Desktop runs up to 23 (#1598). The
    // macOS turn is a reusable workflow with its own limits, and queue runs
    // pass it at once.
    for (const [name, job] of jobs.filter(([, job]) => !job.uses)) {
      for (const eventName of EVENTS) expect(timeoutOf(job, eventName), `${name} ${eventName}`).toBeLessThanOrEqual(60);
    }
    expect(workflow.jobs.hmux["timeout-minutes"]).toBeLessThanOrEqual(45);
    expect(workflow.jobs.desktop["timeout-minutes"]).toBeLessThanOrEqual(45);
  });

  it("requires every other job, and its plan output, in the summary result", () => {
    // The job that stops a run only runs once one of the others failed.
    expect([...summary.needs].sort()).toEqual(
      Object.keys(workflow.jobs).filter((name) => !["public-repository", "stop-early"].includes(name)).sort(),
    );
    for (const name of summary.needs) {
      const key = `${name.toUpperCase().replaceAll("-", "_")}_RESULT`;
      expect(summaryEnvironment[key], name).toBe(`\${{ needs.${name}.result }}`);
    }
    for (const plan of new Set(Object.values(codeResults))) {
      const output = plan.toLowerCase();
      expect(workflow.jobs.plan.outputs[output]).toBe(`\${{ steps.plan.outputs.${output} }}`);
      expect(summaryEnvironment[plan]).toBe(`\${{ needs.plan.outputs.${output} }}`);
    }
  });

  it("compares the stores' steps with the commit the plan compared against, as pnpm store:check does (#2774)", () => {
    const job = workflow.jobs["store-steps"];
    expect([job.needs].flat()).toEqual(["plan"]);
    expect(job.if).toBe("${{ needs.plan.outputs.run_code_checks == 'true' }}");
    // The list on that commit is read from Git.
    expect(job.steps.find((step) => step.uses?.startsWith("actions/checkout@")).with["fetch-depth"]).toBe(0);
    const check = job.steps.at(-1);
    expect(check.run).toBe(packageScripts["store:check"]);
    expect(check.env).toEqual({ DURE_STORE_STEPS_BASE: "${{ needs.plan.outputs.comparison_base }}" });
    expect(workflow.jobs.plan.outputs.comparison_base).toBe("${{ steps.plan.outputs.comparison_base }}");
  });

  it.each([
    ["hmux", "run_hmux_checks", "hmux:verify:ci", "hmux -> target"],
    ["hmux-linux", "run_hmux_checks", "hmux:test:workspace", "hmux -> target"],
    ["desktop", "run_desktop_checks", "desktop:verify:ci", "src-tauri\n"],
    ["relay", "run_relay_checks", "relay:verify", "crates/dure-relay -> target"],
  ])("runs the existing %s workspace gate when its plan output selects it", (name, output, gate, workspace) => {
    const job = workflow.jobs[name];
    // Hosted macOS jobs also wait their turn (hosted-macos-turn.test.mjs).
    const macosTurn = job["runs-on"].startsWith("macos-") ? ["macos-turn"] : [];
    expect([job.needs].flat()).toEqual(["plan", ...macosTurn]);
    // Not when a run after the merge stopped waiting for its turn (#2866).
    const stopped = macosTurn.length > 0 ? " && needs.macos-turn.outputs.stop == ''" : "";
    expect(job.if).toBe(`\${{ needs.plan.outputs.${output} == 'true'${stopped} }}`);
    // The desktop job checks its stand-ins and tests the process sampler on
    // macOS after the gate, and the Linux Hmux job's other parts test the crates
    // that link the Ghostty core; the others end with it.
    const gateAt = job.steps.findIndex((step) => step.run === `pnpm ${gate}`);
    expect(job.steps.slice(gateAt + 1).map((step) => step.name)).toEqual(
      { desktop: ["Check that no check ran the stand-in", "Test and lint the process sampler on macOS"], "hmux-linux": ["Test Hmux with the Ghostty core"] }[name] ?? [],
    );
    expect(packageScripts[gate]).toBeTypeOf("string");
    const cache = job.steps.find((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
    expect(cache.with.workspaces).toBe(workspace);
    // The cache derives its key from the toolchain, so it follows the pinned install.
    const toolchain = job.steps.findIndex((step) => step.run === "rustup show active-toolchain");
    expect(toolchain).toBeGreaterThan(-1);
    expect(toolchain).toBeLessThan(job.steps.indexOf(cache));
  });

  it("stops a merge queue run once a job that compiles failed, from a job that runs none of the change's code", () => {
    const job = workflow.jobs["stop-early"];
    expect(job.needs).toEqual(["plan", "frontend-types", "linux-lints", "app-lints", "windows"]);
    // It waits for no test: each of these jobs only compiles, checks types and lints.
    for (const name of job.needs)
      expect(workflow.jobs[name].steps.filter((step) => /\btest:(?!coverage)|:tests?\b(?!.*coverage)|cargo test/.test(step.run ?? "")).map((step) => step.run), name)
        .toEqual(name === "frontend-types" ? ["pnpm design:coverage:test"] : []);
    const runs = (eventName, failed, plan = "success") =>
      runInNewContext(job.if.replace(/^\$\{\{\s*|\s*\}\}$/g, ""), {
        github: { event_name: eventName },
        failure: () => failed,
        needs: { plan: { result: plan } },
      });
    expect(runs("merge_group", true)).toBe(true);
    expect(runs("merge_group", false)).toBe(false);
    // A plan that stopped a replaced entry left no job running.
    expect(runs("merge_group", true, "failure")).toBe(false);
    // An author sees everything that fails, and main's runs are evidence.
    for (const eventName of ["pull_request", "push", "workflow_dispatch"]) expect(runs(eventName, true), eventName).toBe(false);
    // Only this job may write, and it checks nothing out.
    expect(job.permissions).toEqual({ actions: "write" });
    expect(job.steps).toEqual([
      {
        name: "Cancel this run",
        env: { GH_TOKEN: "${{ github.token }}" },
        run: 'gh run cancel "$GITHUB_RUN_ID" --repo "$GITHUB_REPOSITORY"',
      },
    ]);
    // The other writer cancels a run after the merge that gave way (hosted-macos-turn.test.mjs).
    const writers = Object.entries(workflow.jobs).filter(([, other]) => Object.values(other.permissions ?? {}).includes("write"));
    expect(writers.map(([name]) => name)).toEqual(["give-way", "stop-early"]);
  });

  it("stops a merge queue run before it fans out, once GitHub replaced its entry", () => {
    const steps = workflow.jobs.plan.steps;
    // The queue failure comment knows a run it stopped by this name.
    const step = steps.find((candidate) => candidate.name === REPLACED_ENTRY_STEP);
    expect(step.run).toBe("node scripts/public-ci.mjs replaced");
    expect(step.if).toBe("github.event_name == 'merge_group'");
    expect(step.env).toEqual({ GH_TOKEN: "${{ github.token }}", CI_HEAD_SHA: "${{ github.sha }}" });
    expect(step["continue-on-error"]).toBeUndefined();
    // Before the plan's own work: when it fails, every job below is skipped.
    expect(steps.indexOf(step)).toBeLessThan(steps.findIndex((candidate) => candidate.id === "plan"));
    expect(workflow.jobs.plan.permissions).toEqual({ contents: "read", actions: "read", "pull-requests": "read" });
  });

  it("fails only the plan step of a replaced entry, and says why", () => {
    const entry = "a".repeat(40);
    const cwd = mkdtempSync(join(tmpdir(), "dure-public-ci-replaced-"));
    fixtures.push(cwd);
    const command = (answers) => {
      const bin = join(cwd, `bin-${Object.keys(answers).length}-${Math.random().toString(36).slice(2)}`);
      mkdirSync(bin);
      const cases = Object.entries(answers)
        .map(([route, body]) => (body === null ? `  ${route}) echo 'HTTP 502' >&2; exit 1 ;;` : `  ${route}) printf '%s' '${JSON.stringify(body)}' ;;`))
        .join("\n");
      writeFileSync(join(bin, "gh"), `#!/bin/sh\ncase "$2" in\n${cases}\n  *) echo "unexpected $2" >&2; exit 1 ;;\nesac\n`, { mode: 0o755 });
      return spawnSync(process.execPath, [resolve(repositoryRoot, "scripts/public-ci.mjs"), "replaced"], {
        cwd,
        env: { ...withoutLocalGitOverrides(), PATH: `${bin}:${process.env.PATH}`, GITHUB_REPOSITORY: "hebbianai/dure", CI_HEAD_SHA: entry },
        encoding: "utf8",
      });
    };
    const listing = "repos/hebbianai/dure/git/matching-refs/heads/gh-readonly-queue/main/?per_page=100";
    const compare = `repos/hebbianai/dure/compare/${entry}...main`;
    const replaced = command({ [listing]: [], [compare]: { status: "diverged" } });
    expect(replaced.status, replaced.stderr).toBe(1);
    expect(replaced.stdout).toMatch(/^::error::GitHub replaced or removed this merge queue entry/);
    const queued = command({ [listing]: [{ object: { sha: entry } }] });
    expect(queued.status, queued.stderr).toBe(0);
    const unreadable = command({ [listing]: null });
    expect(unreadable.status, unreadable.stderr).toBe(0);
    expect(unreadable.stdout).toMatch(/^Could not tell whether this entry is still in the merge queue/);
  });

  it("tells a replaced entry from one still queued or on main, and lets the run go on when GitHub can't be read", () => {
    const entry = "a".repeat(40);
    const other = "b".repeat(40);
    const verdict = ({ branches, compared }) =>
      replacedEntry({
        repository: "hebbianai/dure",
        entry,
        api: (route) => {
          if (route === "repos/hebbianai/dure/git/matching-refs/heads/gh-readonly-queue/main/?per_page=100") {
            if (branches instanceof Error) throw branches;
            return branches.map((sha) => ({ object: { sha } }));
          }
          if (route === `repos/hebbianai/dure/compare/${entry}...main`) {
            if (compared instanceof Error) throw compared;
            return { status: compared };
          }
          throw new Error(`unexpected route ${route}`);
        },
      });
    expect(verdict({ branches: [other, entry] }).stop).toBe(false);
    expect(verdict({ branches: [other], compared: "diverged" }).stop).toBe(true);
    expect(verdict({ branches: [], compared: "behind" }).stop).toBe(true);
    // An entry that landed has no branch either.
    for (const status of ["ahead", "identical"]) expect(verdict({ branches: [], compared: status }).stop, status).toBe(false);
    const unreadables = [
      { branches: new Error("HTTP 502") },
      { branches: {}, compared: "diverged" },
      { branches: [], compared: new Error("timed out") },
      { branches: [], compared: undefined },
    ];
    for (const unreadable of unreadables) {
      const { stop, reason } = verdict(unreadable);
      expect(stop).toBe(false);
      expect(reason).toMatch(/^Could not tell whether this entry is still in the merge queue, so its checks go on: /);
    }
  });

  it("gives the plan the long jobs that a merge queue entry's pull request passed in its own run", () => {
    const steps = workflow.jobs.plan.steps;
    const step = steps.find((candidate) => candidate.id === "passed");
    expect(step.run).toBe("node scripts/public-ci.mjs pull-request-passes");
    expect(step.if).toBe("github.event_name == 'merge_group'");
    expect(step.env).toEqual({ GH_TOKEN: "${{ github.token }}" });
    const plan = steps.find((candidate) => candidate.id === "plan");
    expect(steps.indexOf(step)).toBeLessThan(steps.indexOf(plan));
    expect(plan.env.CI_PASSED_IN_PULL_REQUEST).toBe("${{ steps.passed.outputs.jobs }}");
    // Each long job's names match its jobs in the workflow, and no other job.
    expect(Object.keys(LONG_JOB_NAMES)).toEqual(Object.keys(LONG_JOBS));
    const namesOf = ({ name = "", strategy: { matrix: { include = [], ...axes } = {} } = {} }) => {
      const lists = Object.entries(axes).filter(([key]) => name.includes(`\${{ matrix.${key} }}`));
      const variants = lists.length > 0 ? lists.flatMap(([key, values]) => values.map((value) => ({ [key]: value }))) : include.length > 0 ? include : [{}];
      return variants.map((variant) => name.replace(/\$\{\{ matrix\.(\w+) \}\}/g, (_, key) => variant[key]));
    };
    const names = Object.values(workflow.jobs).flatMap(namesOf);
    const owners = { runAppTests: ["app-build", "app"], runDesktopChecks: ["desktop"], runHmuxChecks: ["hmux"] };
    for (const [key, pattern] of Object.entries(LONG_JOB_NAMES)) {
      expect(names.filter((name) => pattern.test(name)), key).toEqual(owners[key].flatMap((owner) => namesOf(workflow.jobs[owner])));
    }
  });

  it("trusts a pull request's newest green run on its head from the last hours, and nothing it can't read", () => {
    const head = "c".repeat(40);
    const now = Date.parse("2026-12-21T12:00:00Z");
    const hoursAgo = (hours) => new Date(now - hours * 3_600_000).toISOString();
    const job = (name, conclusion = "success") => ({ name, conclusion });
    const passes = ({ runs = [], jobs = {}, pull = { head: { sha: head } }, branch = `gh-readonly-queue/main/pr-77-${"0".repeat(40)}` }) =>
      pullRequestPasses({
        repository: "hebbianai/dure",
        branch,
        now,
        api: (route) => {
          if (route === "repos/hebbianai/dure/pulls/77") {
            if (pull instanceof Error) throw pull;
            return pull;
          }
          if (route === `repos/hebbianai/dure/actions/workflows/public-repository.yml/runs?event=pull_request&status=success&head_sha=${head}&per_page=20`) {
            return { workflow_runs: runs };
          }
          const id = route.match(/\/actions\/runs\/(\d+)\/jobs\?filter=latest&per_page=100&page=1$/)?.[1];
          if (id && jobs[id]) return { total_count: jobs[id].length, jobs: jobs[id] };
          throw new Error(`unexpected route ${route}`);
        },
      }).jobs;
    const run = (id, hours) => ({ id, head_sha: head, created_at: hoursAgo(hours), html_url: `https://example.invalid/${id}` });
    const green = [job("App core checks (lints)"), job("App core checks (tests)"), job("App core checks (backends)"), job("Desktop checks", "skipped")];
    expect(passes({ runs: [run(1, 30), run(2, 2)], jobs: { 2: green } })).toEqual(["runAppTests"]);
    // The newest run counts, and every part of a long job must have passed in it.
    expect(passes({ runs: [run(2, 2), run(3, 1)], jobs: { 2: green, 3: [job("App core checks (tests)"), job("App core checks (backends)", "failure")] } })).toEqual([]);
    expect(passes({ runs: [run(1, TRUSTED_RUN_HOURS + 1)], jobs: { 1: green } })).toEqual([]);
    expect(passes({ runs: [{ ...run(2, 2), head_sha: "d".repeat(40) }], jobs: { 2: green } })).toEqual([]);
    expect(passes({ runs: [run(2, 2)], jobs: { 2: [job("App core checks (lints)")] } })).toEqual([]);
    expect(passes({ branch: "main", runs: [run(2, 2)], jobs: { 2: green } })).toEqual([]);
    expect(passes({ pull: new Error("HTTP 502"), runs: [run(2, 2)], jobs: { 2: green } })).toEqual([]);
    expect(passes({ runs: [run(2, 2)], jobs: {} })).toEqual([]);
  });

  it("names, for each sensitive area, files of a long part that still exist", () => {
    const tracked = execFileSync("git", ["-C", repositoryRoot, "ls-files", "-z"], {
      env: withoutLocalGitOverrides(),
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    }).split("\0");
    // An entry that no long part's tests cover would protect nothing.
    const ownedByALongPart = (path) => Object.values(LONG_JOBS).some((suite) => suiteOwnsPath(suite, path));
    for (const [area, starts] of Object.entries(SENSITIVE_GROUND)) {
      for (const start of starts) {
        const matching = tracked.filter((path) => new RegExp(`^(?:${start})`).test(path));
        expect(matching.some(ownedByALongPart), `${area}: ${start}`).toBe(true);
      }
    }
    const sensitive = [
      "crates/dure-app/sqlite/src/schema/migration.rs",
      "crates/dure-app/src/agent_runtime_close.rs",
      "crates/dure-app/provider-runtime/src/private_record.rs",
      "crates/dure-app/provider-runtime/src/codex_app_server_protocol.rs",
      "crates/dure-app/provider-runtime/src/provider_sign_in.rs",
      "crates/dure-app/provider-runtime/src/managed_provider_connection.rs",
      "crates/dure-app/team/src/wire.rs",
      "cli/lib/updater-signature.mjs",
      "hmux/crates/hmux-cli/src/key_removal.rs",
      "src-tauri/src/secrets.rs",
    ];
    const elsewhere = [
      "crates/dure-app/control-plane/src/workflow_tests.rs",
      "crates/dure-app/src/schedule.rs",
      "hmux/crates/hmux-host/src/terminal_replay/agent_progress.rs",
      "docs/maintainers/ci.md",
    ];
    for (const path of [...sensitive, ...elsewhere]) expect(tracked, path).toContain(path);
    for (const path of sensitive) expect(onSensitiveGround(path), path).toBe(true);
    for (const path of elsewhere) expect(onSensitiveGround(path), path).toBe(false);
  });

  it("builds the app core's tests once and runs their slices side by side, which together are the whole gate", () => {
    const { "app-build": build, app: run, "app-lints": lints } = workflow.jobs;
    expect([build.needs].flat()).toEqual(["plan"]);
    expect([run.needs].flat()).toEqual(["plan", "app-build"]);
    // A failure in one part must not hide what the others find, nor a set that does not build.
    expect(build.if).toBe("${{ needs.plan.outputs.run_app_tests == 'true' }}");
    expect(run.if).toBe("${{ !cancelled() && needs.plan.outputs.run_app_tests == 'true' }}");
    for (const job of [build, run]) {
      expect(job.strategy["fail-fast"]).toBe(false);
      // The checkout's path is compiled into the programs, and only hosted machines share it.
      expect(job["runs-on"]).toBe("ubuntu-24.04");
    }
    const { set: sets } = build.strategy.matrix;
    expect(sets).toEqual(["workspace", "service", "workflow", "programs"]);
    const slices = Object.groupBy(run.strategy.matrix.include, ({ set }) => set);
    expect(Object.keys(slices)).toEqual(sets);
    // The slices of a set are 1/N to N/N, so that no test is left out.
    for (const [set, entries] of Object.entries(slices)) {
      expect(entries.map(({ slice }) => slice), set).toEqual(entries.map((_, index) => `${index + 1}/${entries.length}`));
    }
    const archive = "app-core-tests.tar.zst";
    const artifact = "app-core-tests-${{ matrix.set }}";
    const named = (job, action) => job.steps.find((step) => step.uses?.startsWith(`actions/${action}@`));
    expect(build.steps.at(-2).run).toBe(`node scripts/app-core-tests.mjs build \${{ matrix.set }} --archive ${archive}`);
    expect(build.steps.at(-1)).toBe(named(build, "upload-artifact"));
    expect(build.steps.at(-1).with).toMatchObject({ name: artifact, path: archive, "if-no-files-found": "error", overwrite: true });
    expect(named(run, "download-artifact").with).toEqual({ name: artifact });
    expect(run.steps.at(-1)).toEqual({
      name: "Test app core",
      run: `node scripts/app-core-tests.mjs run \${{ matrix.set }} \${{ matrix.slice }} --archive ${archive}`,
    });
    expect([lints.needs].flat()).toEqual(["plan"]);
    // A change waits for the lints wherever it touches the app core.
    expect(lints.if).toBe("${{ needs.plan.outputs.run_app_checks == 'true' }}");
    expect(lints.steps.at(-1)).toEqual({ name: "Lint app core", run: "pnpm app:verify:lints" });
    // The whole gate is the lints and every test. Every test, a new one included, is in
    // one set: the first has every package but the control plane.
    expect(packageScripts["app:verify"]).toBe("pnpm app:verify:lints && pnpm app:test");
    const cargoTest = "cargo test --locked --manifest-path crates/dure-app/Cargo.toml";
    // A program that starts or measures a real backend builds it optimized, as
    // `cargo build` does (#3787); only the library tests, which start none, are too large
    // to optimize. Only the control plane needs two library builds.
    const everyTest = `${cargoTest} --workspace`;
    const hubTests = `${cargoTest} -p dure-provider-transcript --features hub`;
    expect(packageScripts["app:test"].split(" && ")).toEqual([
      `${everyTest} --exclude dure-control-plane --lib`,
      "pnpm app:verify:library",
      `${everyTest} --profile dev --bins --test '*'`,
      `${everyTest} --profile dev --doc`,
      hubTests,
    ]);
    // It links no control plane, whose size limit is what the members are optimized for,
    // and unoptimized they compile in a third of the time.
    const unoptimized = "--config profile.dev.opt-level=0";
    expect(packageScripts["app:verify:workspace"]).toBe(
      `${everyTest} --exclude dure-control-plane ${unoptimized} && ${hubTests} ${unoptimized}`,
    );
    // The next two sets cover the control plane library, the last its programs and docs.
    const plane = `${cargoTest} -p dure-control-plane`;
    expect(packageScripts["app:verify:library"]).toBe("node scripts/app-core-tests.mjs library");
    for (const part of ["service", "workflow"]) {
      expect(testCommands(packageScripts, part)).toEqual([`${plane} --lib --features test-${part}`.split(" ").slice(1)]);
    }
    expect(packageScripts["app:verify:programs"]).toBe(`${plane} --profile dev --bins --test '*' && ${plane} --profile dev --doc`);
    // A program without Cargo's test harness lists no test, so no slice would run it,
    // and Cargo builds no new file of a package that names its tests itself.
    const manifests = execFileSync("git", ["-C", repositoryRoot, "ls-files", "crates/dure-app/Cargo.toml", "crates/dure-app/**/Cargo.toml"], {
      env: withoutLocalGitOverrides(),
      encoding: "utf8",
    }).trim().split("\n");
    expect(manifests.length).toBeGreaterThan(10);
    for (const path of manifests) expect(readFileSync(resolve(repositoryRoot, path), "utf8"), path).not.toMatch(/^\s*(?:harness|autotests)\s*=\s*false/m);
    const cache = build.steps.find((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
    // The sets share the control plane's copy.
    expect(cache.with).toEqual({
      workspaces: "crates/dure-app\n",
      "shared-key": "app-core",
      "save-if": "${{ github.ref == 'refs/heads/main' && matrix.set == 'service' }}",
    });
    const toolchain = build.steps.findIndex((step) => step.run === "rustup show active-toolchain");
    expect(toolchain).toBeGreaterThan(-1);
    expect(toolchain).toBeLessThan(build.steps.indexOf(cache));
  });

  const planOutput = (key) => key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);
  const partlyMacos = [
    ["shared-protocol", "runSharedProtocolChecks", ["ubuntu-24.04", "windows-2025", "macos-15"]],
    ["mobile-rust", "runMobileRustChecks", ["ubuntu-24.04", "macos-15"]],
  ];

  it.each(partlyMacos)("runs %s when the plan selects it, and its macOS part only with a hosted macOS turn", (name, key, systems) => {
    const job = workflow.jobs[name];
    // It runs without a turn when its macOS part is left to the merge queue, but
    // never past a turn that failed, or in a cancelled run.
    const runs = (selected, planned, result, cancelled = false, stop = "") =>
      evaluateExpression(job.if, {
        cancelled: () => cancelled,
        needs: {
          plan: { outputs: { [planOutput(key)]: selected, run_macos_turn: planned } },
          "macos-turn": { result, outputs: { stop } },
        },
      });
    expect(runs("true", "true", "success")).toBe(true);
    // Not after a run after the merge stopped waiting for its turn (#2866).
    for (const stop of ["failed", "gave-way"]) expect(runs("true", "true", "success", false, stop), stop).toBe(false);
    expect(runs("true", "false", "skipped")).toBe(true);
    for (const result of ["failure", "cancelled", "skipped"]) expect(runs("true", "true", result), result).toBe(false);
    expect(runs("true", "false", "skipped", true)).toBe(false);
    expect(runs("false", "true", "success")).toBe(false);
    expect(runs("", "", "skipped")).toBe(false);
    const { os, exclude } = job.strategy.matrix;
    const excluded = (planned) =>
      exclude.map((entry) => evaluateExpression(entry.os, { needs: { plan: { outputs: { run_macos_turn: planned } } } }));
    expect(hostedRunner(job, job.strategy.matrix.os[0])).toBe(job.strategy.matrix.os[0]);
    expect(os).toEqual(systems);
    expect(excluded("false")).toEqual(["macos-15"]);
    expect(excluded("true")).toEqual(["none"]);
  });

  it("runs the hosted macOS turn only when the plan selects it, for the jobs the plan counts for it", () => {
    expect(workflow.jobs["macos-turn"].if).toBe("${{ needs.plan.outputs.run_macos_turn == 'true' }}");
    // Every job that needs the turn is one the plan counts for it. Otherwise its
    // skipped turn would skip it too, and the required result would fail.
    // give-way reads only the turn's `stop`, and checks nothing.
    const needTurn = Object.entries(workflow.jobs)
      .filter(([name, job]) => !["public-repository", "give-way"].includes(name) && [job.needs].flat().includes("macos-turn"))
      .map(([, job]) => job.if.match(/outputs\.(\w+) == 'true'/)[1]);
    expect(needTurn.sort()).toEqual(HOSTED_MACOS_JOBS.map(planOutput).sort());
    // The others run on macOS alone, so a pull request can leave them out whole.
    for (const [name, job] of Object.entries(workflow.jobs)) {
      if (["public-repository", "give-way"].includes(name) || ![job.needs].flat().includes("macos-turn")) continue;
      const key = HOSTED_MACOS_JOBS.find((selected) => job.if.includes(`outputs.${planOutput(selected)} ==`));
      expect(/^macos-/.test(job["runs-on"]), name).toBe(!PARTLY_MACOS_JOBS.includes(key));
    }
    expect(partlyMacos.map(([, key]) => key)).toEqual(PARTLY_MACOS_JOBS);
  });

  it("checks the phone crate on Linux with its local gate's commands and Android compile check, and links its library for iOS on macOS", () => {
    const job = workflow.jobs["mobile-rust"];
    const on = (system) => job.steps.filter((step) => step.if === undefined || evaluateExpression(step.if, { runner: { os: system, environment: "github-hosted" } }));
    const commands = (system) => on(system).map((step) => step.run).filter(Boolean);
    // The local gate wraps the same commands in the build storage admission a
    // shared computer needs, which a hosted runner doesn't.
    expect(packageScripts["verify:push:mobile-rust"]).toBe(
      "node scripts/run-with-build-storage.mjs mobile -- corepack pnpm verify:push:mobile-rust:implementation",
    );
    expect(commands("Linux")).toEqual([
      "rustup show active-toolchain",
      "bash scripts/fetch-pinned-node.sh",
      "node scripts/ci-prepare-pnpm.mjs",
      // The libraries the desktop's lints build against, from one script.
      workflow.jobs["linux-lints"].steps.find((step) => step.run?.includes("ci-install-tauri-libraries")).run,
      "pnpm verify:push:mobile-rust:implementation",
      "pnpm mobile-rust:android",
    ]);
    expect(commands("macOS")).toEqual([
      "rustup show active-toolchain",
      "bash scripts/fetch-pinned-node.sh",
      "node scripts/ci-prepare-pnpm.mjs",
      "pnpm mobile-rust:ios",
    ]);
    // `cargo build`, not `cargo check`: only the link finds a function that
    // nothing in the library defines (#4211).
    expect(packageScripts["mobile-rust:ios"]).toBe(
      "cargo build --locked --lib --manifest-path mobile/src-tauri/Cargo.toml --target aarch64-apple-ios",
    );
    expect(packageScripts["mobile-rust:android"]).toBe(
      "node scripts/mobile-rust-android.mjs",
    );
    // rustup installs the Android and iOS standard libraries with the pinned toolchain.
    const { toolchain } = parseToml(readFileSync(resolve(repositoryRoot, "rust-toolchain.toml"), "utf8"));
    expect(toolchain.targets).toContain("aarch64-apple-ios");
    expect(toolchain.targets).toContain("aarch64-linux-android");
    const cache = job.steps.find((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
    expect(cache.if).toBe("runner.environment == 'github-hosted'");
    for (const step of job.steps.filter((step) => step.if && step !== cache)) expect(["runner.os == 'Linux'", "runner.os == 'macOS'", "runner.os == 'Linux' && runner.environment == 'github-hosted'"]).toContain(step.if);
    // The pairing tests build the Hmux CLI into the crate's own target, which is
    // the one folder the cache keeps.
    expect(cache.with.workspaces.trim().split("\n")).toEqual(["mobile/src-tauri"]);
    const gate = job.steps.find((step) => step.run === "pnpm verify:push:mobile-rust:implementation");
    expect(gate.env).toEqual({ CARGO_TARGET_DIR: "${{ github.workspace }}/mobile/src-tauri/target" });
    expect(cache.with["shared-key"]).toBe("mobile-rust-${{ matrix.os }}");
    expect(cache.with["save-if"]).toBe("${{ github.ref == 'refs/heads/main' }}");
  });

  it("compiles the desktop app on Windows, standing in for the sidecars tauri-build copies", () => {
    const job = workflow.jobs.windows;
    expect([job.needs].flat()).toEqual(["plan"]);
    expect(job.if).toBe("${{ needs.plan.outputs.run_windows_checks == 'true' }}");
    expect(job.strategy.matrix).toEqual({ os: ["windows-2025"], part: ["app", "private"] });
    expect(hostedRunner(job, job.strategy.matrix.os[0])).toBe(job.strategy.matrix.os[0]);
    // PowerShell, a Windows job's default. Only the download of Node runs in
    // Git Bash.
    expect(job.defaults).toBeUndefined();
    expect(job.steps.filter((step) => step.shell).map((step) => step.run)).toEqual(["bash scripts/fetch-pinned-node.sh"]);
    // Each part runs its own command, and the other's never.
    const partOf = (run) => job.steps.find((step) => step.run === run).if;
    expect(partOf("pnpm app:windows:check")).toBe("matrix.part == 'app'");
    // It makes local accounts and a drive, so never on a machine that stays.
    expect(partOf("pnpm private:windows")).toBe("matrix.part == 'private' && runner.environment == 'github-hosted'");
    // The program the installer builds; the nightly build runs the app's tests.
    expect(packageScripts["app:windows:check"]).toBe(
      "cargo check --locked --manifest-path src-tauri/Cargo.toml -p dure --bins",
    );
    const cache = job.steps.find((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
    expect(cache.with.workspaces.trim().split("\n")).toEqual(["src-tauri"]);
    expect(cache.with["shared-key"]).toBe("windows-check-${{ matrix.os }}");
    expect(cache.with["save-if"]).toBe("${{ github.ref == 'refs/heads/main' }}");
    // Every sidecar and resource tauri.windows.conf.json names gets a stand-in.
    const { bundle: windowsBundle } = JSON.parse(
      readFileSync(resolve(repositoryRoot, "src-tauri/tauri.windows.conf.json"), "utf8"),
    );
    const standIn = job.steps.find((step) => step.name === "Stand in for the sidecars").run;
    const programs = /foreach \(\$program in (.+)\)/.exec(standIn)[1].split(",").map((name) => name.trim().replaceAll('"', ""));
    expect(windowsBundle.externalBin.map((binary) => posix.basename(binary)).sort()).toEqual(programs.sort());
    for (const binary of windowsBundle.externalBin) {
      expect(standIn).toContain(`"src-tauri/${posix.dirname(binary)}/$program-x86_64-pc-windows-msvc.exe"`);
    }
    // Its resources need none: the build script makes the folders, and a single
    // file is in the repository.
    const buildScript = readFileSync(resolve(repositoryRoot, "src-tauri/build.rs"), "utf8");
    for (const source of Object.keys(windowsBundle.resources)) {
      if (source.endsWith("/")) expect(buildScript).toContain(`create_dir_all("${source.slice(0, -1)}")`);
      else expect(existsSync(resolve(repositoryRoot, "src-tauri", source)), source).toBe(true);
    }
  });

  it("checks the process sampler on Linux and Windows with its gate's commands, and tests it on macOS in the desktop checks", () => {
    const job = workflow.jobs.sampler;
    expect([job.needs].flat()).toEqual(["plan"]);
    expect(job.if).toBe("${{ needs.plan.outputs.run_sampler_checks == 'true' }}");
    expect(job.strategy.matrix.os).toEqual(["ubuntu-24.04", "windows-2025"]);
    for (const os of job.strategy.matrix.os) expect(hostedRunner(job, os)).toBe(os);
    expect(job.steps.map((step) => step.run).filter(Boolean)).toEqual([
      "rustup show active-toolchain",
      "bash scripts/fetch-pinned-node.sh",
      "node scripts/ci-prepare-pnpm.mjs",
      "pnpm sampler:verify",
    ]);
    // The gate a contributor runs: formatting, tests, then lints.
    expect(packageScripts["verify:push:sampler"]).toBe("pnpm sampler:verify");
    expect(packageScripts["sampler:verify"]).toBe("pnpm sampler:fmt && pnpm sampler:test && pnpm sampler:clippy");
    // It keeps no Rust cache, so no push to main has to refill one.
    expect(job.steps.some((step) => step.uses?.startsWith("Swatinem/rust-cache@"))).toBe(false);
    // It takes no Mac. Its macOS tests are a step of the desktop checks, which
    // the plan selects for every change that selects the sampler.
    expect(HOSTED_MACOS_JOBS).not.toContain("runSamplerChecks");
    expect(RUST_JOB_SCOPES.runDesktopChecks).toEqual(expect.arrayContaining(RUST_JOB_SCOPES.runSamplerChecks));
    const desktop = workflow.jobs.desktop;
    expect(desktop["runs-on"]).toBe("macos-15");
    const macos = desktop.steps.filter((step) => step.run === "pnpm sampler:test && pnpm sampler:clippy");
    expect(macos).toHaveLength(1);
    for (const [selected, runs] of [["true", true], ["false", false], ["", false]]) {
      const context = { needs: { plan: { outputs: { run_sampler_checks: selected } } } };
      expect(evaluateExpression(macos[0].if, context), selected).toBe(runs);
    }
    expect(workflow.jobs.plan.outputs.run_sampler_checks).toBe("${{ steps.plan.outputs.run_sampler_checks }}");
  });

  const LINUX_LINTS = "sh scripts/ci-rust-linux-lints.sh";
  const { bundle } = JSON.parse(readFileSync(resolve(repositoryRoot, "src-tauri/tauri.conf.json"), "utf8"));
  const STAND_INS = [
    "dist/index.html",
    ...["x86_64-unknown-linux-gnu", "aarch64-apple-darwin"].flatMap((target) =>
      bundle.externalBin.map((binary) => `src-tauri/${binary}-${target}`),
    ),
    ...bundle.macOS.frameworks.map((framework) => `src-tauri/${framework}`),
  ];

  // Runs the Linux lint script in a fixture whose cargo and rustc only record
  // what they were asked, and whose cargo checks the stand-ins are in place.
  function runLinuxLints({ targets = ["x86_64-pc-windows-msvc", "aarch64-apple-ios", "aarch64-apple-darwin"], existing = {}, failOn = "" } = {}) {
    const { cwd } = repositoryFixture();
    const bin = join(cwd, ".stub-bin");
    const log = join(cwd, "commands.log");
    mkdirSync(bin);
    for (const target of targets) mkdirSync(join(cwd, "libdir", target), { recursive: true });
    mkdirSync(join(cwd, "src-tauri"));
    writeFileSync(
      join(cwd, "src-tauri/tauri.conf.json"),
      readFileSync(resolve(repositoryRoot, "src-tauri/tauri.conf.json")),
    );
    for (const [path, content] of Object.entries(existing)) {
      mkdirSync(dirname(join(cwd, path)), { recursive: true });
      writeFileSync(join(cwd, path), content);
    }
    writeFileSync(
      join(bin, "rustc"),
      `#!/bin/sh\ncase "$1" in\n-vV) echo "host: x86_64-unknown-linux-gnu" ;;\n--print) echo "${join(cwd, "libdir")}/$4" ;;\nesac\n`,
      { mode: 0o755 },
    );
    const standInChecks = STAND_INS.map((path) => `[ -e ${path} ] || echo "missing ${path}" >>"${log}"`).join("\n");
    writeFileSync(
      join(bin, "cargo"),
      `#!/bin/sh\necho "cargo $*" >>"${log}"\n[ -z "\${HMUX_GHOSTTY_VT_PROOF_PREFIX+set}" ] || echo "proof given to cargo $*" >>"${log}"\n${standInChecks}\n${failOn ? `case "$*" in *"${failOn}"*) exit 3 ;; esac\n` : ""}`,
      { mode: 0o755 },
    );
    const run = spawnSync("sh", [resolve(repositoryRoot, "scripts/ci-rust-linux-lints.sh")], {
      cwd,
      encoding: "utf8",
      // A proof for one target, as the macOS job exports, is never given to a lint.
      env: { ...process.env, HMUX_GHOSTTY_VT_PROOF_PREFIX: join(cwd, "proof"), PATH: `${bin}${posix.delimiter}${process.env.PATH}` },
    });
    const commands = existsSync(log) ? readFileSync(log, "utf8").split("\n").filter(Boolean) : [];
    // Whatever the script made for itself is gone again.
    expect(existsSync(join(cwd, "src-tauri/target/macos-lint-tools"))).toBe(false);
    return { cwd, run, commands };
  }

  it("lints on Linux what the Hmux and desktop checks build, without a step that needs a Mac", () => {
    const job = workflow.jobs["linux-lints"];
    expect(hostedRunner(job)).toBe("ubuntu-24.04");
    expect([job.needs].flat()).toEqual(["plan"]);
    const commands = job.steps.map((step) => step.run ?? "").join("\n");
    expect(commands).not.toMatch(/ghostty|pnpm/);
    // The job and a contributor's checkout run one script.
    expect(job.steps.map((step) => step.run).filter((run) => run?.includes("cargo") || run === LINUX_LINTS)).toEqual([
      LINUX_LINTS,
    ]);
    expect(packageScripts["verify:push:rust-linux"]).toBe(LINUX_LINTS);
    expect(LINUX_LINTED_JOBS).toEqual(["runHmuxChecks", "runDesktopChecks"]);
    // The commands of the Hmux and desktop gates, and the phone's build of
    // hmux-client (#3449). On a Mac the test runner only adds its Ghostty proof
    // to one, and another drops the proof again.
    const gate = ["hmux:fmt", "hmux:clippy", "hmux:windows", "desktop:windows", "hmux:mobile"]
      .flatMap((name) => packageScripts[name].split(" && "))
      .map((command) => command.replace(/^(?:node scripts\/run-hmux-tests\.mjs --|env -u HMUX_GHOSTTY_VT_PROOF_PREFIX) /, ""));
    // The core that ships is linted for Linux and for Windows, the Windows one
    // without the Mac's proof that the macOS job exports.
    expect(gate.filter((command) => command.startsWith("cargo clippy ") && / (--workspace|-p hmux-runtime) /.test(command))).toEqual([
      "cargo clippy --locked --manifest-path hmux/Cargo.toml --workspace --all-targets -- -D warnings",
      "cargo clippy --locked --manifest-path hmux/Cargo.toml -p hmux-runtime --target x86_64-pc-windows-msvc -- -D warnings",
    ]);
    expect(packageScripts["hmux:windows"]).toMatch(/^env -u HMUX_GHOSTTY_VT_PROOF_PREFIX cargo clippy .*--target x86_64-pc-windows-msvc /);
    expect(packageScripts["verify:push:desktop"]).toContain("pnpm desktop:windows");
    const desktop = packageScripts["verify:push:desktop"].split(" && ").find((command) => command.startsWith("cargo clippy"));
    const { run, commands: ran } = runLinuxLints();
    expect(run.status, run.stderr).toBe(0);
    // The lint that a Mac runs, for the target that the job adds: the Mac job
    // compiles only the unit tests, so nothing else compiles the rest of the app.
    const macos = desktop.replace(" -- ", " --target aarch64-apple-darwin -- ");
    expect(desktop).toContain("--all-targets --package dure ");
    expect(ran).toEqual([...gate, desktop, macos]);
    const steps = job.steps.map((step) => step.run);
    expect(steps.indexOf("rustup target add aarch64-apple-darwin")).toBeGreaterThan(-1);
    expect(steps.indexOf("rustup target add aarch64-apple-darwin")).toBeLessThan(steps.indexOf(LINUX_LINTS));
    const cache = job.steps.find((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
    expect(cache.with.workspaces.trim().split("\n")).toEqual(["hmux", "src-tauri"]);
    expect(cache.with["save-if"]).toBe("${{ github.ref == 'refs/heads/main' }}");
  });

  it("lints hmux-client as the phone builds it in the Linux lints, which every job of its scope selects (#3449)", () => {
    // The suite `pnpm gate:scope` lists for the scope is this one lint: without
    // the features of a computer, for iOS, tests and examples included.
    expect(packageScripts[PUSH_GATE_SCRIPTS["hmux-mobile-compat"]]).toBe("pnpm hmux:mobile");
    const lint = packageScripts["hmux:mobile"];
    expect(lint).toBe(
      "cargo clippy --locked --manifest-path hmux/Cargo.toml -p hmux-client --no-default-features --target aarch64-apple-ios --all-targets -- -D warnings",
    );
    const { run, commands } = runLinuxLints();
    expect(run.status, run.stderr).toBe(0);
    expect(commands.filter((line) => line.includes("--target aarch64-apple-ios"))).toEqual([lint]);
    // A failure of it fails the job.
    const failed = runLinuxLints({ failOn: "--target aarch64-apple-ios" });
    expect(failed.run.status).toBe(3);
    expect(failed.commands.at(-1)).toBe(lint);

    // Every job that the scope selects has its code linted on Linux, so a change
    // of the scope always starts this job, and no job is added for it.
    const selected = Object.keys(RUST_JOB_SCOPES).filter((job) => RUST_JOB_SCOPES[job].includes("hmux-mobile-compat"));
    expect(selected).toEqual(["runHmuxChecks"]);
    for (const job of selected) expect(LINUX_LINTED_JOBS).toContain(job);
    const lintJobs = Object.entries(workflow.jobs).filter(([, { steps = [] }]) => steps.some((step) => step.run === LINUX_LINTS));
    expect(lintJobs.map(([name]) => name)).toEqual(["linux-lints"]);
    expect(lintJobs[0][1].if).toBe("${{ needs.plan.outputs.run_linux_lints == 'true' }}");
    // It runs on Linux for a pull request, and no other job runs the lint.
    expect(evaluateExpression(lintJobs[0][1]["runs-on"], {
      vars: { QUEUE_RUNNERS: "self" },
      github: { repository: "hebbianai/dure", event_name: "pull_request" },
    })).toBe("ubuntu-24.04");
    for (const [name, { steps = [] }] of Object.entries(workflow.jobs)) {
      expect(steps.filter((step) => /hmux:mobile|hmux:verify(?![:\w])|-p hmux-client --no-default-features/.test(step.run ?? "")), name).toEqual([]);
    }
  });

  it("stands in for what tauri-build looks for, and leaves the checkout as it found it", () => {
    const { cwd, run, commands } = runLinuxLints({ existing: { "dist/index.html": "<main>built</main>\n" } });
    expect(run.status, run.stderr).toBe(0);
    expect(commands.filter((line) => line.startsWith("missing "))).toEqual([]);
    for (const path of STAND_INS.slice(1)) expect(existsSync(join(cwd, path)), path).toBe(false);
    expect(readFileSync(join(cwd, "dist/index.html"), "utf8")).toBe("<main>built</main>\n");

    // A failed lint stops the script with cargo's status and still removes them.
    const failed = runLinuxLints({ failOn: "--workspace" });
    expect(failed.run.status).toBe(3);
    expect(failed.commands.at(-1)).toContain("--workspace");
    for (const path of STAND_INS) expect(existsSync(join(failed.cwd, path)), path).toBe(false);
  });

  it("skips the Windows lints with a note only where the Windows target is missing", () => {
    const { run, commands } = runLinuxLints({ targets: ["aarch64-apple-ios", "aarch64-apple-darwin"] });
    expect(run.status, run.stderr).toBe(0);
    expect(commands.filter((line) => line.includes("--target x86_64-pc-windows-msvc"))).toEqual([]);
    expect(commands.at(-1)).toContain("--package dure");
    expect(run.stdout).toContain(
      "Skipped the Windows lints: the x86_64-pc-windows-msvc target is not installed (rustup target add x86_64-pc-windows-msvc).",
    );
    // rustup installs every target the toolchain file lists, so CI never skips them.
    const { toolchain } = parseToml(readFileSync(resolve(repositoryRoot, "rust-toolchain.toml"), "utf8"));
    expect(toolchain.targets).toContain("x86_64-pc-windows-msvc");
  });

  it("skips the iOS lint with a note only where the iOS target is missing", () => {
    const { run, commands } = runLinuxLints({ targets: ["x86_64-pc-windows-msvc", "aarch64-apple-darwin"] });
    expect(run.status, run.stderr).toBe(0);
    expect(commands.filter((line) => line.includes("--target aarch64-apple-ios"))).toEqual([]);
    expect(commands.filter((line) => line.includes("--target x86_64-pc-windows-msvc"))).toHaveLength(2);
    expect(commands.at(-1)).toContain("--target aarch64-apple-darwin");
    expect(run.stdout).toContain(
      "Skipped the iOS lint: the aarch64-apple-ios target is not installed (rustup target add aarch64-apple-ios).",
    );
    for (const targets of [undefined, ["aarch64-apple-ios"]]) {
      expect(runLinuxLints({ targets }).run.stdout).not.toContain("Skipped the iOS lint");
    }
    // rustup installs every target the toolchain file lists, so CI never skips
    // it, and the job adds no target for it.
    const { toolchain } = parseToml(readFileSync(resolve(repositoryRoot, "rust-toolchain.toml"), "utf8"));
    expect(toolchain.targets).toContain("aarch64-apple-ios");
    const added = workflow.jobs["linux-lints"].steps.map((step) => step.run ?? "").filter((run) => run.includes("rustup target add"));
    expect(added).toEqual(["rustup target add aarch64-apple-darwin"]);
  });

  it("skips the macOS lint with a note only where the macOS target is missing", () => {
    const { run, commands } = runLinuxLints({ targets: ["x86_64-pc-windows-msvc", "aarch64-apple-ios"] });
    expect(run.status, run.stderr).toBe(0);
    expect(commands.filter((line) => line.includes("--target aarch64-apple-darwin"))).toEqual([]);
    expect(commands.at(-1)).toContain("--package dure");
    expect(run.stdout).toContain(
      "Skipped the macOS lint: the aarch64-apple-darwin target is not installed (rustup target add aarch64-apple-darwin).",
    );
  });

  it("checks the desktop app in CI with the local gate's commands that need its Mac, and names where the others run", () => {
    const local = packageScripts["verify:push:desktop"].split(" && ");
    // CI builds these tests without debug info. On the 3-core macOS runner that
    // took the dure crate's unit-test build from 251 s to 147 s (#1598), before
    // the local build stopped at line tables of the app's own crate. Panic
    // messages keep their file and line; only backtraces lose line numbers
    // (docs/maintainers/ci.md says how to get them back). The presence crate's
    // tests run here because the app's build compiles it anyway.
    const desktopTests =
      "cargo test --locked --manifest-path src-tauri/Cargo.toml --all-targets --package dure --package tauri-runtime --package dure-presence";
    // CI builds only the unit tests. For the program and the examples Cargo
    // compiles the whole app a second time, and none of them has a test of its
    // own. The local gate, which also runs every night, builds and links them.
    const unitTests = desktopTests.replace("--all-targets", "--lib");
    // cargo test builds every unit with the test profile.
    const withoutDebugInfo = "--config profile.test.debug=false";
    const vitest = "pnpm vitest run scripts/linux-desktop-contract.test.mjs src/lib/workspace/window/windows.test.ts";
    const backendClient = "cargo test --locked --manifest-path crates/dure-app/backend-client/Cargo.toml";
    const lints = "cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets --package dure --package tauri-runtime -- -D warnings";
    // Each command the desktop job leaves out, and why that loses no check.
    const elsewhere = {
      // The script checks run every scripts/ test file in their two projects, the
      // frontend checks every src/ one.
      [vitest]: () => {
        const scripts = workflow.jobs["scripts-vitest"];
        expect(scripts.strategy.matrix.project).toEqual(["scripts", "scripts-slow"]);
        expect(scripts.steps.some((step) => step.run?.includes("vitest run --project ${{ matrix.project }}"))).toBe(true);
        expect(packageScripts["test:src"]).toBe("vitest run --project src");
      },
      // No desktop test runs the Hmux programs; stand-ins take their files.
      "pnpm hmux:runtime:stage:dev": () => {},
      // The app core job tests the backend client with the rest of its workspace.
      [backendClient]: () => {
        expect(parseToml(readFileSync(resolve(repositoryRoot, "crates/dure-app/Cargo.toml"), "utf8")).workspace.members).toContain("backend-client");
      },
      // The Linux lints run both (their own test compares the commands).
      [lints]: () => expect(workflow.jobs["linux-lints"].steps.at(-1).run).toBe("sh scripts/ci-rust-linux-lints.sh"),
      "pnpm desktop:windows": () => expect(workflow.jobs["linux-lints"].steps.at(-1).run).toBe("sh scripts/ci-rust-linux-lints.sh"),
    };
    expect(local).toEqual(expect.arrayContaining([desktopTests, ...Object.keys(elsewhere)]));
    for (const check of Object.values(elsewhere)) check();
    const [stage, ...tests] = local
      .filter((command) => !Object.hasOwn(elsewhere, command))
      .map((command) => (command === desktopTests ? `${unitTests} ${withoutDebugInfo}` : command));
    expect(stage).toBe("node scripts/stage-mobile-runtime.mjs");
    // The job builds the tests, staging first, in a step of its own, so the
    // step that runs them builds nothing and a hung test fails at its short
    // limit, not at the job's. Staging again would rerun tauri-build.
    expect(packageScripts["desktop:verify:ci:compile"].split(" && ")).toEqual([
      stage,
      ...tests.map((command) => command.replace(/^cargo test /, "cargo test --no-run ")),
    ]);
    expect(packageScripts["desktop:verify:ci"].split(" && ")).toEqual(tests);
    const { desktop } = workflow.jobs;
    const run = desktop.steps.findIndex((step) => step.run === "pnpm desktop:verify:ci");
    expect(desktop.steps[run - 1].run).toBe("pnpm desktop:verify:ci:compile");
    expect(desktop.steps[run - 1]["timeout-minutes"]).toBeUndefined();
    expect(desktop.steps[run]["timeout-minutes"]).toBeLessThanOrEqual(desktop["timeout-minutes"] / 3);
  });

  it("stands in for both Hmux programs in the desktop job, and fails once a check ran one", () => {
    const { steps } = workflow.jobs.desktop;
    const standIn = steps.findIndex((step) => step.id === "stand-in");
    const build = steps.findIndex((step) => step.run === "pnpm desktop:verify:ci:compile");
    const gate = steps.findIndex((step) => step.run === "pnpm desktop:verify:ci");
    const check = steps.findIndex((step) => step.name === "Check that no check ran the stand-in");
    expect([standIn, build, check]).toEqual([gate - 2, gate - 1, gate + 1]);
    // It also runs after a failed check, which a stand-in run may explain, but
    // not when the stand-in step itself did not finish.
    for (const [cancelled, outcome, runs] of [
      [false, "success", true],
      [true, "success", false],
      [false, "failure", false],
      [false, "skipped", false],
    ]) {
      const context = { cancelled: () => cancelled, steps: { "stand-in": { outcome } } };
      expect(evaluateExpression(steps[check].if, context), `${cancelled} ${outcome}`).toBe(runs);
    }
    const cwd = repositoryFixture().cwd;
    const runnerTemp = join(cwd, "runner-temp");
    const githubEnv = join(cwd, "github-env");
    mkdirSync(runnerTemp);
    writeFileSync(githubEnv, "");
    // The steps only ask Rust for the machine's name, so the test needs no Rust.
    const triple = "x86_64-unknown-linux-gnu";
    const programs = join(cwd, "programs");
    mkdirSync(programs);
    writeFileSync(join(programs, "rustc"), `#!/bin/sh\necho "host: ${triple}"\n`, { mode: 0o755 });
    const environment = {
      ...process.env,
      PATH: `${programs}:${process.env.PATH}`,
      RUNNER_TEMP: runnerTemp,
      GITHUB_ENV: githubEnv,
    };
    // How GitHub runs a step: `bash -e`, or `bash -eo pipefail` with `shell: bash`.
    const run = (step, env = environment) =>
      spawnSync("bash", [step.shell === "bash" ? "-eo" : "-e", ...(step.shell === "bash" ? ["pipefail"] : []), "-c", step.run], {
        cwd,
        encoding: "utf8",
        env,
      });
    expect(steps[check].shell).toBe("bash");
    const stood = run(steps[standIn]);
    expect(stood.status, stood.stderr).toBe(0);
    const runs = readFileSync(githubEnv, "utf8").match(/^HMUX_STAND_IN_RUNS=(.+)$/m)[1];
    const checked = { ...environment, HMUX_STAND_IN_RUNS: runs };
    expect(run(steps[check], checked).status).toBe(0);
    // Every program tauri-build copies into the app.
    const { bundle } = JSON.parse(readFileSync(resolve(repositoryRoot, "src-tauri/tauri.conf.json"), "utf8"));
    expect(bundle.externalBin.toSorted()).toEqual(["binaries/hmux", "binaries/hmux-runtime"]);
    expect(spawnSync(join(cwd, `src-tauri/binaries/hmux-runtime-${triple}`)).status).toBe(97);
    let failed = run(steps[check], checked);
    expect(failed.status).toBe(1);
    expect(failed.stdout).toContain("ran the stand-in for hmux-runtime.");
    expect(spawnSync(join(cwd, `src-tauri/binaries/hmux-${triple}`)).status).toBe(97);
    failed = run(steps[check], checked);
    expect(failed.status).toBe(1);
    expect(failed.stdout).toContain("ran the stand-in for hmux hmux-runtime.");
    expect(run(steps[check], { ...environment, HMUX_STAND_IN_RUNS: join(cwd, "missing") }).status).not.toBe(0);
  });

  it("says on the pull request's page where its macOS checks run, and how a fork asks for them", () => {
    const job = workflow.jobs["macos-in-queue"];
    expect(job.name).toBe("macOS checks run in the merge queue");
    expect(job.if).toBe("${{ needs.plan.outputs.macos_in_queue == 'true' }}");
    expect(hostedRunner(job)).toBe("ubuntu-24.04");
    expect(job.steps[0].with).toMatchObject({ "persist-credentials": false, "sparse-checkout": "scripts" });
    const say = job.steps.at(-1);
    // A branch of another repository is a fork's.
    expect(say.env.CI_FROM_FORK).toBe("${{ github.event.pull_request.head.repo.full_name != github.repository }}");
    const summary = (fromFork) => {
      const stepSummary = join(repositoryFixture().cwd, "summary.md");
      const run = spawnSync("bash", ["-euo", "pipefail", "-c", say.run], {
        cwd: repositoryRoot,
        env: { ...process.env, GITHUB_STEP_SUMMARY: stepSummary, CI_FROM_FORK: fromFork },
        encoding: "utf8",
      });
      expect(run.status, run.stderr).toBe(0);
      return readFileSync(stepSummary, "utf8");
    };
    const branch = summary("false");
    expect(branch).toContain("run in the merge queue, on the commit it puts on main");
    expect(branch).toContain(`set the label \`${MACOS_LABEL}\`, then push again or re-run all jobs`);
    expect(branch).toContain("`gh workflow run public-repository.yml --ref <branch>`");
    const fork = summary("true");
    expect(fork).toContain("ask a maintainer in a comment");
    expect(fork).toContain(`\`${MACOS_LABEL}\`, then re-run all jobs of this run`);
    expect(fork).not.toContain("gh workflow run");
  });

  it.each([
    ["hmux", "macos-15", "aarch64-apple-darwin"],
    ["hmux-linux", "ubuntu-24.04", "x86_64-unknown-linux-musl"],
  ])("prepares the pinned Ghostty proof for %s on %s, for its own target", (name, runner, target) => {
    const job = workflow.jobs[name];
    expect(hostedRunner(job)).toBe(runner);
    const proof = job.steps.findIndex((step) => step.run?.includes("ensure-ghostty-vt-proof.mjs"));
    const { run, env } = job.steps[proof];
    expect(run.replace('"$TARGET"', env.TARGET === "${{ matrix.target }}" ? target : "$TARGET")).toContain(`--target ${target}`);
    expect(run).toContain("HMUX_GHOSTTY_VT_PROOF_PREFIX=");
    expect(proof).toBeLessThan(job.steps.length - 1);
  });

  it("tests the crates that link the Ghostty core on Linux as static programs of the target its proof is for", () => {
    const job = workflow.jobs["hmux-linux"];
    // The parts that name a target link the core; the other needs no proof.
    expect(job.strategy.matrix.include).toEqual([
      { part: "workspace" },
      { part: "ghostty:managed", target: "x86_64-unknown-linux-musl" },
      { part: "ghostty:rest", target: "x86_64-unknown-linux-musl" },
    ]);
    // Together the ghostty parts run what `hmux:test:ghostty` runs.
    expect(packageScripts["hmux:test:ghostty"]).toBe("pnpm hmux:test:ghostty:managed && pnpm hmux:test:ghostty:rest");
    const ghostty = job.steps.find((step) => step.name === "Test Hmux with the Ghostty core");
    expect(ghostty.if).toBe("matrix.target");
    expect(ghostty.env).toEqual({ CARGO_BUILD_TARGET: "${{ matrix.target }}", PART: "${{ matrix.part }}" });
    // The wrapper gives cargo the C compiler the proof carries for that target.
    expect(ghostty.run).toBe('sh scripts/with-hmux-build-environment.sh "$CARGO_BUILD_TARGET" -- pnpm "hmux:test:$PART"');
    const plain = job.steps.find((step) => step.name === "Test Hmux");
    expect(plain.if).toBe("${{ !matrix.target }}");
    // Each step that prepares the proof runs only for a part that names a target.
    const proofSteps = job.steps.filter((step) => /ghostty/i.test(`${step.name} ${step.id ?? ""}`) || step.id === "main-cache-keys");
    expect(proofSteps.length).toBeGreaterThan(4);
    for (const step of proofSteps)
      expect(evaluateExpression(step.if, { matrix: { part: "workspace" }, github: { ref: "refs/heads/main" }, steps: {} }), step.name).toBeFalsy();
    // The two ghostty parts build the same dependencies and share one Rust cache.
    const cache = job.steps.find((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
    expect(cache.with.key).toBe("${{ matrix.target || 'host' }}");
    expect(cache.with["save-if"]).toBe("${{ github.ref == 'refs/heads/main' && matrix.part != 'ghostty:rest' }}");
    const proofCaches = job.steps.filter((step) => /^actions\/cache(\/restore|\/save)?@/.test(step.uses ?? ""));
    expect(proofCaches.length).toBe(3);
    const runs = (step, environment, part) =>
      evaluateExpression(step.if.replaceAll("cache-hit", "cacheHit"), {
        github: { ref: "refs/heads/main" },
        matrix: { part, target: "x86_64-unknown-linux-musl" },
        runner: { environment },
        steps: { "ghostty-proof": { outputs: { cacheHit: "" } } },
      });
    // A hosted runner restores the proof, or its inputs on a miss, in each part.
    const save = proofCaches.find((step) => step.uses.startsWith("actions/cache/save@"));
    for (const step of proofCaches.filter((step) => step !== save))
      for (const part of ["ghostty:managed", "ghostty:rest"]) expect(runs(step, "github-hosted", part), step.name).toBe(true);
    const keys = job.steps.find((step) => step.id === "main-cache-keys");
    expect(runs(keys, "github-hosted", "ghostty:rest")).toBe(true);
    expect(runs(keys, "self-hosted", "ghostty:rest")).toBe(false);
    // One part keeps the proof on main.
    expect(runs(save, "github-hosted", "ghostty:managed")).toBe(true);
    expect(runs(save, "github-hosted", "ghostty:rest")).toBe(false);
    // A queue runner's runner.temp differs from a hosted one's, so GitHub would
    // never match these caches there, and it is emptied after each job. The proof
    // stays in the script's default root there, and no cache step runs.
    for (const step of proofCaches) expect(runs(step, "self-hosted", "ghostty:managed"), step.name).toBe(false);
    const prepare = job.steps.find((step) => step.run?.includes("ensure-ghostty-vt-proof.mjs"));
    const root = (environment) =>
      evaluateExpression(prepare.env.DURE_GHOSTTY_VT_CACHE_ROOT, { format, runner: { environment, temp: "/runner/temp" } });
    expect(root("github-hosted")).toBe("/runner/temp/dure-ghostty-vt");
    expect(root("self-hosted")).toBe("");
  });

  it.each(["hmux", "hmux-linux"])("restores the pinned Ghostty build inputs for %s from the Actions cache before preparing the proof", (name) => {
    // The inputs are hash-checked by ensure-ghostty-vt-proof.mjs on every run, so
    // a cached copy saves an anonymous release download without trusting the cache.
    const job = workflow.jobs[name];
    const proof = job.steps.findIndex((step) => step.run?.includes("ensure-ghostty-vt-proof.mjs"));
    const cache = job.steps.findIndex((step) => step.uses?.startsWith("actions/cache@"));
    expect(cache).toBeGreaterThan(-1);
    expect(cache).toBeLessThan(proof);
    const proofRoot = hostedProofRoot(job.steps[proof].env.DURE_GHOSTTY_VT_CACHE_ROOT);
    expect(job.steps[cache].with.path).toBe(`${proofRoot}/inputs/v2`);
    expect(job.steps[cache].with.key).toContain("hmux-ghostty-vt-provenance-v2");
  });

  it.each([
    ["hmux", "aarch64-apple-darwin", {}],
    ["hmux-linux", "${{ matrix.target }}", { part: "ghostty:managed", target: "x86_64-unknown-linux-musl" }],
  ])("takes the finished Ghostty proof for %s from main's cache, and keeps one only on main", (name, target, matrix) => {
    const { steps } = workflow.jobs[name];
    const at = (match) => steps.findIndex((step) => match.test(step.uses ?? step.run ?? ""));
    const [restore, inputs, build, save] = [/cache\/restore@/, /^actions\/cache@/, /ensure-ghostty-vt-proof/, /cache\/save@/].map(at);
    expect(restore).toBeGreaterThan(-1);
    expect([restore, inputs, build, save]).toEqual([restore, inputs, build, save].toSorted((left, right) => left - right));
    const root = hostedProofRoot(steps[build].env.DURE_GHOSTTY_VT_CACHE_ROOT);
    // What the script looks through, and the same for both steps: GitHub finds a
    // cache only under the paths it was saved with.
    expect(steps[restore].with.path.trim().split("\n")).toEqual([`${root}/artifacts`, `${root}/targets`]);
    expect(steps[save].with.path).toBe(steps[restore].with.path);
    expect(steps[save].with.key).toBe(`\${{ steps.${steps[restore].id}.outputs.cache-primary-key }}`);
    // The pin, the recipe and the builder decide what it contains: the key ends
    // in the hash main-caches.mjs computes from them, named before the restore.
    expect(steps[restore].with.key).toBe(
      `hmux-ghostty-vt-proof-${target}-\${{ runner.os }}-\${{ runner.arch }}-\${{ steps.main-cache-keys.outputs.ghostty-proof }}`,
    );
    const keys = steps.findIndex((step) => step.id === "main-cache-keys");
    expect(steps[keys].run).toBe("node scripts/public-ci.mjs cache-keys");
    expect(keys).toBeGreaterThan(-1);
    expect(keys).toBeLessThan(restore);
    expect(steps[restore].with["restore-keys"]).toBeUndefined();
    const runs = (step, ref, hit) =>
      evaluateExpression(step.if.replaceAll("cache-hit", "cacheHit"), {
        github: { ref },
        matrix,
        runner: { environment: "github-hosted" },
        steps: { "ghostty-proof": { outputs: { cacheHit: hit } } },
      });
    expect(runs(steps[save], "refs/heads/main", "")).toBe(true);
    expect(runs(steps[save], "refs/heads/main", "true")).toBe(false);
    expect(runs(steps[save], "refs/heads/gh-readonly-queue/main/pr-7-abc", "")).toBe(false);
    expect(runs(steps[save], "refs/pull/7/merge", "")).toBe(false);
    expect(runs(steps[inputs], "refs/heads/main", "true")).toBe(false);
    expect(runs(steps[inputs], "refs/heads/main", "")).toBe(true);
  });

  it("builds the desktop app's tests without the Ghostty core, which only the Hmux checks prepare", () => {
    const ghostty = (job) => job.steps.filter((step) => /ghostty/i.test(`${step.name ?? ""} ${step.run ?? ""} ${JSON.stringify(step.with ?? {})}`));
    expect(ghostty(workflow.jobs.hmux).length).toBeGreaterThan(0);
    expect(ghostty(workflow.jobs.desktop)).toEqual([]);
    expect(ghostty(workflow.jobs["hmux-linux"]).length).toBeGreaterThan(0);
  });
});

describe("the pinned pnpm in CI", () => {
  const directory = resolve(repositoryRoot, ".github/workflows");
  const jobs = readdirSync(directory)
    .filter((file) => file.endsWith(".yml"))
    .flatMap((file) =>
      Object.entries(parse(readFileSync(resolve(directory, file), "utf8")).jobs ?? {}).map(
        ([name, job]) => ({ job, label: `${file} ${name}` }),
      ),
    );
  const runs = (job) => (job.steps ?? []).map((step) => step.run ?? "");
  // The script test user prepares pnpm in its own home.
  const ownPnpm = (run) =>
    run
      .split("\n")
      .filter((line) => !line.includes("ci-script-test-user.sh"))
      .some((line) => /(?:^|\s)pnpm\s/.test(line));

  it("is downloaded with retries before the first step of a job that runs it", () => {
    const users = jobs.filter(({ job }) => runs(job).some(ownPnpm));
    expect(users.map(({ label }) => label)).toEqual(
      expect.arrayContaining(["public-repository.yml frontend", "release.yml linux-sign"]),
    );
    for (const { job, label } of users) {
      const prepared = runs(job).findIndex((run) => run.includes("ci-prepare-pnpm.mjs"));
      expect(prepared, label).toBeGreaterThan(-1);
      expect(prepared, label).toBeLessThanOrEqual(runs(job).findIndex(ownPnpm));
    }
    expect(
      readFileSync(resolve(repositoryRoot, "scripts/ci-script-test-user.sh"), "utf8"),
    ).toMatch(/node scripts\/ci-prepare-pnpm\.mjs\n\s+pnpm install/);
  });

  it("does not need the script in a commit that a release or a maintainer names", () => {
    for (const { job, label } of jobs) {
      const prepare = runs(job).find((run) => run.includes("ci-prepare-pnpm.mjs"));
      const checkout = job.steps?.find(
        (step) => step.uses?.startsWith("actions/checkout@") && !step.with?.path,
      );
      if (!prepare) continue;
      if (job.defaults?.run?.["working-directory"] === "source") {
        expect(prepare, label).toContain("node ../scripts/ci-prepare-pnpm.mjs");
      } else if (![undefined, "${{ github.sha }}"].includes(checkout.with?.ref)) {
        expect(prepare, label).toContain("ci-prepare-pnpm.mjs || corepack enable");
      }
    }
  });
});

describe("Dependabot Cargo lockfile refresh", () => {
  const refresh = parse(
    readFileSync(
      resolve(repositoryRoot, ".github/workflows/dependabot-cargo-lockfiles.yml"),
      "utf8",
    ),
  );
  const job = refresh.jobs.refresh;
  const script = job.steps.map((step) => step.run ?? "").join("\n");

  it("writes only for Dependabot's own pushes to its cargo branches", () => {
    expect(refresh.on.pull_request.branches).toEqual(["main"]);
    expect(refresh.permissions).toEqual({ contents: "read" });
    expect(job.if).toContain("github.actor == 'dependabot[bot]'");
    expect(job.if).toContain("startsWith(github.head_ref, 'dependabot/cargo/')");
    expect(job.permissions).toEqual({ contents: "write", actions: "write" });
    expect(job["timeout-minutes"]).toBeGreaterThan(0);
  });

  it("re-resolves every tracked lockfile without building and reruns the required checks", () => {
    for (const step of job.steps.filter((step) => step.uses)) {
      expect(step.uses).toMatch(/^[\w.-]+(?:\/[\w.-]+)+@[0-9a-f]{40}$/);
      if (step.uses.startsWith("actions/checkout@")) {
        expect(step.with["persist-credentials"], step.uses).toBe(false);
      }
    }
    expect(script).toContain("git ls-files -z -- '*Cargo.lock'");
    expect(script).toContain("cargo update --workspace");
    expect(script).not.toMatch(/cargo (build|check|clippy|run|test)\b/);
    // A push made with the workflow token starts no pull request workflow.
    expect(script).toContain("gh workflow run public-repository.yml");
    expect(Object.keys(workflow.on)).toContain("workflow_dispatch");
  });
});

describe("public CI required result", () => {
  it("accepts a successful documentation-only plan with intentionally skipped code jobs", () => {
    const result = runRequiredCheck(results(false));
    expect(result.status, result.stderr).toBe(0);
  });

  it("accepts all successful code suites", () => {
    const result = runRequiredCheck(results(true));
    expect(result.status, result.stderr).toBe(0);
  });

  it.each([true, false])(
    "rejects failed or missing planning/documentation with code plan %s",
    (runCodeChecks) => {
      for (const key of ["PLAN_RESULT", "DOCUMENTATION_RESULT"]) {
        for (const status of ["failure", "cancelled", "skipped", ""]) {
          expect(
            runRequiredCheck({ ...results(runCodeChecks), [key]: status }).status,
            `${key}: ${status}`,
          ).toBe(1);
        }
      }
    },
  );

  it("never accepts a run after the merge that gave way, whatever its other results (#2866)", () => {
    for (const status of ["success", "failure", "cancelled", ""]) {
      expect(runRequiredCheck({ ...results(true), GIVE_WAY_RESULT: status }).status, status).toBe(1);
    }
  });

  it.each(Object.keys(codeResults))("never accepts a failed, cancelled or missing %s", (key) => {
    for (const runCodeChecks of [true, false]) {
      for (const status of ["failure", "cancelled", ""]) {
        expect(
          runRequiredCheck({ ...results(runCodeChecks), [key]: status }).status,
          `${key}: ${status}`,
        ).toBe(1);
      }
    }
  });

  it.each(Object.keys(codeResults))("rejects unexpectedly skipped %s in a code change", (key) => {
    const selected = results(true, { macosInQueue: codeResults[key] === "MACOS_IN_QUEUE" });
    expect(selected[key]).toBe("success");
    expect(runRequiredCheck({ ...selected, [key]: "skipped" }).status).toBe(1);
  });

  it("does not treat a missing or malformed plan output as a documentation-only change", () => {
    for (const plan of new Set(Object.values(codeResults))) {
      for (const value of ["", "False", "0", "null", "true\nfalse"]) {
        expect(runRequiredCheck({ ...results(false), [plan]: value }).status, plan).toBe(1);
      }
    }
  });

  it("accepts a pull request that leaves its macOS checks to the merge queue, and nothing less", () => {
    // The Windows compile check and the sampler checks take no Mac, so they
    // stay on the pull request.
    const left = { hmux: false, desktop: false, windows: true, sampler: true, macosInQueue: true };
    expect(runRequiredCheck(results(true, left)).status).toBe(0);
    expect(runRequiredCheck({ ...results(true, left), SHARED_PROTOCOL_RESULT: "skipped" }).status).toBe(1);
    expect(runRequiredCheck({ ...results(true, left), MOBILE_RUST_RESULT: "skipped" }).status).toBe(1);
    expect(runRequiredCheck({ ...results(true, left), WINDOWS_RESULT: "skipped" }).status).toBe(1);
    expect(runRequiredCheck({ ...results(true, left), SAMPLER_RESULT: "skipped" }).status).toBe(1);
    expect(runRequiredCheck({ ...results(true, left), MACOS_IN_QUEUE_RESULT: "failure" }).status).toBe(1);
  });

  it("holds each Rust workspace job to its own plan output", () => {
    const none = {
      hmux: false,
      app: false,
      desktop: false,
      relay: false,
      sharedProtocol: false,
      mobileRust: false,
      windows: false,
      sampler: false,
    };
    for (const selected of [null, ...Object.keys(none)]) {
      const plan = selected ? { ...none, [selected]: true } : none;
      const environment = results(true, plan);
      const result = runRequiredCheck(environment);
      expect(result.status, `${JSON.stringify(plan)}: ${result.stderr}`).toBe(0);
      for (const key of [
        "HMUX_RESULT",
        "HMUX_LINUX_RESULT",
        "APP_LINTS_RESULT",
        "APP_BUILD_RESULT",
        "APP_RESULT",
        "DESKTOP_RESULT",
        "RELAY_RESULT",
        "SHARED_PROTOCOL_RESULT",
        "MOBILE_RUST_RESULT",
        "WINDOWS_RESULT",
        "SAMPLER_RESULT",
        "MACOS_TURN_RESULT",
        "LINUX_LINTS_RESULT",
      ]) {
        const swapped = environment[key] === "success" ? "skipped" : "success";
        expect(runRequiredCheck({ ...environment, [key]: swapped }).status, key).toBe(1);
      }
    }
  });
});

describe("public CI frontend checks", () => {
  const { scripts } = JSON.parse(readFileSync(resolve(repositoryRoot, "package.json"), "utf8"));
  const checks = (name) =>
    scripts[name].split("&&").map((step) => step.trim().replace(/^(?:corepack )?pnpm /, ""));

  it("runs every frontend push-gate check and the design coverage gate locally", () => {
    expect(scripts["verify:frontend"]).toContain("pnpm verify:frontend:implementation");
    expect(checks("verify:frontend:implementation")).toEqual(
      expect.arrayContaining([
        ...checks("verify:push:frontend:implementation"),
        "design:coverage:check",
        "design:coverage:test",
      ]),
    );
  });

  it("checks god-file growth against the plan's comparison base with that base's history", () => {
    const job = workflow.jobs["frontend-types"];
    const architecture = job.steps.find((step) => step.run === "pnpm architecture:check");
    expect(workflow.jobs.plan.outputs.comparison_base).toBe("${{ steps.plan.outputs.comparison_base }}");
    expect(architecture.env).toEqual({
      DURE_ARCHITECTURE_BASE_SHA: "${{ needs.plan.outputs.comparison_base }}",
    });
    const checkout = job.steps.find((step) => step.uses?.startsWith("actions/checkout@"));
    // The test shards need no history.
    expect(checkout.with["fetch-depth"]).toBe(0);
    const shards = workflow.jobs.frontend.steps.find((step) => step.uses?.startsWith("actions/checkout@"));
    expect(shards.with["fetch-depth"]).toBeUndefined();
  });

  it("runs the same checks as verify:frontend in the types job and the shards, sharding only source tests", () => {
    const job = workflow.jobs.frontend;
    const types = workflow.jobs["frontend-types"];
    expect([types.needs, types.if]).toEqual([job.needs, job.if]);
    const shards = job.strategy.matrix.shard;
    expect(shards).toEqual(shards.map((_, index) => index + 1));
    const gatesOf = ({ steps }) =>
      steps.filter((step) => step.run?.startsWith("pnpm ") && step.run !== "pnpm install --frozen-lockfile");
    const gates = gatesOf(job);
    const staticGates = gatesOf(types);
    expect(staticGates.map((step) => step.if).filter(Boolean)).toEqual([]);
    const sourceTests = `pnpm test:src --shard=\${{ matrix.shard }}/${shards.length}`;
    for (const step of gates) {
      // Every shard runs its slice of the source tests; shard 1 runs the rest.
      expect(step.if, step.run).toBe(step.run === sourceTests ? undefined : "matrix.shard == 1");
    }
    expect(
      [...staticGates, ...gates].map((step) => (step.run === sourceTests ? "test:src" : step.run.replace(/^pnpm /, ""))).toSorted(),
    ).toEqual(checks("verify:frontend:implementation").toSorted());
  });
});

describe("public CI change planning", () => {
  it("plans a merge queue entry from its own change on top of the entries ahead of it", () => {
    const fixture = repositoryFixture();
    fixture.write("hmux/crates/hmux-host/src/lib.rs");
    const ahead = fixture.commit();
    fixture.write("README.md");
    const documentation = fixture.commit();
    fixture.write("crates/dure-relay/src/lib.rs");
    const relay = fixture.commit();
    const entry = (base, head) => {
      fixture.git("checkout", "--quiet", "--detach", head);
      return planPublicCi({ cwd: fixture.cwd, eventName: "merge_group", base, head });
    };
    expect(entry(fixture.base, ahead)).toMatchObject({ runHmuxChecks: true, runRelayChecks: false });
    expect(entry(ahead, documentation)).toMatchObject({ runCodeChecks: false, comparisonBase: ahead });
    expect(entry(documentation, relay)).toMatchObject({ runHmuxChecks: false, runRelayChecks: true });
    // Without the entry's base every check runs.
    expect(entry("", relay)).toMatchObject({ runHmuxChecks: true, reason: "missing-comparison" });
  });

  it("leaves out of a merge queue entry the long jobs its pull request passed, unless the change is on the sensitive ground", () => {
    const fixture = repositoryFixture();
    fixture.write("crates/dure-app/control-plane/src/workflow_tests.rs");
    const plain = fixture.commit();
    fixture.write("crates/dure-app/sqlite/src/schema/migration.rs");
    const sensitive = fixture.commit();
    fixture.write("crates/dure-app/control-plane/src/workflow_tests.rs", "again\n");
    fixture.write("hmux/crates/hmux-host/src/session_host.rs");
    const elsewhere = fixture.commit();
    const plan = (base, head, eventName, passedInPullRequest) => {
      fixture.git("checkout", "--quiet", "--detach", head);
      return planPublicCi({ cwd: fixture.cwd, eventName, base, head, passedInPullRequest });
    };
    expect(plan(fixture.base, plain, "merge_group", [])).toMatchObject({ runAppTests: true });
    expect(plan(fixture.base, plain, "merge_group", ["runAppTests"])).toMatchObject({ runAppTests: false, runAppChecks: true });
    expect(plan(plain, sensitive, "merge_group", ["runAppTests"])).toMatchObject({ runAppTests: true });
    // A pull request's run never leaves them out for that reason.
    expect(plan(fixture.base, plain, "pull_request", ["runAppTests"])).toMatchObject({ runAppTests: true });
    // Sensitive ground of another part doesn't bring this one back.
    expect(plan(sensitive, elsewhere, "merge_group", ["runAppTests", "runHmuxChecks"])).toMatchObject({ runAppTests: false, runHmuxChecks: true });
  });

  it("skips code suites for documentation and README media, including newline filenames", () => {
    const fixture = repositoryFixture();
    fixture.write("README.md");
    fixture.write("docs/readme/README.ko.md");
    fixture.write("docs/public/en/privacy-and-telemetry.mdx");
    fixture.write("docs/readme/media/screenshot.png");
    fixture.write("docs/line\nbreak.md");
    const head = fixture.commit();
    const plan = planPublicCi({ ...fixture, head, eventName: "push" });
    expect(plan).toMatchObject({
      runCodeChecks: false,
      runHmuxChecks: false,
      runAppChecks: false,
      runDesktopChecks: false,
      runRelayChecks: false,
      changedPathCount: 5,
      scopes: [],
    });
  });

  it.each([
    "src/app.ts",
    "mobile/src/App.tsx",
    "src-tauri/src/lib.rs",
    "crates/dure-hub-protocol/src/lib.rs",
    "hmux/crates/hmux-host/src/lib.rs",
    "pnpm-lock.yaml",
    ".node-version",
    ".github/workflows/public-repository.yml",
    "scripts/public-ci.mjs",
    "docs/examples/run.mjs",
    "docs/public/docs.json",
    "unrecognized/input.bin",
  ])("keeps full code checks when %s is mixed with documentation", (path) => {
    const fixture = repositoryFixture();
    fixture.write("README.md");
    fixture.write(path);
    const head = fixture.commit();
    expect(planPublicCi({ ...fixture, head, eventName: "push" }).runCodeChecks).toBe(true);
  });

  it.each([
    ["hmux/crates/hmux-host/src/lib.rs", { runHmuxChecks: true, runAppChecks: true, runDesktopChecks: true, runRelayChecks: false }],
    ["hmux/crates/hmux-client/src/lib.rs", { runHmuxChecks: true, runAppChecks: true, runDesktopChecks: true, runRelayChecks: false }],
    ["hmux/crates/hmux-ssh-transport/src/lib.rs", { runHmuxChecks: true, runAppChecks: true, runDesktopChecks: true, runRelayChecks: false }],
    ["hmux/xtask/terminal-state-protocol-codegen/src/main.rs", { runHmuxChecks: true, runAppChecks: false, runDesktopChecks: false, runRelayChecks: false }],
    ["src/contracts/terminalStateProtocol.ts", { runHmuxChecks: true, runAppChecks: false, runDesktopChecks: false, runRelayChecks: false }],
    ["crates/hebbian-process-sampler/src/lib.rs", { runHmuxChecks: true, runAppChecks: true, runDesktopChecks: true, runRelayChecks: false }],
    ["crates/hebbian-process-sampler/agent-provider/src/lib.rs", { runHmuxChecks: true, runAppChecks: true, runDesktopChecks: true, runRelayChecks: false }],
    ["crates/dure-app/src/lib.rs", { runHmuxChecks: false, runAppChecks: true, runDesktopChecks: true, runRelayChecks: false }],
    ["crates/dure-app/source-control/src/lib.rs", { runHmuxChecks: true, runAppChecks: true, runDesktopChecks: true, runRelayChecks: false }],
    ["crates/dure-app/hub-conversation/src/lib.rs", { runHmuxChecks: true, runAppChecks: true, runDesktopChecks: true, runRelayChecks: false }],
    ["crates/dure-app/provider-hooks/src/claude.rs", { runHmuxChecks: true, runAppChecks: true, runDesktopChecks: true, runRelayChecks: false }],
    ["src/contracts/generated/extensionContracts.ts", { runHmuxChecks: false, runAppChecks: true, runDesktopChecks: true, runRelayChecks: false }],
    ["cli/lib/control-plane-build-identity.json", { runHmuxChecks: false, runAppChecks: true, runDesktopChecks: true, runRelayChecks: false }],
    ["src-tauri/src/lib.rs", { runHmuxChecks: false, runAppChecks: false, runDesktopChecks: true, runRelayChecks: false }],
    ["src-tauri/Cargo.lock", { runHmuxChecks: false, runAppChecks: false, runDesktopChecks: true, runRelayChecks: false }],
    ["crates/dure-relay/src/lib.rs", { runHmuxChecks: false, runAppChecks: true, runDesktopChecks: true, runRelayChecks: true }],
    ["crates/dure-relay/Cargo.lock", { runHmuxChecks: false, runAppChecks: true, runDesktopChecks: true, runRelayChecks: true }],
    ["src/app.ts", { runHmuxChecks: false, runAppChecks: false, runDesktopChecks: false, runRelayChecks: false }],
    ["crates/dure-hub-protocol/src/lib.rs", { runHmuxChecks: true, runAppChecks: true, runDesktopChecks: true, runRelayChecks: true }],
    ["mobile/src/App.tsx", { runHmuxChecks: false, runAppChecks: false, runDesktopChecks: false, runRelayChecks: false, runMobileRustChecks: false }],
    ["mobile/src-tauri/src/lib.rs", { runHmuxChecks: false, runAppChecks: false, runDesktopChecks: false, runRelayChecks: false, runMobileRustChecks: true }],
    [".github/workflows/public-repository.yml", { runHmuxChecks: true, runAppChecks: true, runDesktopChecks: true, runRelayChecks: true }],
    ["unrecognized/input.bin", { runHmuxChecks: true, runAppChecks: true, runDesktopChecks: true, runRelayChecks: true }],
  ])("selects the Rust workspace jobs that verify %s, before the merge or after it", (path, rust) => {
    const fixture = repositoryFixture();
    fixture.write(path);
    const head = fixture.commit();
    const before = planPublicCi({ ...fixture, head, eventName: "merge_group" });
    const after = planPublicCi({ ...fixture, head, eventName: "push", afterMerge: true });
    expect(before.runCodeChecks).toBe(true);
    for (const [job, selected] of Object.entries({ ...rust, runAppTests: rust.runAppChecks })) {
      expect(before[job] || after[job], job).toBe(selected);
      // main runs a long job for every change that selects it; a change waits for some of them.
      if (Object.hasOwn(LONG_JOBS, job)) expect(after[job], job).toBe(selected);
      else expect(before[job], job).toBe(selected);
    }
    // What runs after the merge is what nothing waits for, and the sampler's
    // tests, whose macOS part is a step of the desktop job.
    const others = Object.entries(after).filter(([key, value]) => value === true && !Object.hasOwn(LONG_JOBS, key)).map(([key]) => key);
    for (const key of others) expect(["runSamplerChecks", "runMacosTurn"]).toContain(key);
  });

  it("makes a change wait for the long tests of the parts whose code it touches, and main run the others", () => {
    const longJobs = (files, { eventName = "merge_group", ...options } = {}) => {
      const fixture = repositoryFixture();
      for (const [path, text] of Object.entries(files)) fixture.write(path, text);
      const head = fixture.commit();
      const jobsOf = (plan) => Object.keys(LONG_JOBS).filter((job) => plan[job]);
      const change = { ...fixture, head, ...options };
      return { before: jobsOf(planPublicCi({ ...change, eventName })), after: jobsOf(planPublicCi({ ...change, eventName: "push", afterMerge: true })) };
    };
    const all = Object.keys(LONG_JOBS);
    for (const [path, before, after] of [
      ["crates/dure-app/team/src/lib.rs", ["runAppTests"], ["runAppTests", "runDesktopChecks"]],
      ["src-tauri/src/forge.rs", ["runDesktopChecks"], ["runDesktopChecks"]],
      ["src-tauri/tauri.conf.json", ["runDesktopChecks"], ["runDesktopChecks"]],
      ["crates/dure-app/presence/src/macos.rs", ["runAppTests", "runDesktopChecks"], ["runAppTests", "runDesktopChecks"]],
      ["crates/dure-app/dictation/src/whisper.rs", ["runAppTests", "runDesktopChecks"], ["runAppTests", "runDesktopChecks"]],
      // Hmux and the app core link it, too.
      ["crates/hebbian-process-sampler/src/os.rs", ["runDesktopChecks"], all],
      ["hmux/crates/hmux-client/src/lib.rs", ["runHmuxChecks"], all],
      // Files outside a part that its tests start, read or compile in.
      ["cli/lib/accounts-command.mjs", ["runAppTests"], ["runAppTests"]],
      ["cli/lib/managed-rehost-status.mjs", ["runAppTests", "runHmuxChecks"], ["runAppTests", "runHmuxChecks"]],
      ["src-tauri/resources/managed-claude-hook.py", ["runAppTests", "runDesktopChecks", "runHmuxChecks"], ["runAppTests", "runDesktopChecks", "runHmuxChecks"]],
      ["src-tauri/src/managed_hook_rendering.rs", ["runAppTests", "runDesktopChecks"], ["runAppTests", "runDesktopChecks"]],
      ["src-tauri/src/dure_backend_transport/operations.json", ["runAppTests", "runDesktopChecks"], ["runAppTests", "runDesktopChecks"]],
      ["src/lib/platform/errorReportValues.json", ["runDesktopChecks"], ["runDesktopChecks"]],
      ["mobile/push-service/service.mjs", ["runAppTests"], ["runAppTests", "runDesktopChecks"]],
      ["crates/dure-hub-protocol/src/lib.rs", ["runAppTests"], all],
      ["package.json", [], all],
      [".github/workflows/public-repository.yml", [], all],
      ["src/app.ts", [], []],
    ]) {
      expect(longJobs({ [path]: "{}\n" }), path).toEqual({ before, after });
    }
    // A document beside the code makes a change with a shared file wait for nothing more.
    expect(longJobs({ "package.json": "{}\n", "hmux/README.md": "{}\n" })).toEqual({ before: [], after: all });
    // A push that skipped the queue waits for no more.
    expect(longJobs({ "package.json": "{}\n" }, { eventName: "push" }).before).toEqual([]);
    // Asked for, the macOS checks also run for a change that waits for none of them.
    const asked = { eventName: "pull_request", macosRequested: "somebody asked" };
    expect(longJobs({ "crates/dure-app/team/src/lib.rs": "{}\n" }, asked).before).toEqual(["runAppTests", "runDesktopChecks"]);
  });

  it("leaves the long tests of main and of a release's tag to the run after the merge, so a red one holds up no release", () => {
    const fixture = repositoryFixture();
    fixture.write("crates/dure-app/team/src/lib.rs");
    const head = fixture.commit();
    const selected = (options) => {
      const plan = planPublicCi({ cwd: fixture.cwd, base: "", head, ...options });
      return Object.keys(plan).filter((key) => plan[key] === true);
    };
    const everything = selected({ eventName: "workflow_dispatch", ref: "refs/heads/ci-change" });
    expect(everything).toEqual(expect.arrayContaining(["runCodeChecks", "runAppChecks", "runLinuxLints", ...Object.keys(LONG_JOBS)]));
    const short = everything.filter((key) => !Object.hasOwn(LONG_JOBS, key));
    for (const ref of ["refs/heads/main", "refs/tags/v0.2.156"]) expect(selected({ eventName: "workflow_dispatch", ref }), ref).toEqual(short);
    // A push that found no base checks everything, with the long tests in their own run.
    expect(selected({ eventName: "push", ref: "refs/heads/main" })).toEqual(short);
    for (const eventName of ["push", "workflow_dispatch"]) {
      expect(selected({ eventName, ref: "refs/heads/main", afterMerge: true }), eventName).toEqual(
        everything.filter((key) => Object.hasOwn(LONG_JOBS, key) || ["runSamplerChecks", "runMacosTurn"].includes(key)),
      );
    }
    // Nothing else is main or a release's tag. A hotfix gets its long tests on its own ref.
    for (const ref of ["refs/heads/main-2", "refs/tags/hotfix", "refs/tags/main", "refs/heads/v0.2.156", undefined]) {
      expect(selected({ eventName: "workflow_dispatch", ref }), ref).toEqual(everything);
    }
  });

  it("makes a new version of Dure wait for no long test", () => {
    const lock = (version, outside) =>
      `version = 4\n\n[[package]]\nname = "dure"\nversion = "${version}"\n\n[[package]]\nname = "libc"\nversion = "${outside}"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n`;
    const files = (version, outside = "0.2.180") => ({
      "crates/dure-app/Cargo.lock": lock(version, outside),
      "src-tauri/Cargo.lock": lock(version, outside),
      "src-tauri/Cargo.toml": `[package]\nname = "dure"\nversion = "${version}"\n`,
      "src-tauri/tauri.conf.json": `{"version": "${version}"}\n`,
      "hmux/Cargo.toml": `[workspace.package]\nversion = "${version}"\n`,
    });
    const fixture = repositoryFixture();
    const commit = (change) => {
      for (const [path, text] of Object.entries(change)) fixture.write(path, text);
      return fixture.commit();
    };
    const longJobs = (base, head) => {
      const plan = planPublicCi({ cwd: fixture.cwd, base, head, eventName: "merge_group" });
      expect(plan.runCodeChecks).toBe(true);
      return Object.keys(LONG_JOBS).filter((job) => plan[job]);
    };
    const first = commit(files("0.2.153"));
    const second = commit(files("0.2.154"));
    expect(longJobs(first, second)).toEqual([]);
    // Another outside package, or another line of a manifest, is a change to the part's code.
    const third = commit({ "crates/dure-app/Cargo.lock": lock("0.2.154", "0.2.181") });
    expect(longJobs(second, third)).toEqual(["runAppTests"]);
    const fourth = commit({ "src-tauri/Cargo.toml": '[package]\nname = "dure"\nversion = "0.2.155"\nedition = "2024"\n' });
    expect(longJobs(third, fourth)).toEqual(["runDesktopChecks"]);
    // A manifest that no release writes like this counts as changed.
    const fifth = commit({ "src-tauri/Cargo.toml": "no section\n" });
    expect(longJobs(fourth, fifth)).toEqual(["runDesktopChecks"]);
  });

  describe("macOS checks of a pull request", () => {
    const plan = (paths, options = {}) => {
      const fixture = repositoryFixture();
      for (const path of paths) fixture.write(path);
      const head = fixture.commit();
      return planPublicCi({ ...fixture, head, eventName: "pull_request", ...options });
    };
    const everywhere = [
      "src-tauri/src/lib.rs",
      "hmux/crates/hmux-host/src/lib.rs",
      "crates/dure-hub-protocol/src/lib.rs",
      ".github/workflows/public-repository.yml",
      "unrecognized/input.bin",
    ];

    it("run in the merge queue; every other check stays on the pull request", () => {
      for (const path of everywhere) {
        const here = plan([path]);
        const queue = plan([path], { eventName: "merge_group" });
        expect(here, path).toMatchObject({ runHmuxChecks: false, runDesktopChecks: false, runMacosTurn: false, macosInQueue: true });
        for (const key of [
          "runCodeChecks",
          "runAppChecks",
          "runRelayChecks",
          "runSharedProtocolChecks",
          "runMobileRustChecks",
          "runWindowsChecks",
          "runSamplerChecks",
        ]) {
          expect(here[key], `${path}: ${key}`).toBe(queue[key]);
        }
      }
      // The sampler checks take no Mac and stay on the pull request; the desktop
      // checks, which also test the sampler on macOS, wait for the queue.
      const sampler = "crates/hebbian-process-sampler/src/client.rs";
      expect(plan([sampler])).toMatchObject({
        runSamplerChecks: true, runDesktopChecks: false, runMacosTurn: false, macosInQueue: true,
      });
      expect(plan([sampler], { eventName: "merge_group" })).toMatchObject({
        runSamplerChecks: true, runDesktopChecks: true, runMacosTurn: true, macosInQueue: false,
      });
      // The Windows compile check takes no Mac: a change to the desktop's code
      // runs it on the pull request, where the desktop checks wait for the queue.
      expect(plan(["src-tauri/src/windows_notifications.rs"])).toMatchObject({
        runDesktopChecks: false, runWindowsChecks: true, macosInQueue: true,
      });
      expect(plan(["src-tauri/src/windows_notifications.rs"], { eventName: "merge_group" })).toMatchObject({
        runDesktopChecks: true, runWindowsChecks: true,
      });
      expect(plan(["src/app.ts"]).runWindowsChecks).toBe(false);
      // The phone's Linux checks stay on the pull request, and its iOS build,
      // the job's macOS part, waits for the queue.
      expect(plan(["mobile/src-tauri/src/lib.rs"])).toMatchObject({
        runMobileRustChecks: true, runMacosTurn: false, macosInQueue: true,
      });
      expect(plan(["mobile/src-tauri/src/lib.rs"], { eventName: "merge_group" })).toMatchObject({
        runMobileRustChecks: true, runMacosTurn: true, macosInQueue: false,
      });
    });

    it("are left to the queue by no other event, and run on main for every change that selects them", () => {
      for (const path of everywhere) {
        for (const eventName of ["merge_group", "push", "workflow_dispatch"]) {
          const there = plan([path], { eventName });
          expect(there, `${path}: ${eventName}`).toMatchObject({ runMacosTurn: true, macosInQueue: false });
        }
        expect(plan([path], { eventName: "push", afterMerge: true }), path).toMatchObject({ runDesktopChecks: true, runMacosTurn: true });
      }
      // Evidence for main comes from these runs only (checkedMainCommits and
      // checkedQueueEntries), never from a pull request's own run.
      const runs = { workflow_runs: ["push", "workflow_dispatch", "merge_group", "pull_request"].map((event, index) => ({
        event, status: "completed", conclusion: "success", head_sha: String(index).repeat(40),
        head_branch: event === "merge_group" ? `gh-readonly-queue/main/pr-7-${"b".repeat(40)}` : "main",
      })) };
      expect([...checkedMainCommits(runs), ...checkedQueueEntries(runs).keys()]).toEqual(["0", "1", "2"].map((digit) => digit.repeat(40)));
    });

    it("stay only where somebody asks for them, also for code that only macOS builds", () => {
      // The queue still runs them before such a change reaches main.
      const macOnly = plan(["src-tauri/src/lib.rs", "src-tauri/src/clipboard_image.rs"]);
      expect(macOnly).toMatchObject({ runDesktopChecks: false, runMacosTurn: false, macosInQueue: true });
      expect(macOnly.macosHere).toBeUndefined();
      expect(plan(["src-tauri/src/clipboard_image.rs"], { eventName: "merge_group" })).toMatchObject({
        runDesktopChecks: true, runMacosTurn: true, macosInQueue: false,
      });
      expect(plan(["hmux/crates/hmux-host/src/lib.rs"], { macosRequested: "somebody asked" })).toMatchObject({
        runHmuxChecks: true, runDesktopChecks: true, runMacosTurn: true, macosInQueue: false, macosHere: "somebody asked",
      });
      // Nobody can ask for checks the change doesn't select.
      expect(plan(["src/app.ts"], { macosRequested: "somebody asked" })).toMatchObject({ runMacosTurn: false, macosInQueue: false });
      expect(plan(["README.md"])).toMatchObject({ runMacosTurn: false, macosInQueue: false });
    });

    it("have the lints of the same code run on Linux, in every run that selects them", () => {
      const lints = (path, options) => plan([path], options).runLinuxLints;
      for (const path of ["src-tauri/src/lib.rs", "hmux/crates/hmux-host/src/lib.rs", "src-tauri/src/clipboard_image.rs"]) {
        // A release runs every check on its tag. Nothing may fail there that no
        // earlier run has seen.
        for (const eventName of ["pull_request", "merge_group", "push", "workflow_dispatch"]) {
          expect(lints(path, { eventName }), `${path}: ${eventName}`).toBe(true);
        }
      }
      // Rust that neither Hmux nor the desktop builds is linted by its own job.
      for (const path of ["mobile/src-tauri/src/lib.rs", "src/app.ts", "README.md"]) expect(lints(path), path).toBe(false);
    });

    it("have the phone's build of hmux-client linted on Linux for a change of its scope, and for no other (#3449)", () => {
      const events = ["pull_request", "merge_group", "push", "workflow_dispatch"];
      // A test of hmux-client as in #3381, the lockfile of the workspace, and the
      // provider identity that every client of the Hmux protocol links.
      for (const path of [
        "hmux/crates/hmux-client/src/lib.rs",
        "hmux/crates/hmux-client/src/connection/tests.rs",
        "hmux/Cargo.lock",
        "crates/hebbian-process-sampler/agent-provider/src/lib.rs",
      ]) {
        expect(classifyChangedPaths([path]), path).toContain("hmux-mobile-compat");
        for (const eventName of events) {
          expect(plan([path], { eventName }).runLinuxLints, `${path}: ${eventName}`).toBe(true);
        }
      }
      // A change outside the scope that selects neither Hmux nor the desktop
      // starts no job for it. (A dispatch runs every check, whatever changed.)
      for (const path of [
        "mobile/src-tauri/src/lib.rs",
        "mobile/src/App.tsx",
        "crates/dure-feedback-intake/src/main.rs",
        "src/app.ts",
        "README.md",
      ]) {
        expect(classifyChangedPaths([path]), path).not.toContain("hmux-mobile-compat");
        for (const eventName of events.filter((name) => name !== "workflow_dispatch")) {
          expect(plan([path], { eventName }), `${path}: ${eventName}`).toMatchObject({ runLinuxLints: false, runHmuxChecks: false });
        }
      }
    });

    it("all run when the change can't be compared", () => {
      for (const override of [{ base: undefined }, { base: "a".repeat(40) }]) {
        expect(plan(["src-tauri/src/lib.rs"], override)).toMatchObject({ runHmuxChecks: true, runDesktopChecks: true, runMacosTurn: true, macosInQueue: false });
      }
    });
  });

  describe("a maintainer's pull request (#2866)", () => {
    const plan = (paths, options = {}) => {
      const fixture = repositoryFixture();
      for (const path of paths) fixture.write(path);
      const head = fixture.commit();
      return planPublicCi({ ...fixture, head, eventName: "pull_request", maintainerBranch: true, ...options });
    };
    // Every job but the quick ones, which run the JavaScript suites, types and lint.
    const leftOut = [...Object.keys(RUST_JOB_SCOPES), "runMacosTurn", "macosInQueue", "runLinuxLints"];
    const rust = [
      "src-tauri/src/lib.rs",
      "src-tauri/src/windows_notifications.rs",
      "hmux/crates/hmux-host/src/lib.rs",
      "crates/dure-app/control-plane/src/lib.rs",
      "crates/dure-hub-protocol/src/lib.rs",
      "mobile/src-tauri/src/lib.rs",
      "crates/hebbian-process-sampler/src/client.rs",
    ];

    it("runs only the quick checks, and leaves its Rust and macOS jobs to the merge queue and main", () => {
      for (const path of rust) {
        const quick = plan([path]);
        expect(quick, path).toMatchObject({ runCodeChecks: true, quickChecksOnly: true });
        for (const key of leftOut) expect(quick[key], `${path}: ${key}`).toBe(false);
        // A fork's or Dependabot's pull request runs them: nobody else runs its code before a
        // maintainer queues it.
        const fork = plan([path], { maintainerBranch: false });
        expect(fork.quickChecksOnly, path).toBeUndefined();
        expect(Object.keys(RUST_JOB_SCOPES).some((key) => fork[key]), path).toBe(true);
        // The queue and main run every one of them, whoever's branch it was. Each plan has a
        // fixture of its own, whose commits differ.
        const jobs = ({ comparisonBase, ...selection }) => selection;
        for (const eventName of ["merge_group", "push"]) {
          expect(jobs(plan([path], { eventName })), `${path}: ${eventName}`)
            .toEqual(jobs(plan([path], { eventName, maintainerBranch: false })));
        }
      }
    });

    it("runs every check when a label asks for the macOS ones", () => {
      const asked = plan(["hmux/crates/hmux-host/src/lib.rs"], { macosRequested: "somebody asked" });
      expect(asked).toMatchObject({ runHmuxChecks: true, runDesktopChecks: true, runLinuxLints: true, runMacosTurn: true });
      expect(asked.quickChecksOnly).toBeUndefined();
    });

    it("keeps to the quick checks also when the change can't be compared, and runs none for documentation", () => {
      const uncompared = plan(["src-tauri/src/lib.rs"], { base: "a".repeat(40) });
      expect(uncompared).toMatchObject({ runCodeChecks: true, quickChecksOnly: true, reason: "comparison-unavailable" });
      for (const key of leftOut) expect(uncompared[key], key).toBe(false);
      // It says it left something out only when it did.
      const documentation = plan(["README.md"]);
      expect(documentation).toMatchObject({ runCodeChecks: false, runMacosTurn: false });
      expect(documentation.quickChecksOnly).toBeUndefined();
      expect(plan(["src/app.ts"]).quickChecksOnly).toBeUndefined();
    });

    it("learns from the workflow whose branch it is, and says on the run's page where the other checks run", () => {
      const step = workflow.jobs.plan.steps.find((candidate) => candidate.id === "plan");
      const maintainers = (event_name, head, login = "komojini") =>
        String(evaluateExpression(step.env.CI_MAINTAINER_BRANCH, {
          github: {
            event_name,
            repository: "hebbianai/dure",
            event: head ? { pull_request: { head: { repo: { full_name: head } }, user: { login } } } : {},
          },
        }));
      expect(maintainers("pull_request", "hebbianai/dure")).toBe("true");
      expect(maintainers("pull_request", "somebody/dure")).toBe("false");
      expect(maintainers("pull_request", "hebbianai/dure", "dependabot[bot]")).toBe("false");
      expect(maintainers("merge_group")).toBe("false");
      expect(maintainers("push")).toBe("false");

      const fixture = repositoryFixture();
      fixture.write("src-tauri/src/lib.rs");
      const head = fixture.commit();
      const output = join(fixture.cwd, "output.txt");
      const summary = join(fixture.cwd, "summary.md");
      const run = (maintainerBranch) => spawnSync(process.execPath, [join(repositoryRoot, "scripts/public-ci.mjs"), "plan"], {
        cwd: fixture.cwd,
        env: {
          ...withoutLocalGitOverrides(),
          CI_EVENT_NAME: "pull_request",
          CI_BASE_SHA: fixture.base,
          CI_HEAD_SHA: head,
          CI_MAINTAINER_BRANCH: maintainerBranch,
          GITHUB_OUTPUT: output,
          GITHUB_STEP_SUMMARY: summary,
        },
        encoding: "utf8",
      });
      const quick = run("true");
      expect(quick.status, quick.stderr).toBe(0);
      expect(readFileSync(output, "utf8")).toContain("run_desktop_checks=false\n");
      const page = readFileSync(summary, "utf8");
      expect(page).toContain("Its Rust and macOS checks run in the merge queue");
      expect(page).toContain(`set the label \`${MACOS_LABEL}\``);
      rmSync(summary);
      const fork = run("false");
      expect(fork.status, fork.stderr).toBe(0);
      expect(existsSync(summary)).toBe(false);
    });
  });

  it.each([
    ["crates/dure-hub-protocol/src/lib.rs", true, true],
    ["crates/dure-hub-client/Cargo.lock", true, true],
    ["crates/dure-team-qa/tests/against_fakes.rs", true, true],
    // Linked by the hub client's and the team scenarios' tests.
    ["crates/dure-relay/src/lib.rs", true, true],
    ["rust-toolchain.toml", true, true],
    [".cargo/config.toml", true, true],
    [".github/workflows/public-repository.yml", true, true],
    ["unrecognized/input.bin", true, true],
    // Other hosted macOS jobs still need the turn, where a change waits for them.
    ["src-tauri/src/lib.rs", false, true],
    ["crates/dure-app/team/src/lib.rs", false, false],
    ["hmux/crates/hmux-host/src/lib.rs", false, true],
    ["src/app.ts", false, false],
    ["scripts/enqueue-pull-request.mjs", false, false],
    ["mobile/src/App.tsx", false, false],
    ["crates/dure-feedback-intake/src/sink.rs", false, false],
  ])("for %s selects the shared protocol job: %s, and a hosted macOS turn: %s", (path, sharedProtocol, turn) => {
    const fixture = repositoryFixture();
    fixture.write(path);
    const head = fixture.commit();
    for (const eventName of ["merge_group", "push"]) {
      expect(planPublicCi({ ...fixture, head, eventName }), eventName).toMatchObject({
        runCodeChecks: true,
        runSharedProtocolChecks: sharedProtocol,
        runMacosTurn: turn,
      });
    }
  });

  it.each([
    // The phone's own crate and lockfile, and what it links from elsewhere.
    ["mobile/src-tauri/src/lib.rs", true],
    ["mobile/src-tauri/Cargo.lock", true],
    ["crates/dure-hub-protocol/src/lib.rs", true],
    ["hmux/crates/hmux-client/src/lib.rs", true],
    ["hmux/crates/hmux-ssh-transport/src/lib.rs", true],
    ["hmux/Cargo.lock", true],
    ["crates/hebbian-process-sampler/agent-provider/src/lib.rs", true],
    ["hmux/crates/terminal-state-protocol/fixtures/terminal-viewport-frame-part-0-v1.bin", true],
    // The `hmux pair start` its pairing tests run.
    ["hmux/crates/hmux-cli/src/pairing/connection.rs", true],
    ["hmux/crates/hmux-cli/src/session_list.rs", false],
    ["rust-toolchain.toml", true],
    [".github/workflows/public-repository.yml", true],
    // Modules the phone's build of these crates leaves out with their features.
    ["hmux/crates/hmux-client/src/runtime_broker.rs", false],
    ["hmux/crates/hmux-host/src/terminal_replay/ghostty_core.rs", false],
    // Crates the phone doesn't link.
    ["crates/hebbian-process-sampler/src/lib.rs", false],
    ["crates/dure-app/src/lib.rs", false],
    ["crates/dure-relay/src/lib.rs", false],
    ["src-tauri/src/lib.rs", false],
    ["mobile/src/App.tsx", false],
  ])("for %s selects the phone Rust job, with its iOS build on a hosted macOS turn: %s", (path, mobileRust) => {
    const fixture = repositoryFixture();
    fixture.write(path);
    const head = fixture.commit();
    for (const eventName of ["merge_group", "push"]) {
      const plan = planPublicCi({ ...fixture, head, eventName });
      expect(plan, eventName).toMatchObject({ runCodeChecks: true, runMobileRustChecks: mobileRust });
      if (mobileRust) expect(plan.runMacosTurn, eventName).toBe(true);
    }
  });

  it.each([
    // The sampler's workspace and the executable vector its tests read.
    ["crates/hebbian-process-sampler/src/client.rs", true],
    ["crates/hebbian-process-sampler/Cargo.lock", true],
    ["crates/hebbian-process-sampler/agent-provider/src/lib.rs", true],
    // The one sampler path that no build of the desktop app reads.
    ["crates/hebbian-process-sampler/testdata/agent-executables-v1.json", true],
    // A crate it links no more.
    ["crates/hebbian-bounded-process/src/lib.rs", false],
    // The shared inputs that select every job.
    ["rust-toolchain.toml", true],
    [".cargo/config.toml", true],
    [".github/workflows/public-repository.yml", true],
    ["unrecognized/input.bin", true],
    // Code that links the sampler, which its tests don't build.
    ["hmux/crates/hmux-host/src/lib.rs", false],
    ["crates/dure-app/src/lib.rs", false],
    ["src-tauri/src/lib.rs", false],
    ["mobile/src-tauri/src/lib.rs", false],
    ["src/app.ts", false],
  ])("for %s selects the sampler checks, and the desktop checks that test it on macOS: %s", (path, sampler) => {
    const fixture = repositoryFixture();
    fixture.write(path);
    const head = fixture.commit();
    for (const eventName of ["merge_group", "push"]) {
      const plan = planPublicCi({ ...fixture, head, eventName });
      expect(plan, eventName).toMatchObject({ runCodeChecks: true, runSamplerChecks: sampler });
    }
    // The desktop checks run after the merge, and test the sampler there.
    if (sampler)
      expect(planPublicCi({ ...fixture, head, eventName: "push", afterMerge: true })).toMatchObject({
        runSamplerChecks: true, runDesktopChecks: true, runMacosTurn: true,
      });
  });

  it("names only scopes the classifier can produce for the Rust workspace jobs", () => {
    for (const scopes of Object.values(RUST_JOB_SCOPES)) {
      expect(scopes.length).toBeGreaterThan(0);
      for (const scope of scopes) expect(PUSH_GATE_SCOPES).toContain(scope);
    }
  });

  it("includes code changes in earlier commits of the same push", () => {
    const fixture = repositoryFixture();
    fixture.write("src/app.ts");
    fixture.commit();
    fixture.write("README.md");
    const head = fixture.commit();
    expect(planPublicCi({ ...fixture, head, eventName: "push" }).runCodeChecks).toBe(true);
  });

  it("retains the code endpoint when a file is renamed into documentation", () => {
    const fixture = repositoryFixture();
    mkdirSync(join(fixture.cwd, "docs"));
    renameSync(join(fixture.cwd, "src/app.ts"), join(fixture.cwd, "docs/example.md"));
    const head = fixture.commit();
    expect(planPublicCi({ ...fixture, head, eventName: "push" })).toMatchObject({
      runCodeChecks: true,
      changedPathCount: 2,
    });
  });

  it("keeps code checks for deleted dependency manifests", () => {
    const fixture = repositoryFixture();
    rmSync(join(fixture.cwd, "package.json"));
    const head = fixture.commit();
    expect(planPublicCi({ ...fixture, head, eventName: "push" }).runCodeChecks).toBe(true);
  });

  it("compares a PR base to its actual merge checkout after the base branch moves", () => {
    const fixture = repositoryFixture();
    fixture.git("switch", "-c", "docs-change");
    fixture.write("README.md");
    fixture.commit();
    fixture.git("switch", "main");
    fixture.write("src/app.ts");
    const base = fixture.commit();
    fixture.git(
      "-c",
      "core.hooksPath=/dev/null",
      "merge",
      "--no-ff",
      "--no-gpg-sign",
      "docs-change",
      "-m",
      "PR merge fixture",
    );
    const head = fixture.git("rev-parse", "HEAD");
    expect(planPublicCi({ ...fixture, base, head, eventName: "pull_request" })).toMatchObject({
      runCodeChecks: false,
      changedPathCount: 1,
    });
  });

  it("names the commit it compared against, and none when it could not compare", () => {
    const fixture = repositoryFixture();
    fixture.write("src/app.ts");
    const head = fixture.commit();
    const normal = { ...fixture, base: fixture.base.toUpperCase(), head, eventName: "pull_request" };
    expect(planPublicCi(normal).comparisonBase).toBe(fixture.base);
    for (const override of [
      { eventName: "workflow_dispatch" },
      { base: undefined },
      { base: "a".repeat(40) },
      { head: fixture.base },
    ]) {
      expect(planPublicCi({ ...normal, ...override }).comparisonBase, JSON.stringify(override)).toBeNull();
    }
  });

  it("runs all checks for manual dispatch, missing history or an unexpected checkout", () => {
    const fixture = repositoryFixture();
    fixture.write("README.md");
    const head = fixture.commit();
    const normal = { ...fixture, head, eventName: "push" };
    for (const override of [
      { eventName: "workflow_dispatch" },
      { eventName: "unknown" },
      { base: undefined },
      { base: "0".repeat(40) },
      { base: "bad-ref" },
      { base: "a".repeat(40) },
      { head: fixture.base },
      { head: undefined },
    ]) {
      expect(planPublicCi({ ...normal, ...override }), JSON.stringify(override)).toMatchObject({
        runCodeChecks: true,
        runHmuxChecks: true,
        runAppChecks: true,
        runDesktopChecks: true,
        runRelayChecks: true,
      });
    }
  });

  it("does not use a divergent comparison as evidence to skip checks", () => {
    const fixture = repositoryFixture();
    fixture.git("switch", "-c", "other");
    fixture.write("docs/other.md");
    const base = fixture.commit();
    fixture.git("switch", "main");
    fixture.write("README.md");
    const head = fixture.commit();
    expect(planPublicCi({ ...fixture, base, head, eventName: "push" })).toMatchObject({
      runCodeChecks: true,
      reason: "comparison-unavailable",
    });
  });

  it("runs the workflow planner without package installation and ignores inherited Git pointers", () => {
    const fixture = repositoryFixture();
    fixture.write("README.md");
    const head = fixture.commit();
    // Copy the bootstrap closure away from this checkout's node_modules so
    // accidental package imports fail as they would in the planning job.
    for (const path of [
      "scripts/public-ci.mjs",
      "scripts/lib/ci-queue-wait.mjs",
      "scripts/lib/main-caches.mjs",
      "scripts/lib/git-environment.mjs",
      "scripts/lib/github-api.mjs",
      "scripts/lib/github-labels.mjs",
      "scripts/lib/main-merge-queue.mjs",
      "scripts/lib/pull-request-macos-checks.mjs",
      "scripts/lib/push-gate-scope.mjs",
      "scripts/lib/public-release-contract.mjs",
      "scripts/lib/release-feed.mjs",
      "scripts/lib/release-candidate.mjs",
      "scripts/lib/release-cargo-workspaces.json",
      "scripts/lib/release-gate.mjs",
      "scripts/lib/release-version.mjs",
      "scripts/lib/hmux-test-only-path.mjs",
      "scripts/lib/package-manifest-script-impact.mjs",
      "scripts/lib/script-test-graph-paths.mjs",
    ]) {
      fixture.write(path, readFileSync(resolve(repositoryRoot, path), "utf8"));
    }
    const output = join(fixture.cwd, "github-output");
    const environment = {
      ...withoutLocalGitOverrides(),
      CI_EVENT_NAME: "push",
      CI_BASE_SHA: fixture.base,
      CI_HEAD_SHA: head,
      GITHUB_OUTPUT: output,
      GIT_DIR: "/missing/foreign/git",
      GIT_WORK_TREE: "/missing/foreign/worktree",
    };
    const stdout = execFileSync(
      process.execPath,
      [join(fixture.cwd, "scripts/public-ci.mjs"), "plan"],
      { cwd: fixture.cwd, env: environment, encoding: "utf8" },
    );
    expect(JSON.parse(stdout).runCodeChecks).toBe(false);
    expect(readFileSync(output, "utf8")).toBe(
      "run_code_checks=false\nrun_hmux_checks=false\nrun_app_checks=false\nrun_app_tests=false\nrun_desktop_checks=false\nrun_relay_checks=false\n" +
        "run_shared_protocol_checks=false\nrun_mobile_rust_checks=false\nrun_windows_checks=false\nrun_sampler_checks=false\n" +
        "run_macos_turn=false\nmacos_in_queue=false\n" +
        "run_linux_lints=false\n" +
        `comparison_base=${fixture.base}\n`,
    );
    execFileSync(process.execPath, [join(fixture.cwd, "scripts/public-ci.mjs"), "check"], {
      cwd: fixture.cwd,
      env: { ...environment, ...results(false) },
      stdio: "pipe",
    });
  });
});

describe("Rust job inputs", () => {
  const packageScripts = JSON.parse(readFileSync(resolve(repositoryRoot, "package.json"), "utf8")).scripts;
  // A command, then the commands of every package script it runs.
  const commandsOf = (command, seen = new Set()) => [
    command,
    ...[...command.matchAll(/\bpnpm (?:run )?([\w:.-]+)/g)].flatMap(([, name]) => {
      if (!packageScripts[name] || seen.has(name)) return [];
      return commandsOf(packageScripts[name], seen.add(name));
    }),
    // Use the build job's actual Cargo arguments, including both library features.
    ...[...command.matchAll(/\bapp-core-tests\.mjs build (\w+)/g)].flatMap(([, set]) =>
      testCommands(packageScripts, set).map((args) => ["cargo", ...args].join(" "))),
  ];
  const CARGO_BUILD = /\bcargo (?:\+\S+ )?(?:build|check|clippy|run|test)\b/;
  const cargoBuilds = (commands) =>
    commands.flatMap((command) => command.split(/&&|\n/)).filter((command) => CARGO_BUILD.test(command));
  // Each Rust job's plan key, the cargo commands its steps and their package
  // scripts spell out, and the manifests those name, not what a script file they
  // start builds.
  // A step that names the matrix part or set runs once for each.
  const runsOf = (job) =>
    job.steps.flatMap(({ run = "" }) => {
      const [name, key] = /\$\{\{ matrix\.(part|set) \}\}/.exec(run) ?? [];
      return name ? job.strategy.matrix[key].map((value) => run.replaceAll(name, value)) : [run];
    });
  const rustJobs = Object.keys(RUST_JOB_SCOPES).map((key) => {
    const output = key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);
    const [name, job] = Object.entries(workflow.jobs).find(([, { if: condition }]) =>
      condition?.includes(`needs.plan.outputs.${output} ==`),
    );
    const cargo = cargoBuilds(runsOf(job).flatMap((run) => commandsOf(run)));
    const manifests = [...new Set(cargo.flatMap((command) => command.match(/--manifest-path (\S+)/)?.[1] ?? []))].sort();
    return { key, name, job, cargo, manifests };
  });

  const trackedFiles = (root) =>
    execFileSync("git", ["-C", root, "ls-files", "-z", "--cached", "--others", "--exclude-standard"], {
      env: withoutLocalGitOverrides(),
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
    })
      .split("\0")
      .filter((path) => path && existsSync(join(root, path)));
  // Test code a dependent crate is built without: test files, and top-level test
  // modules, which rustfmt closes with the next brace at the start of a line.
  const TEST_MODULE = /\/(?:tests|\w+_tests)(?:\.rs$|\/)/;
  const INLINE_TESTS = /^#\[cfg\(test\)\]\n(?:#\[.*\n)*(?:pub(?:\(\w+\))? )?mod \w+ \{\n[\s\S]*?^\}$/gm;
  // What a source file compiles in: from its own folder, or from its crate's.
  const COMPILED = /(?:\binclude(?:_str|_bytes)?!\s*\(|#\[\s*(?:cfg_attr\([^\]]*?,\s*)?path\s*=)\s*r?#*"([^"]+)"/g;
  const COMPILED_FROM_CRATE =
    /\binclude(?:_str|_bytes)?!\s*\(\s*concat!\s*\(\s*env!\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,\s*"([^"]+)"/g;
  // A file module declared at the top of its file, with the attributes right
  // above it. rustfmt indents what an inline `mod name { … }` declares, whose
  // files would sit one folder further down.
  const MODULE = /^((?:#\[[^\]\n]*\][ \t]*\n?)+)(?:pub(?:\([^)]*\))?[ \t]+)?mod[ \t]+(\w+)[ \t]*;/gm;

  // Whether a cfg predicate holds in a build with `features` turned on: true,
  // false, or null when that depends on something else, such as the target.
  function cfgHolds(predicate, features) {
    const tokens = predicate.match(/"[^"]*"|[\w-]+|[(),=]/g) ?? [];
    let at = 0;
    const next = () => {
      const name = tokens[at++];
      if (tokens[at] === "=") {
        const value = tokens[at + 1];
        at += 2;
        return name === "feature" ? features.has(value.slice(1, -1)) : null;
      }
      if (tokens[at] !== "(") return null;
      at += 1;
      const values = [];
      while (at < tokens.length && tokens[at] !== ")") {
        values.push(next());
        if (tokens[at] === ",") at += 1;
      }
      at += 1;
      if (name === "not") return values[0] === null ? null : !values[0];
      // all() is settled by one false, any() by one true.
      const settles = { all: false, any: true }[name];
      if (settles === undefined) return null;
      if (values.includes(settles)) return settles;
      return values.includes(null) ? null : !settles;
    };
    return next();
  }

  // The modules a source file declares behind a cfg that `features` rule out,
  // each as its file's path without ".rs", which is also its folder.
  function modulesLeftOut(path, source, features) {
    const parent = /\/(?:lib|main|mod)\.rs$/.test(path) ? posix.dirname(path) : path.slice(0, -".rs".length);
    return [...source.matchAll(MODULE)]
      .filter(([, attributes]) =>
        attributes.match(/#\[[^\]]*\]/g).some((attribute) => {
          const predicate = /^#\[cfg\((.*)\)\]$/.exec(attribute)?.[1];
          return predicate !== undefined && cfgHolds(predicate, features) === false;
        }),
      )
      .map(([, , name]) => `${parent}/${name}`);
  }

  // The features a build turns on in each crate of `folders`, as Cargo unifies
  // what their path dependencies ask for. `roots` are built with their default
  // features and their dev-dependencies. An optional dependency counts once a
  // feature turns it on; a crate nothing takes in is left out of the answer.
  function enabledFeatures(read, folders, roots) {
    const manifests = new Map(folders.map((folder) => [folder, parseToml(read(`${folder}/Cargo.toml`))]));
    const enabled = new Map(folders.map((folder) => [folder, new Set()]));
    const built = new Set();
    const dependencies = (folder) => {
      const manifest = manifests.get(folder);
      return [manifest, ...Object.values(manifest.target ?? {})]
        .flatMap((table) =>
          Object.entries(table).filter(
            ([key]) => key.endsWith("dependencies") && (key !== "dev-dependencies" || roots.includes(folder)),
          ),
        )
        .flatMap(([, table]) => Object.entries(table))
        .filter(([, spec]) => spec?.path)
        .map(([name, spec]) => ({ name, spec, folder: posix.normalize(posix.join(folder, spec.path)) }))
        .filter((dependency) => manifests.has(dependency.folder));
    };
    const use = ({ spec, folder }) => {
      if (spec["default-features"] !== false) enable(folder, "default");
      for (const feature of spec.features ?? []) enable(folder, feature);
      build(folder);
    };
    function build(folder) {
      if (built.has(folder)) return;
      built.add(folder);
      for (const dependency of dependencies(folder)) if (!dependency.spec.optional) use(dependency);
    }
    function enable(folder, feature) {
      if (enabled.get(folder).has(feature)) return;
      enabled.get(folder).add(feature);
      const table = manifests.get(folder).features ?? {};
      // "other", "dep:name", "name/feature" or "name?/feature".
      for (const entry of table[feature] ?? []) {
        const [, dep, name, weak, inner] = /^(dep:)?([\w-]+)(\?)?(?:\/([\w-]+))?$/.exec(entry);
        if (!dep && !inner && Object.hasOwn(table, name)) {
          enable(folder, name);
          continue;
        }
        for (const dependency of dependencies(folder).filter((dependency) => dependency.name === name)) {
          if (!weak) use(dependency);
          if (inner) enable(dependency.folder, inner);
        }
      }
    }
    for (const root of roots) {
      enable(root, "default");
      build(root);
    }
    return new Map([...enabled].filter(([folder]) => built.has(folder)));
  }

  // The repository's own files a build of `manifest` reads. Its lockfile lists
  // every crate it compiles, however the manifest names it (a target or build
  // dependency, an inherited or a patched one), the repository's own without a
  // source; the job's --locked fails on a lockfile that misses one. A crate in
  // the manifest's own folder is built with its tests, any other without, and
  // without the modules that a cfg on a feature the build leaves off removes.
  // `compiled` are the files those sources compile in (include macros, #[path]
  // modules), and the files a Rust file among them compiles in. `opened` is what
  // else a file that uses CARGO_MANIFEST_DIR names outside its crate with "..",
  // taken from the crate's folder. A path that is no tracked file is listed
  // under `unresolved` or `unresolvedOpened`.
  function repositoryInputs(root, manifest) {
    const files = trackedFiles(root);
    const read = (path) => readFileSync(join(root, path), "utf8");
    const crateFolders = new Map();
    for (const path of files.filter((path) => posix.basename(path) === "Cargo.toml")) {
      const name = parseToml(read(path)).package?.name;
      if (name) crateFolders.set(name, [...(crateFolders.get(name) ?? []), posix.dirname(path)]);
    }
    // A workspace's manifest builds every crate of its lock. A member's
    // manifest builds that crate and its path dependencies, with the lock of
    // the workspace above it.
    const workspace = posix.dirname(manifest);
    let lockFolder = workspace;
    while (!files.includes(posix.join(lockFolder, "Cargo.lock"))) lockFolder = posix.dirname(lockFolder);
    const lock = posix.join(lockFolder, "Cargo.lock");
    const pathClosure = (start) => {
      const reached = [start];
      for (const folder of reached) {
        const tables = Object.entries(parseToml(read(`${folder}/Cargo.toml`)));
        const dependencies = tables.flatMap(([key, table]) =>
          key === "target"
            ? Object.values(table).flatMap((platform) => Object.entries(platform).filter(([name]) => name.endsWith("dependencies")).map(([, deps]) => deps))
            : key.endsWith("dependencies") ? [table] : []);
        for (const deps of dependencies) {
          for (const dependency of Object.values(deps)) {
            const target = dependency?.path && posix.normalize(posix.join(folder, dependency.path));
            if (target && !reached.includes(target)) reached.push(target);
          }
        }
      }
      return reached;
    };
    const folders = lockFolder === workspace
      ? parseToml(read(lock))
        .package.filter((entry) => !entry.source)
        .map(({ name }) => {
          expect(crateFolders.get(name), `the folder of crate ${name}`).toHaveLength(1);
          return crateFolders.get(name)[0];
        })
      : [...enabledFeatures(read, pathClosure(workspace), [workspace]).keys()];
    const found = { crates: folders, inputs: [lock], compiled: [], opened: [], unresolved: [], unresolvedOpened: [] };
    const roots = folders.filter((folder) => folder === workspace || folder.startsWith(`${workspace}/`));
    const features = enabledFeatures(read, folders, roots);
    for (const folder of folders) {
      const own = roots.includes(folder);
      // A crate inside another one's folder is listed by itself.
      const nested = [...crateFolders.values()].flat().filter((other) => other.startsWith(`${folder}/`));
      const crateSources = files.filter(
        (path) =>
          path.startsWith(`${folder}/`) &&
          path.endsWith(".rs") &&
          !nested.some((other) => path.startsWith(`${other}/`)) &&
          (own || path === `${folder}/build.rs` || (path.startsWith(`${folder}/src/`) && !TEST_MODULE.test(path))),
      );
      // A linked crate is built without the modules its features leave out.
      const leftOut = own
        ? []
        : crateSources.flatMap((path) => modulesLeftOut(path, read(path), features.get(folder)));
      const sources = crateSources.filter(
        (path) => !leftOut.some((module) => path === `${module}.rs` || path.startsWith(`${module}/`)),
      );
      found.inputs.push(`${folder}/Cargo.toml`, ...sources);
      // A crate that inherits settings reads its workspace's manifest too.
      if (/\bworkspace\s*=\s*true\b/.test(read(`${folder}/Cargo.toml`))) {
        let above = posix.dirname(folder);
        while (above !== "." && !(files.includes(`${above}/Cargo.toml`) && "workspace" in parseToml(read(`${above}/Cargo.toml`)))) {
          above = posix.dirname(above);
        }
        found.inputs.push(posix.join(above, "Cargo.toml"));
      }
      const scanned = [...sources];
      for (const path of scanned) {
        const source = own ? read(path) : read(path).replace(INLINE_TESTS, "");
        const sort = (target, known, unknown) => {
          if (files.includes(target)) known.push(target);
          // A missing file of the crate itself fails its build, or is only the
          // text of a source file the crate generates.
          else if (!target.startsWith(`${folder}/`)) unknown.push(`${path}: ${target}`);
        };
        const relativeInputs = [...source.matchAll(COMPILED)].flatMap(([expression, part]) => {
          const target = posix.join(posix.dirname(path), part);
          // On an inline module, #[path] names the folder of its children.
          // Cover every Rust source there, including target-specific modules.
          if (expression.startsWith("#[") && !target.startsWith(`${folder}/`) && !files.includes(target)) {
            const children = files.filter((file) => file.startsWith(`${target}/`) && file.endsWith(".rs"));
            if (children.length) return children;
          }
          return [target];
        });
        for (const target of [
          ...relativeInputs,
          ...[...source.matchAll(COMPILED_FROM_CRATE)].map(([, target]) => posix.join(folder, target)),
        ]) {
          sort(target, found.compiled, found.unresolved);
          if (target.endsWith(".rs") && files.includes(target) && !scanned.includes(target)) scanned.push(target);
        }
        if (!source.includes("CARGO_MANIFEST_DIR")) continue;
        const rest = source.replaceAll(COMPILED, "").replaceAll(COMPILED_FROM_CRATE, "");
        for (const [, part] of rest.matchAll(/"((?:[^"\n]*\/)?\.\.(?:\/[^"\n]*)?)"/g)) {
          // A formatted path starts wherever its arguments say.
          const target = part.includes("{") ? part : posix.join(folder, part);
          if (!target.startsWith(`${folder}/`)) sort(target, found.opened, found.unresolvedOpened);
        }
        if (/CARGO_MANIFEST_DIR"\s*\)[^;]*\.parent\(\)/.test(rest)) {
          found.unresolvedOpened.push(`${path}: ${posix.dirname(folder)}`);
        }
      }
    }
    return found;
  }
  const unselected = (key, paths) =>
    [...new Set(paths)].filter(
      (path) => !RUST_JOB_SCOPES[key].some((scope) => classifyChangedPaths([path]).includes(scope)),
    );

  it.each(rustJobs)("runs $name for a change in any crate it builds or any file those crates compile in", ({ key, manifests }) => {
    expect(manifests.length).toBeGreaterThan(0);
    for (const manifest of manifests) {
      const { inputs, compiled, unresolved } = repositoryInputs(repositoryRoot, manifest);
      expect(inputs.length).toBeGreaterThan(2);
      expect(unresolved).toEqual([]);
      // A path listed here is an input of the job that scripts/lib/push-gate-scope.mjs
      // gives none of the job's scopes: a change there would skip the job.
      expect(unselected(key, [...inputs, ...compiled]), manifest).toEqual([]);
    }
  });

  it("knows which crates each job builds", () => {
    const crates = Object.fromEntries(
      rustJobs.map(({ key, manifests }) => [
        key,
        manifests.flatMap((manifest) => repositoryInputs(repositoryRoot, manifest).crates),
      ]),
    );
    expect(crates.runSharedProtocolChecks).toContain("crates/dure-relay");
    expect(crates.runHmuxChecks).toContain("crates/dure-hub-protocol");
    expect(crates.runAppChecks).toContain("hmux/crates/hmux-local-platform");
    expect(crates.runDesktopChecks).toContain("crates/dure-hub-client");
    expect(crates.runRelayChecks).toContain("crates/dure-hub-protocol");
    expect(crates.runSamplerChecks).toContain("crates/hebbian-process-sampler/agent-provider");
    expect(crates.runSamplerChecks).not.toContain("crates/hebbian-bounded-process");
    // The desktop job's macOS step builds the sampler's workspace with its tests.
    expect(rustJobs.find(({ key }) => key === "runDesktopChecks").manifests).toContain(
      "crates/hebbian-process-sampler/Cargo.toml",
    );
  });

  it("runs the shared protocol job for every file its crates open while they run, too", () => {
    const { key, manifests } = rustJobs.find(({ name }) => name === "shared-protocol");
    for (const manifest of manifests) {
      const { opened, unresolvedOpened } = repositoryInputs(repositoryRoot, manifest);
      // A path listed here leaves its crate's folder without naming one file.
      // Name the file in a single join, so this test can check it.
      expect(unresolvedOpened).toEqual([]);
      expect(unselected(key, opened)).toEqual([]);
    }
  });

  it("builds only from the manifests and lockfiles those inputs are read from", () => {
    for (const { name, job, cargo } of rustJobs) {
      expect(cargo.length, name).toBeGreaterThan(0);
      for (const command of cargo) {
        expect(command, name).toMatch(/ --manifest-path \S+/);
        expect(command, name).toContain(" --locked ");
      }
      for (const step of job.steps) expect(step["working-directory"], name).toBeUndefined();
    }
  });

  it("reads every cargo command of a step, on one line or several, and of the scripts it runs", () => {
    expect(
      cargoBuilds([
        "cargo test --manifest-path a/Cargo.toml && cargo clippy --manifest-path b/Cargo.toml",
        "echo first\ncargo +1.85.0 build --manifest-path c/Cargo.toml\ncargo fmt --manifest-path d/Cargo.toml\n",
      ]).map((command) => command.match(/(\w)\/Cargo/)[1]),
    ).toEqual(["a", "b", "c"]);
    const called = commandsOf("corepack pnpm run relay:verify");
    expect(called).toContain(packageScripts["relay:verify"]);
    expect(called).toContain(packageScripts["relay:test"]);
  });

  it("would notice a crate or a file added from elsewhere in the repository", () => {
    const { cwd, write } = repositoryFixture();
    const crate = (folder, name, rest = "") => {
      write(`${folder}/Cargo.toml`, `[package]\nname = "${name}"\n${rest}`);
      write(`${folder}/src/lib.rs`, "");
    };
    crate("crates/dure-hub-client", "dure-hub-client", '[target."cfg(unix)".build-dependencies]\nnew = { path = "../new" }\n');
    crate("crates/new", "new");
    crate("crates/new/inner", "inner");
    crate("crates/unrelated", "unrelated");
    // The job builds a linked crate without its tests.
    write("crates/new/tests/support.rs", 'include!("../../unrelated/src/lib.rs");\n');
    write("crates/new/src/wire_tests.rs", 'include!("../../unrelated/src/lib.rs");\n');
    write(
      "crates/new/src/lib.rs",
      '#[cfg(test)]\nmod tests {\n    include!("../../unrelated/src/lib.rs");\n}\ninclude!("../../elsewhere/linked.rs");\n' +
        'const C: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../elsewhere/crate.txt"));\n' +
        '#[cfg_attr(unix, path = "../../elsewhere/unix.rs")]\nmod os;\n' +
        // Modules behind features: only those the build turns on count.
        '#[cfg(feature = "local")]\nmod local;\n#[cfg(all(unix, feature = "wire"))]\n#[allow(dead_code)]\npub(crate) mod wire;\n' +
        '#[cfg(not(feature = "wire"))] mod legacy;\n' +
        // An inline module's own modules sit in its folder, which this test
        // leaves to the files themselves.
        'mod inline {\n    #[cfg(feature = "local")]\n    mod wire;\n}\n',
    );
    write("crates/new/src/local.rs", 'mod platform;\ninclude!("../../elsewhere/local.rs");\n');
    for (const path of ["crates/new/src/local/platform.rs", "crates/new/src/wire.rs", "crates/new/src/legacy.rs", "crates/elsewhere/local.rs"]) {
      write(path, "");
    }
    write("crates/elsewhere/linked.rs", 'const D: &str = include_str!("further/d.txt");\n');
    write("crates/Cargo.toml", "[workspace]\n");
    write(
      "crates/new/Cargo.toml",
      '[package]\nname = "new"\nedition.workspace = true\n[features]\ndefault = ["wire"]\nwire = []\nlocal = []\n',
    );
    write("crates/new/build.rs", 'include!("../elsewhere/build.rs");\n');
    write(
      "crates/dure-hub-client/Cargo.lock",
      '[[package]]\nname = "dure-hub-client"\n[[package]]\nname = "new"\n[[package]]\nname = "serde"\nsource = "registry"\n',
    );
    const vectors = "crates/dure-hub-client/tests/vectors.rs";
    write(
      vectors,
      'const A: &str = include_str!("../../elsewhere/testdata/a.json");\n' +
        'fn b() { std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../elsewhere/b.json"); }\n' +
        '#[path = "../../elsewhere/support.rs"]\nmod support;\n' +
        '#[path = "../../elsewhere/driver"]\nmod driver { mod native; }\n' +
        'const OWN: &str = include_str!("own.json");\n' +
        'fn own() { std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/own.json"); }\n',
    );
    for (const path of ["testdata/a.json", "b.json", "support.rs", "build.rs", "crate.txt", "unix.rs", "further/d.txt"]) {
      write(`crates/elsewhere/${path}`);
    }
    write("crates/dure-hub-client/tests/own.json");
    write("crates/elsewhere/driver/native.rs", "mod platform;");
    write("crates/elsewhere/driver/native/platform.rs", "");
    const inputs = () => repositoryInputs(cwd, "crates/dure-hub-client/Cargo.toml");
    expect(inputs()).toEqual({
      crates: ["crates/dure-hub-client", "crates/new"],
      inputs: [
        "crates/dure-hub-client/Cargo.lock",
        "crates/dure-hub-client/Cargo.toml",
        "crates/dure-hub-client/src/lib.rs",
        vectors,
        "crates/new/Cargo.toml",
        "crates/new/build.rs",
        "crates/new/src/lib.rs",
        "crates/new/src/wire.rs",
        "crates/Cargo.toml",
      ],
      compiled: [
        "crates/elsewhere/testdata/a.json",
        "crates/elsewhere/support.rs",
        "crates/elsewhere/driver/native.rs",
        "crates/elsewhere/driver/native/platform.rs",
        "crates/dure-hub-client/tests/own.json",
        "crates/elsewhere/build.rs",
        "crates/elsewhere/linked.rs",
        "crates/elsewhere/unix.rs",
        "crates/elsewhere/crate.txt",
        "crates/elsewhere/further/d.txt",
      ],
      opened: ["crates/elsewhere/b.json"],
      unresolved: [],
      unresolvedOpened: [],
    });
    // Each of these reaches files this test could not name.
    for (const [list, source] of [
      ["unresolvedOpened", 'fn a() { Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join("crates/elsewhere/b.json"); }'],
      ["unresolvedOpened", 'fn a() { let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."); root.join("README.md"); }'],
      ["unresolvedOpened", 'fn a() { Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("elsewhere/b.json"); }'],
      ["unresolvedOpened", 'fn a() { Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("../../elsewhere/b.json"); }'],
      ["unresolvedOpened", 'fn a() { let root = env!("CARGO_MANIFEST_DIR"); format!("{root}/../elsewhere/b.json"); }'],
      ["unresolved", 'include!("../../elsewhere/not-tracked.rs");'],
      ["unresolved", '#[path = "../../elsewhere/missing"] mod driver { mod native; }'],
      ["unresolved", 'include!("../../elsewhere/driver");'],
      ["unresolved", 'const A: &str = include_str!(r"../../elsewhere/not-tracked.txt");'],
    ]) {
      write(vectors, source);
      expect(inputs()[list], source).toHaveLength(1);
    }
    // A feature the build's own crate turns on in the linked one, which leaves
    // its defaults off.
    write(
      "crates/dure-hub-client/Cargo.toml",
      '[package]\nname = "dure-hub-client"\n[features]\ndefault = ["new/local"]\n' +
        '[target."cfg(unix)".build-dependencies]\nnew = { path = "../new", default-features = false }\n',
    );
    const local = inputs();
    expect(local.inputs.filter((path) => path.startsWith("crates/new/src/"))).toEqual([
      "crates/new/src/legacy.rs",
      "crates/new/src/lib.rs",
      "crates/new/src/local.rs",
      "crates/new/src/local/platform.rs",
    ]);
    expect(local.compiled).toContain("crates/elsewhere/local.rs");
    // A folder the classifier knows, but not as an input of this job.
    expect(
      unselected("runSharedProtocolChecks", ["crates/dure-feedback-intake/src/lib.rs", "crates/dure-relay/src/lib.rs"]),
    ).toEqual(["crates/dure-feedback-intake/src/lib.rs"]);
  });
});

describe("script test CI coverage", () => {
  it("covers every script test file in exactly one job", () => {
    // Find all script test files
    function findTestFiles(dir) {
      const results = [];
      const fullDir = join(repositoryRoot, dir);
      try {
        const entries = readdirSync(fullDir);
        for (const entry of entries) {
          const fullPath = join(fullDir, entry);
          const relativePath = join(dir, entry);
          try {
            const stat = statSync(fullPath);
            if (stat.isDirectory()) {
              results.push(...findTestFiles(relativePath));
            } else if (entry.endsWith(".test.mjs")) {
              results.push(relativePath);
            }
          } catch {}
        }
      } catch {}
      return results;
    }

    // Tests outside scripts/ run only when a script test project lists them.
    const allScriptTests = [
      ...new Set([
        ...findTestFiles("scripts"),
        ...NODE_TEST_PATHS,
        ...DEADLINE_SENSITIVE_PROCESS_TEST_PATHS,
        ...PROCESS_FIXTURE_TEST_PATHS,
      ]),
    ];

    const own = new Set(Object.values(SCRIPT_TEST_GROUPS).flat());
    const covered = [
      // The vitest job runs its projects: every file that no other project lists, and the slow ones.
      ...allScriptTests.filter((path) => workflow.jobs["scripts-vitest"].strategy.matrix.project.includes(scriptTestProjectForPath(path))),
      ...Object.values(SCRIPT_TEST_GROUPS).flat(),
    ];
    expect(covered.toSorted()).toEqual(allScriptTests.toSorted());
    expect(own.size).toBeGreaterThan(30);
    // A group without a job would never run, and a job without a group fails.
    expect(workflow.jobs["scripts-grouped"].strategy).toEqual({
      "fail-fast": false,
      matrix: { group: Object.keys(SCRIPT_TEST_GROUPS) },
    });
  });

  it.each(["scripts-vitest", "scripts-grouped"])(
    "runs %s only as the isolated user that one helper prepares",
    (name) => {
      const runs = workflow.jobs[name].steps.map((step) => step.run ?? "");
      const prepare = runs.indexOf("sh scripts/ci-script-test-user.sh prepare");
      expect(prepare, name).toBeGreaterThan(-1);
      expect(runs.slice(0, prepare).join("\n")).not.toMatch(/ci-script-test-user|sudo --user/);
      for (const run of runs.slice(prepare + 1)) {
        // The group runner starts every file through the same helper.
        expect(run).toMatch(/^(?:sh scripts\/ci-script-test-user\.sh run \S|node scripts\/ci-script-test-group\.mjs "\$GROUP"$)/);
      }
    },
  );

  it("gives the group's name to its runner, and enough time for its slowest files", () => {
    const job = workflow.jobs["scripts-grouped"];
    expect(job.name).toBe("Script checks (${{ matrix.group }})");
    const test = job.steps.at(-1);
    expect(test.env).toEqual({ GROUP: "${{ matrix.group }}" });
    const prepare = job.steps.find((step) => step.run?.endsWith("ci-script-test-user.sh prepare"));
    // Each file has its own limit; three that reach it still leave a result.
    expect(prepare["timeout-minutes"]).toBe(10);
    expect(job["timeout-minutes"]).toBeGreaterThanOrEqual(10 + 3 * 10);
  });

  it("bounds the vitest job's tests by themselves, never by their setup", () => {
    const job = workflow.jobs["scripts-vitest"];
    const test = job.steps.at(-1);
    expect(job.strategy.matrix).toEqual({ project: ["scripts", "scripts-slow"] });
    expect(test.if).toBeUndefined();
    expect(test.run).toBe("sh scripts/ci-script-test-user.sh run corepack pnpm exec vitest run --project ${{ matrix.project }}");
    // One part parses the modules that no test imports.
    expect(job.steps.filter((step) => step.run?.endsWith("--syntax-only")).map((step) => step.if)).toEqual(["matrix.project == 'scripts'"]);
    // The tests keep the job's former bound. Every setup step that downloads
    // has its own, and the job bound leaves room for all of them, so slow
    // provisioning cannot spend the tests' time.
    expect(test["timeout-minutes"]).toBe(15);
    const downloads = job.steps.filter((step) =>
      /apt-get|ci-script-test-user\.sh prepare/.test(step.run ?? ""),
    );
    expect(downloads.length).toBeGreaterThan(0);
    for (const step of downloads) expect(step["timeout-minutes"], step.name).toBeGreaterThan(0);
    const bounded = job.steps.reduce((total, step) => total + (step["timeout-minutes"] ?? 0), 0);
    expect(job["timeout-minutes"]).toBeGreaterThan(bounded);
  });

  it("refreshes apt before installing a missing sshd even with zsh cached", () => {
    const setup = workflow.jobs["scripts-vitest"].steps.map((step) => step.run).join("\n");
    expect(setup).toMatch(/if \[ ! -x \/usr\/sbin\/sshd \]; then\s+sh scripts\/ci-apt-update\.sh\s+sudo apt-get install -y --no-install-recommends openssh-server\s+fi/);
  });

  it("keeps the apt mirror out of the grouped script jobs", () => {
    expect(workflow.jobs["scripts-grouped"].steps.map((step) => step.run ?? "").join("\n")).not.toMatch(
      /apt-get|ci-apt-update/,
    );
  });

  it("updates apt only from the Ubuntu archive, which a third-party repository's 403 can't fail", () => {
    // packages.microsoft.com answered 403 on some runners and failed whole jobs
    // (#1598). scripts/ci-apt-update.sh leaves such repositories out.
    const workflows = readdirSync(resolve(repositoryRoot, ".github/workflows")).filter((name) => /\.ya?ml$/.test(name));
    for (const name of workflows) {
      const text = readFileSync(resolve(repositoryRoot, ".github/workflows", name), "utf8");
      const direct = text.split("\n").filter((line) => /apt-get\b[^\n]*\bupdate\b/.test(line));
      // A build of a commit from before the script falls back to a full update.
      expect(
        direct.filter((line) => !line.includes("if [ -f scripts/ci-apt-update.sh ]; then sh scripts/ci-apt-update.sh; else")),
        name,
      ).toEqual([]);
    }
    const install = readFileSync(resolve(repositoryRoot, "scripts/ci-install-tauri-libraries.sh"), "utf8");
    expect(install).toContain('sh "$(dirname "$0")/ci-apt-update.sh"');
    expect(install).not.toMatch(/apt-get[^\n]*\bupdate\b/);
  });
});
