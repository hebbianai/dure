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
    const builds = (github) => evaluate(workflow.jobs["give-way"].if, { github: { event: {}, ...github } });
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
    // GitHub skips every job below a skipped one, however far below, so the build
    // needs the job that gives way with no condition of its own, and that job
    // runs for every build: only its steps look at the event.
    expect(workflow.jobs.packages.needs).toBe("give-way");
    expect(workflow.jobs.packages.if).toBeUndefined();
    expect(workflow.jobs["give-way"].if).toBe(
      "${{ github.event.action != 'closed' && (github.event_name != 'schedule' || github.repository == 'hebbianai/dure') }}",
    );
  });

  it("gives way on a pull request while main or release work waits for a hosted Linux machine, and never fails for it (#2866)", () => {
    const giveWay = workflow.jobs["give-way"];
    const gives = (github, vars = {}) => evaluate(giveWay.env.GIVE_WAY, { github: { event: {}, repository, ...github }, vars });
    expect(gives({ event_name: "pull_request" })).toBe(true);
    expect(gives({ event_name: "pull_request" }, { PULL_REQUESTS_GIVE_WAY: "off" })).toBe(false);
    for (const event_name of ["schedule", "workflow_dispatch"]) expect(gives({ event_name }), event_name).toBe(false);
    // Every other run only passes through it.
    for (const step of giveWay.steps) expect(step.if, step.name ?? step.uses).toBe("env.GIVE_WAY == 'true'");
    expect(giveWay["runs-on"]).toBe("ubuntu-24.04");
    expect(giveWay.permissions).toEqual({ contents: "read", actions: "read" });
    const step = giveWay.steps.at(-1);
    expect(step).toMatchObject({ "continue-on-error": true, env: { GH_TOKEN: "${{ github.token }}" }, run: "node scripts/pull-request-turn.mjs" });
    // The step ends 15 minutes after the run started; the job has room for its setup.
    expect(giveWay["timeout-minutes"]).toBeGreaterThanOrEqual(step["timeout-minutes"] + 5);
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
