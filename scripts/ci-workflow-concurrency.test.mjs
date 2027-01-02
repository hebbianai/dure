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
  runInNewContext(String(source).replace(/([\w\]])\.(?=[A-Za-z_])/g, "$1?."), { github, inputs: {} });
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

describe("CI workflow concurrency", () => {
  it.each(workflows.filter(([, workflow]) => workflow.on?.pull_request))(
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
    expect(workflows.filter(([, workflow]) => workflow.on?.pull_request).map(([file]) => file).sort()).toEqual([
      "dependabot-cargo-lockfiles.yml",
      "linux-desktop.yml",
      "macos-shared-app.yml",
      "public-repository.yml",
      "windows-desktop.yml",
    ]);
  });
});

describe("CI workflow events", () => {
  it.each(workflows)("%s waits for no event that GitHub blocks on a public repository", (file, { on }) => {
    // Such a workflow never starts and leaves a red run for every event.
    const events = typeof on === "string" ? [on] : Array.isArray(on) ? on : Object.keys(on ?? {});
    expect(events, file).not.toContain("pull_request_target");
  });
});
