import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

const directory = new URL("../.github/workflows/", import.meta.url);
const condition = "vars.QUEUE_RUNNERS == 'self' && github.repository == 'hebbianai/dure' && github.event_name == 'merge_group'";
const route = "${{ " + condition + " && 'dure-queue-v3' || 'ubuntu-24.04' }}";
const lightRoute = "${{ " + condition + " && 'dure-queue-light' || 'ubuntu-24.04' }}";
const scriptsRoute = "${{ " + condition + " && (matrix.project == 'scripts-slow' && 'dure-queue-light' || 'dure-queue-v3') || 'ubuntu-24.04' }}";
const lightJobs = new Set([
  "public-repository.yml:plan",
  "public-repository.yml:documentation",
  "public-repository.yml:store-steps",
  "public-repository.yml:scripts-grouped",
  "public-repository.yml:public-repository",
  "dependency-advisories.yml:audit",
]);
const appRoute = "${{ " + condition + " && (matrix.part == 'control-plane' && 'dure-queue-large' || 'dure-queue-v3') || 'ubuntu-24.04' }}";
const matrixRoute = "${{ matrix.os == 'ubuntu-24.04' && " + condition + " && 'dure-queue-v3' || matrix.os }}";
const hosted = (value) => typeof value === "string" && /^(ubuntu|macos|windows)-[\d.]+(?:-arm)?$/.test(value);
const workflows = Object.fromEntries(readdirSync(directory).filter((name) => /\.ya?ml$/.test(name)).map((name) =>
  [name, parse(readFileSync(new URL(name, directory), "utf8"))]));
const app = workflows["public-repository.yml"].jobs.app;

describe("queue runner admission in every workflow", () => {
  it("limits light routing to the measured script variants", () => {
    expect(workflows["public-repository.yml"].jobs["scripts-grouped"].strategy.matrix.group)
      .toEqual(["frontend authority", "launch and processes", "app deploy", "deadlines"]);
    expect(runInNewContext(scriptsRoute.slice(3, -2), {
      github: { repository: "hebbianai/dure", event_name: "merge_group" },
      vars: { QUEUE_RUNNERS: "self" }, matrix: { project: "unmeasured" },
    })).toBe("dure-queue-v3");
  });

  it("never registers Rust cache cleanup against a persistent runner's toolchain", () => {
    let checked = 0;
    for (const [file, workflow] of Object.entries(workflows)) {
      for (const [name, job] of Object.entries(workflow.jobs)) {
        if (!String(job["runs-on"]).includes("dure-queue")) continue;
        for (const step of job.steps ?? []) {
          if (!step.uses?.startsWith("Swatinem/rust-cache@")) continue;
          // The action snapshots existing cargo/bin files, then deletes them
          // in its post step. On a persistent runner that includes rustup;
          // cargo and rustc are left as dangling symlinks for the next job.
          // Skip the entire action so neither restore nor cleanup touches the
          // runner's tools. Registry and target caches already persist there.
          const context = `${file}: ${name}: cleanup could remove rustup/cargo`;
          expect(step.if, context).toBe("runner.environment == 'github-hosted'");
          for (const environment of ["self-hosted", "github-hosted", "", "unknown"]) {
            expect(runInNewContext(step.if, { runner: { environment } }), context)
              .toBe(environment === "github-hosted");
          }
          checked++;
        }
      }
    }
    expect(checked).toBeGreaterThan(0);
  });

  it("allows only hosted literals, hosted matrices, or the complete trusted-event expression", () => {
    let guarded = 0;
    for (const [file, workflow] of Object.entries(workflows)) {
      for (const [name, job] of Object.entries(workflow.jobs)) {
        if (job.uses) {
          // Every reusable workflow must be part of this scan. An external
          // workflow could otherwise introduce an unchecked runner selector.
          expect(job.uses).toMatch(/^\.\/\.github\/workflows\/[^/]+\.ya?ml$/);
          expect(workflows[job.uses.split("/").at(-1)]).toBeDefined();
          continue;
        }
        const value = job["runs-on"];
        const context = `${file}: ${name}`;
        const expected = job === app ? [appRoute]
          : file === "public-repository.yml" && name === "scripts-vitest" ? [scriptsRoute]
          : lightJobs.has(`${file}:${name}`) ? [lightRoute] : [route, matrixRoute];
        if (expected.includes(value)) {
          guarded++;
          expect(job.container, context).toBeUndefined();
          expect(job.services, context).toBeUndefined();
          if (value === matrixRoute) {
            const matrix = job.strategy.matrix;
            const choices = [...matrix.os, ...(matrix.include ?? []).map((entry) => entry.os).filter(Boolean)];
            // The fallback is matrix.os, so an added self-hosted label in the
            // matrix must fail even though the expression itself is guarded.
            expect(choices.every(hosted), context).toBe(true);
          }
          continue;
        }
        if (hosted(value)) continue;
        const key = /^\$\{\{ matrix\.(os|runner) \}\}$/.exec(value)?.[1];
        expect(key, `${context}: runner selection must be reviewed`).toBeDefined();
        const matrix = job.strategy.matrix;
        const choices = [...(matrix[key] ?? []), ...(matrix.include ?? []).map((entry) => entry[key]).filter(Boolean)];
        expect(choices.length, context).toBeGreaterThan(0);
        expect(choices.every(hosted), context).toBe(true);
      }
    }
    expect(guarded).toBe(21);
  });

  it("moves every Linux queue job including reusable workflows, and leaves other systems hosted", () => {
    for (const file of ["public-repository.yml", "dependency-advisories.yml", "hosted-macos-turn.yml"]) {
      for (const [name, job] of Object.entries(workflows[file].jobs)) {
        if (job.uses) continue;
        const variants = job === app
          ? job.strategy.matrix.part.map((part) => ({ os: "ubuntu-24.04", part }))
          : name === "scripts-vitest"
            ? job.strategy.matrix.project.map((project) => ({ os: "ubuntu-24.04", project }))
            : (job.strategy?.matrix?.os ?? ["ubuntu-24.04"]).map((os) => ({ os }));
        for (const { os, part, project } of variants) {
          const queue = part === "control-plane" ? "dure-queue-large"
            : lightJobs.has(`${file}:${name}`) || project === "scripts-slow" ? "dure-queue-light" : "dure-queue-v3";
          for (const event of ["merge_group", "push", "pull_request", "pull_request_target", "workflow_dispatch", "issue_comment", "workflow_run", "schedule", "release", "unknown"]) {
            for (const ref of ["refs/heads/main", "refs/heads/topic", "refs/tags/v1", "refs/pull/1/merge"]) {
              for (const toggle of ["self", "hosted", "", "true"]) {
                const value = job["runs-on"];
                const result = value.startsWith("${{") ? runInNewContext(value.slice(3, -2), {
                  github: { repository: "hebbianai/dure", event_name: event, ref },
                  vars: { QUEUE_RUNNERS: toggle }, matrix: { os, part, project },
                }) : value;
                const eligible = !hosted(value) && os === "ubuntu-24.04" && toggle === "self"
                  && event === "merge_group";
                expect(result, `${job.name} ${part ?? os} ${event} ${ref} ${toggle}`).toBe(eligible ? queue : hosted(value) ? value : os);
              }
            }
          }
        }
      }
    }
  });
});

describe("root-owned queue pre-job hook", () => {
  const sha = "a".repeat(40);
  const repository = { full_name: "hebbianai/dure" };
  const push = { repository, ref: "refs/heads/main", after: sha, deleted: false };
  const queueRef = "refs/heads/gh-readonly-queue/main/pr-1-test";
  const queue = { repository, action: "checks_requested", merge_group: { base_ref: "refs/heads/main", head_ref: queueRef, head_sha: sha } };
  function admit(event, name = "push", ref = "refs/heads/main", extra = {}) {
    const temp = mkdtempSync(join(tmpdir(), "queue-admission-"));
    try {
      const payload = join(temp, "event.json");
      writeFileSync(payload, JSON.stringify(event));
      return spawnSync("python3", ["-I", new URL("ci-queue-job-guard.py", import.meta.url).pathname], {
        encoding: "utf8",
        env: { PATH: process.env.PATH, GITHUB_EVENT_PATH: payload, GITHUB_EVENT_NAME: name, GITHUB_REF: ref,
          GITHUB_SHA: sha, GITHUB_REPOSITORY: "hebbianai/dure", ...extra },
      });
    } finally { rmSync(temp, { recursive: true, force: true }); }
  }
  it("accepts only matching main push and main queue payloads", () => {
    expect(admit(push).status).toBe(0);
    expect(admit(queue, "merge_group", queueRef).status).toBe(0);
    expect(admit({ ...push, after: "other" }).status).toBe(1);
    expect(admit({ ...push, deleted: true }).status).toBe(1);
    expect(admit({ ...push, repository: { full_name: "fork/dure" } }).status).toBe(1);
    expect(admit(queue, "merge_group", "refs/heads/topic").status).toBe(1);
    expect(admit({ ...queue, merge_group: { ...queue.merge_group, base_ref: "refs/heads/topic" } }, "merge_group", queueRef).status).toBe(1);
  });
  it("rejects PR payloads even with forged trusted event variables", () => {
    const pr = { repository, action: "opened", pull_request: { head: { ref: "main" } } };
    for (const name of ["push", "merge_group", "pull_request", "pull_request_target", "workflow_dispatch", "issue_comment"]) {
      expect(admit(pr, name, queueRef, { QUEUE_RUNNERS: "self", CI_EVENT_NAME: "push" }).status).toBe(1);
    }
    expect(admit({ ...push, pull_request: {} }).status).toBe(1);
    expect(admit(push, "workflow_dispatch").status).toBe(1);
    expect(admit(push, "push", "refs/heads/topic").status).toBe(1);
  });
  it("fails closed on malformed or missing payloads", () => {
    for (const payload of [null, [], "push", {}, { repository: null }]) expect(admit(payload).status).toBe(1);
    expect(admit(push, "push", "refs/heads/main", { GITHUB_EVENT_PATH: "/missing/event.json" }).status).toBe(1);
  });
});
