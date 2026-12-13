import { readdirSync, readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

// Each pull request keeps one run of each workflow in flight: a newer update
// cancels the older run. No other run in progress is ever cancelled by a newer
// one through its concurrency group, so a push to main, a dispatch, a release or
// a schedule always finishes (#836). Runs of replaced merge queue entries are
// cancelled by a workflow of their own (merge-queue-cleanup.test.mjs).
const directory = new URL("../.github/workflows/", import.meta.url);
const workflows = readdirSync(directory)
  .filter((file) => file.endsWith(".yml"))
  .map((file) => [file, parse(readFileSync(new URL(file, directory), "utf8"))]);

// GitHub expressions read a missing property as null.
const evaluate = (source, github) =>
  runInNewContext(String(source).replace(/([\w\]])\.(?=[A-Za-z_])/g, "$1?."), { github });
const group = (concurrency, github) =>
  String(concurrency.group).replace(/\$\{\{(.*?)\}\}/g, (_, source) => String(evaluate(source, github)));
const cancels = (concurrency, github) => {
  const value = concurrency["cancel-in-progress"];
  if (value === undefined || typeof value === "boolean") return value === true;
  return evaluate(String(value).replace(/^\$\{\{\s*|\s*\}\}$/g, ""), github) === true;
};

let nextRunId = 1000;
const pullRequestRun = (number) => ({
  event_name: "pull_request",
  event: { pull_request: { number } },
  ref_name: `${number}/merge`,
  run_id: String((nextRunId += 1)),
  run_attempt: "1",
});
const otherRun = (eventName) => ({
  event_name: eventName,
  event: {},
  ref_name: "main",
  run_id: String((nextRunId += 1)),
  run_attempt: "1",
});

// Without types, GitHub starts a workflow for opened, reopened and synchronize.
const runsOnUpdates = ([, workflow]) =>
  workflow.on?.pull_request && (workflow.on.pull_request.types ?? ["synchronize"]).includes("synchronize");

describe("CI workflow concurrency", () => {
  it.each(workflows.filter(runsOnUpdates))(
    "%s keeps one run in flight per pull request, and a newer update cancels the older one",
    (file, workflow) => {
      const { concurrency } = workflow;
      expect(concurrency, file).toBeDefined();
      expect(group(concurrency, pullRequestRun(7))).toBe(group(concurrency, pullRequestRun(7)));
      expect(group(concurrency, pullRequestRun(7))).not.toBe(group(concurrency, pullRequestRun(8)));
      expect(cancels(concurrency, pullRequestRun(7))).toBe(true);
    },
  );

  it.each(
    workflows.flatMap(([file, workflow]) =>
      Object.keys(workflow.on ?? {})
        // A called workflow runs under its caller's concurrency.
        .filter((event) => !["pull_request", "workflow_call"].includes(event))
        .map((event) => [file, event, workflow]),
    ),
  )("%s never cancels a %s run in progress", (file, event, workflow) => {
    if (!workflow.concurrency) return;
    expect(cancels(workflow.concurrency, otherRun(event))).toBe(false);
  });

  it("finds every workflow pull requests run", () => {
    expect(workflows.filter(runsOnUpdates).map(([file]) => file).sort()).toEqual([
      "dependabot-cargo-lockfiles.yml",
      "linux-desktop.yml",
      "public-repository.yml",
      "windows-desktop.yml",
    ]);
  });

  it("never cuts off the restart of urgent checks, which has already cancelled them", () => {
    const others = workflows.filter((entry) => entry[1].on?.pull_request && !runsOnUpdates(entry));
    expect(others.map(([file]) => file)).toEqual(["urgent-pull-request.yml"]);
    const [, { concurrency, jobs }] = others[0];
    expect([concurrency, ...Object.values(jobs).map((job) => job.concurrency)]).toEqual([undefined, undefined, undefined]);
  });
});
