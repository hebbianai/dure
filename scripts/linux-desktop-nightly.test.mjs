import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

const repositoryRoot = resolve(import.meta.dirname, "..");
const workflow = parse(readFileSync(resolve(repositoryRoot, ".github/workflows/linux-desktop.yml"), "utf8"));
const repository = "hebbianai/dure";
// Evaluates a GitHub expression as JavaScript, with its status functions.
const evaluate = (source, context) =>
  runInNewContext(String(source).replace(/^\$\{\{\s*|\s*\}\}$/g, ""), { always: () => true, ...context });

describe("the nightly Linux package build of main (#2269)", () => {
  it("builds main every night in this repository, and on pull requests and request as before", () => {
    expect(workflow.on.schedule).toEqual([{ cron: "37 19 * * *" }]);
    expect(Object.keys(workflow.on).sort()).toEqual(["pull_request", "schedule", "workflow_dispatch"]);
    const builds = (github) => evaluate(workflow.jobs.packages.if, { github: { event: {}, ...github } });
    expect(builds({ event_name: "schedule", repository })).toBe(true);
    expect(builds({ event_name: "schedule", repository: "someone/dure" })).toBe(false);
    for (const event_name of ["pull_request", "workflow_dispatch"]) {
      expect(builds({ event_name, repository: "someone/dure" }), event_name).toBe(true);
    }
    // A closed pull request's run only cancels the one still going (public-ci.test.mjs).
    expect(builds({ event_name: "pull_request", event: { action: "closed" }, repository })).toBe(false);
    // A scheduled run builds the commit it runs on: main's newest.
    expect(workflow.jobs.packages.with.ref).toBe("${{ inputs.ref || github.sha }}");
    // Its jobs run on hosted Linux alone, so it waits for no hosted macOS turn.
    expect(workflow.jobs).not.toHaveProperty("macos-turn");
    expect(workflow.jobs.packages.needs).toBeUndefined();
  });

  it("keeps one issue open while a night fails to build or start the packages", () => {
    const { report } = workflow.jobs;
    expect(report).toMatchObject({
      needs: "packages",
      permissions: { contents: "read", issues: "write" },
      uses: "./.github/workflows/report-failed-night.yml",
    });
    // GitHub adds success() to a condition without a status function, so without
    // always() a failed or skipped night would never report.
    expect(report.if).toMatch(/^\$\{\{\s*always\(\) && /);
    expect(report.with.title).toBe("The nightly Linux package build of main failed");
    expect(report.with.body).toContain("/actions/runs/${{ github.run_id }}");
    expect(report.with.body).toContain(".github/workflows/linux-desktop.yml");
    const reports = (github, result) =>
      evaluate(report.if, { github: { repository, ...github }, needs: { packages: { result } } });
    for (const result of ["failure", "cancelled", "skipped"]) {
      expect(reports({ event_name: "schedule" }, result), result).toBe(true);
    }
    expect(reports({ event_name: "schedule" }, "success")).toBe(false);
    for (const event_name of ["pull_request", "workflow_dispatch"]) {
      expect(reports({ event_name }, "failure"), event_name).toBe(false);
    }
    expect(reports({ event_name: "schedule", repository: "someone/dure" }, "failure")).toBe(false);
  });
});
