import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

const workflow = (file) => parse(readFileSync(new URL(`../.github/workflows/${file}`, import.meta.url), "utf8"));
const nightly = workflow("full-verification-of-main.yml");
const release = workflow("release.yml");
const repository = "hebbianai/dure";

// GitHub expressions read a missing property as null.
const evaluate = (expression, context) =>
  runInNewContext(
    String(expression).trim().replace(/^\$\{\{\s*|\s*\}\}$/g, "").replace(/([\w\]])\.(?=[A-Za-z_])/g, "$1?."),
    { always: () => true, needs: {}, ...context },
  );
const fill = (text, context) => text.replace(/\$\{\{.*?\}\}/gs, (expression) => evaluate(expression, context));

describe("the nightly full verification of main", () => {
  it("runs every night and on request, in this repository", () => {
    expect(nightly.on.schedule).toEqual([{ cron: "23 14 * * *" }]);
    expect(Object.keys(nightly.on).sort()).toEqual(["schedule", "workflow_dispatch"]);
    const starts = (github) => evaluate(nightly.jobs["macos-turn"].if, { github });
    expect(starts({ event_name: "schedule", repository })).toBe(true);
    expect(starts({ event_name: "workflow_dispatch", repository: "someone/dure" })).toBe(true);
    expect(starts({ event_name: "schedule", repository: "someone/dure" })).toBe(false);
  });

  it("verifies its own commit with the release's steps, all but the two about signing", () => {
    const released = release.jobs.verification;
    const { verification } = nightly.jobs;
    const signing = ["Require the hosted signing certificate", "Check the keychain entitlement switch"];
    expect(released.steps.filter(({ name }) => signing.includes(name)).map(({ name }) => name)).toEqual(signing);
    const expected = released.steps.filter(({ name }) => !signing.includes(name)).map((step) => {
      if (step.uses?.startsWith("actions/checkout@")) {
        // Without a ref the checkout is the run's own commit.
        const { ref, ...rest } = step.with;
        expect(ref).toBe("${{ needs.source.outputs.source_sha }}");
        return { ...step, with: rest };
      }
      return step.run === "corepack pnpm verify:release" ? { ...step, id: "verify" } : step;
    });
    expect(verification.steps).toEqual(expected);
    expect(verification.steps.filter(({ id }) => id === "verify")).toHaveLength(1);
    expect(verification["runs-on"]).toBe(released["runs-on"]);
    expect(verification.env).toEqual(released.env);
  });

  it("has no secret, no release environment and nothing it could publish with", () => {
    expect(nightly.permissions).toEqual({ contents: "read" });
    expect(nightly.jobs.verification).not.toHaveProperty("permissions");
    expect(nightly.jobs.verification).not.toHaveProperty("environment");
    expect(JSON.stringify(nightly)).not.toMatch(/secrets[.:]/);
  });

  it("keeps a failed check apart from a night that did not finish", () => {
    const { report, verification } = nightly.jobs;
    expect(verification.outputs.checks).toBe("${{ steps.verify.outcome }}");
    expect(report).toMatchObject({
      needs: "verification",
      permissions: { contents: "read", issues: "write" },
      uses: "./.github/workflows/report-failed-night.yml",
    });
    const github = { event_name: "schedule", repository, server_url: "https://github.com", run_id: 7, sha: "abc" };
    const night = (result, checks) => ({ github, needs: { verification: { result, outputs: { checks } } } });
    const told = (context) => ({
      reports: evaluate(report.if, context),
      title: fill(report.with.title, context),
      body: fill(report.with.body, context),
    });

    const failed = told(night("failure", "failure"));
    expect(failed).toMatchObject({ reports: true, title: "The nightly full verification of main failed" });
    expect(failed.body).toContain("/actions/runs/7) of abc has a failed check");
    // A failed download, a cancelled run, a run out of time and no turn at all.
    for (const context of [night("failure", "skipped"), night("cancelled", "cancelled"), night("skipped", "")]) {
      const unfinished = told(context);
      expect(unfinished).toMatchObject({ reports: true, title: "The nightly full verification of main did not finish" });
      expect(unfinished.body).toContain("says nothing about main");
      expect(unfinished.body).not.toContain("failed check");
    }
    expect(evaluate(report.if, night("success", "success"))).toBe(false);
    const other = (changes) => evaluate(report.if, { ...night("failure", "failure"), github: { ...github, ...changes } });
    expect(other({ event_name: "workflow_dispatch" })).toBe(false);
    expect(other({ repository: "someone/dure" })).toBe(false);
  });
});
