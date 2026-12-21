import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

import {
  INTERFACE_SHARDS,
  PARTS,
  SCRIPT_SHARDS,
  checkParts,
  javascriptCommands,
  javascriptSelection,
} from "./full-verification.mjs";
import { ALL_JAVASCRIPT_GATE_SCRIPT, PUSH_GATE_ORDER, pushGatePlan } from "./lib/push-gate-contract.mjs";
import { SCRIPT_TEST_PROJECTS } from "./lib/script-test-projects.mjs";

const workflow = (file) => parse(readFileSync(new URL(`../.github/workflows/${file}`, import.meta.url), "utf8"));
const nightly = workflow("full-verification-of-main.yml");
const release = workflow("release.yml");
const { scripts } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
const repository = "hebbianai/dure";

// GitHub expressions read a missing property as null.
const evaluate = (expression, context) =>
  runInNewContext(
    String(expression).trim().replace(/^\$\{\{\s*|\s*\}\}$/g, "").replace(/([\w\]])\.(?=[A-Za-z_])/g, "$1?."),
    { always: () => true, needs: {}, ...context },
  );
const fill = (text, context) => text.replace(/\$\{\{.*?\}\}/gs, (expression) => evaluate(expression, context));
const text = (entry) => entry.shell ?? [entry.invocation.command, ...entry.invocation.args].join(" ");

describe("the parts of the full verification", () => {
  const plan = pushGatePlan([...PUSH_GATE_ORDER]);
  const commands = javascriptCommands(scripts);
  const selections = Object.entries(PARTS).map(([name, part]) => ({ name, part, entries: javascriptSelection(part.javascript, commands) }));
  const selected = selections.flatMap(({ entries }) => entries.map(text));

  it("run every gate of the release's plan, each in one part", () => {
    expect(checkParts()).toEqual([]);
    const gates = Object.values(PARTS).flatMap(({ gates }) => gates);
    const javascript = plan.find(({ script }) => script === ALL_JAVASCRIPT_GATE_SCRIPT).scope;
    expect(gates.sort()).toEqual(plan.map(({ scope }) => scope).filter((scope) => scope !== javascript).sort());
  });

  it("name a gate that runs nowhere, twice, on Linux though it needs a Mac, or that the plan doesn't have", () => {
    const without = { ...PARTS, "app-core": { ...PARTS["app-core"], gates: ["process", "sampler", "hub-client", "hmux-mobile-compat"] } };
    expect(checkParts(without)).toEqual(["gate app-core runs in 0 parts: none"]);
    const twice = { ...PARTS, checks: { ...PARTS.checks, gates: [...PARTS.checks.gates, "app-core"] } };
    expect(checkParts(twice)).toEqual(["gate app-core runs in 2 parts: app-core, checks"]);
    const unknown = { ...PARTS, checks: { ...PARTS.checks, gates: [...PARTS.checks.gates, "nothing"] } };
    expect(checkParts(unknown)).toEqual(["part checks names nothing, which the release's plan has not"]);
    const onLinux = { ...PARTS, checks: { ...PARTS.checks, gates: [...PARTS.checks.gates, "desktop"] } };
    onLinux["hmux-and-desktop"] = { ...PARTS["hmux-and-desktop"], gates: ["hmux-core", "mobile-rust"] };
    expect(checkParts(onLinux)).toEqual(["gate desktop needs a Mac, and part checks runs on linux"]);
  });

  it("name a shard that runs nowhere, twice, or with another count", () => {
    const { "interface-3": _, ...short } = PARTS;
    expect(checkParts(short)).toEqual(["the interface tests' shards don't each run in exactly one part"]);
    const doubled = { ...PARTS, "interface-3": PARTS["interface-2"] };
    expect(checkParts(doubled)).toEqual(["the interface tests' shards don't each run in exactly one part"]);
    const counted = { ...PARTS, "interface-3": { ...PARTS["interface-3"], javascript: { interface: [3, 4] } } };
    expect(checkParts(counted)).toEqual(["the interface tests' shards don't each run in exactly one part"]);
    const scriptsOnLinux = { ...PARTS, "interface-3": { ...PARTS["interface-3"], javascript: { scripts: [2, SCRIPT_SHARDS] } } };
    expect(checkParts(scriptsOnLinux)).toEqual([
      "part interface-3 runs script tests on linux",
      "the interface tests' shards don't each run in exactly one part",
      "the script tests' shards don't each run in exactly one part",
    ]);
    const restTwice = { ...PARTS, "interface-3": { ...PARTS["interface-3"], javascript: "rest" } };
    expect(checkParts(restTwice)).toContain("the JavaScript gate's other commands run in no part or in more than one");
  });

  it("run every other command of the JavaScript gate once, and its interface tests in shards on Linux", () => {
    for (const command of commands.rest) expect(selected.filter((entry) => entry === command)).toHaveLength(1);
    expect(commands.rest).not.toContain("vitest run --project src");
    expect(commands.rest).toContain("node scripts/run-changed-script-tests.mjs --syntax-only");
    for (let shard = 1; shard <= INTERFACE_SHARDS; shard += 1) {
      const holders = selections.filter(({ entries }) => entries.map(text).includes(`vitest run --project src --shard=${shard}/${INTERFACE_SHARDS}`));
      expect(holders.map(({ part }) => part.runner)).toEqual(["linux"]);
    }
  });

  it("run every script test once, on a Mac, as the release does", () => {
    const scriptRuns = selections.filter(({ entries }) => entries.some((entry) => entry.invocation));
    expect(scriptRuns.map(({ part }) => part.runner)).toEqual(["macos", "macos"]);
    const invocations = scriptRuns.flatMap(({ entries }) => entries.map(({ invocation }) => invocation));
    const wholes = invocations.filter(({ args }) => args.includes("--project") && args[args.indexOf("--project") + 1] === "scripts");
    expect(wholes.map(({ args }) => args.slice(args.indexOf("--project")))).toEqual([
      ["--project", "scripts", `--shard=1/${SCRIPT_SHARDS}`],
      ["--project", "scripts", `--shard=2/${SCRIPT_SHARDS}`],
    ]);
    const separate = SCRIPT_TEST_PROJECTS.filter(({ separateInvocations }) => separateInvocations).flatMap(({ paths }) => paths);
    expect(separate.length).toBeGreaterThan(0);
    for (const file of separate) expect(invocations.filter(({ args }) => args.at(-1) === file), file).toHaveLength(1);
    expect(invocations).toHaveLength(wholes.length + separate.length);
  });

  it("find out when the gate no longer runs a suite once", () => {
    const twice = { ...scripts, test: `${scripts.test} && corepack pnpm test:src` };
    expect(() => javascriptCommands(twice)).toThrow("runs `vitest run --project src` 2 times");
  });
});

describe("the nightly full verification of main", () => {
  it("runs every night and on request, in this repository", () => {
    expect(nightly.on.schedule).toEqual([{ cron: "23 14 * * *" }]);
    expect(Object.keys(nightly.on).sort()).toEqual(["schedule", "workflow_dispatch"]);
    for (const job of ["macos-turn", "linux"]) {
      const starts = (github) => evaluate(nightly.jobs[job].if, { github });
      expect(starts({ event_name: "schedule", repository })).toBe(true);
      expect(starts({ event_name: "workflow_dispatch", repository: "someone/dure" })).toBe(true);
      expect(starts({ event_name: "schedule", repository: "someone/dure" })).toBe(false);
    }
  });

  it("runs each part in a job of its own, on a Mac only where the part needs one", () => {
    const of = (runner) => Object.keys(PARTS).filter((name) => PARTS[name].runner === runner);
    expect(nightly.jobs.macos.strategy).toEqual({ "fail-fast": false, matrix: { part: of("macos") } });
    expect(nightly.jobs.linux.strategy).toEqual({ "fail-fast": false, matrix: { part: of("linux") } });
    expect(of("macos")).toHaveLength(2);
    expect(nightly.jobs.macos.needs).toBe("macos-turn");
    expect(nightly.jobs.linux.needs).toBeUndefined();
    for (const job of ["macos", "linux"]) {
      expect(nightly.jobs[job].steps.filter(({ name }) => name === "Run the part")).toEqual([
        expect.objectContaining({ run: 'node scripts/full-verification.mjs "$PART"' }),
      ]);
    }
  });

  it("sets up a Mac part with the release's steps, all but the two about signing", () => {
    const released = release.jobs.verification;
    const { macos } = nightly.jobs;
    const signing = ["Require the hosted signing certificate", "Check the keychain entitlement switch"];
    expect(released.steps.filter(({ name }) => signing.includes(name)).map(({ name }) => name)).toEqual(signing);
    const expected = released.steps.filter(({ name }) => !signing.includes(name)).map((step) => {
      if (step.uses?.startsWith("actions/checkout@")) {
        // Without a ref the checkout is the run's own commit.
        const { ref, ...rest } = step.with;
        expect(ref).toBe("${{ needs.source.outputs.source_sha }}");
        return { ...step, with: rest };
      }
      if (step.run !== "corepack pnpm verify:release") return step;
      return {
        name: "Run the part",
        env: { ...step.env, PART: "${{ matrix.part }}" },
        run: 'node scripts/full-verification.mjs "$PART"',
      };
    });
    expect(macos.steps).toEqual(expected);
    expect(macos["runs-on"]).toBe(released["runs-on"]);
    expect(macos.env).toEqual(released.env);
  });

  it("sets up a Linux part with the Mac part's steps, but those that are the Mac's own", () => {
    const { linux, macos } = nightly.jobs;
    const macOnly = ["Stage macOS native library", "Materialize public pinned Ghostty proof"];
    const expected = macos.steps
      .filter(({ name }) => !macOnly.includes(name))
      .flatMap((step) => {
        if (step.uses?.startsWith("dtolnay/rust-toolchain@")) {
          const { targets, ...rest } = step.with;
          expect(targets).toBe("aarch64-apple-ios");
          return [{ ...step, with: rest }];
        }
        if (step.uses?.startsWith("actions/setup-node@")) {
          return [{ name: "Fetch the pinned Node", shell: "bash", run: "bash scripts/fetch-pinned-node.sh" }, step];
        }
        if (step.name !== "Run the part") return [step];
        return [{ ...step, env: { PART: "${{ matrix.part }}" } }];
      });
    expect(linux.steps).toEqual(expected);
    expect(linux.env).toEqual(macos.env);
  });

  it("runs one night at a time", () => {
    expect(nightly.concurrency).toEqual({ group: "full-verification-of-main", "cancel-in-progress": false });
  });

  it("has no secret, no release environment and nothing it could publish with", () => {
    expect(nightly.permissions).toEqual({ contents: "read" });
    for (const job of ["macos", "linux"]) {
      expect(nightly.jobs[job]).not.toHaveProperty("permissions");
      expect(nightly.jobs[job]).not.toHaveProperty("environment");
    }
    expect(nightly.jobs.outcome.permissions).toEqual({ actions: "read" });
    expect(JSON.stringify(nightly)).not.toMatch(/secrets[.:]/);
  });

  it("keeps a failed check apart from a night that did not finish", () => {
    const { outcome, report } = nightly.jobs;
    expect(outcome.outputs.checks).toBe("${{ steps.read.outputs.checks }}");
    // The steps that build or check main's source, as the release's do.
    for (const step of ["Run the part", "Stage macOS native library", "Materialize public pinned Ghostty proof"]) {
      expect(outcome.steps[0].run).toContain(`.name == "${step}"`);
      expect(nightly.jobs.macos.steps.map(({ name }) => name)).toContain(step);
    }
    expect(outcome.steps[0].run).toContain('select(.conclusion == "failure" and');
    expect(report).toMatchObject({
      needs: ["macos", "linux", "outcome"],
      permissions: { contents: "read", issues: "write" },
      uses: "./.github/workflows/report-failed-night.yml",
    });
    const github = { event_name: "schedule", repository, server_url: "https://github.com", run_id: 7, sha: "abc" };
    const night = (macos, linux, checks) => ({
      github,
      needs: { macos: { result: macos }, linux: { result: linux }, outcome: { outputs: { checks } } },
    });
    const told = (context) => ({
      reads: evaluate(outcome.if, context),
      reports: evaluate(report.if, context),
      title: fill(report.with.title, context),
      body: fill(report.with.body, context),
    });

    for (const context of [night("failure", "success", "failure"), night("success", "failure", "failure")]) {
      const failed = told(context);
      expect(failed).toMatchObject({ reads: true, reports: true, title: "The nightly full verification of main failed" });
      expect(failed.body).toContain("/actions/runs/7) of abc has a failed check");
    }
    // A failed download, a cancelled run, a run out of time, no turn at all, and
    // an outcome that could not be read.
    for (const context of [
      night("failure", "success", ""),
      night("cancelled", "success", ""),
      night("skipped", "success", ""),
      night("success", "cancelled", ""),
    ]) {
      const unfinished = told(context);
      expect(unfinished).toMatchObject({ reports: true, title: "The nightly full verification of main did not finish" });
      expect(unfinished.body).toContain("says nothing about main");
      expect(unfinished.body).not.toContain("failed check");
    }
    expect(evaluate(report.if, night("success", "success", ""))).toBe(false);
    expect(evaluate(outcome.if, night("success", "success", ""))).toBe(false);
    const other = (changes) => evaluate(report.if, { ...night("failure", "success", "failure"), github: { ...github, ...changes } });
    expect(other({ event_name: "workflow_dispatch" })).toBe(false);
    expect(other({ repository: "someone/dure" })).toBe(false);
  });
});
