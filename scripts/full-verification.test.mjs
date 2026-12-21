import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

import {
  INTERFACE_SHARDS,
  MACOS_SCRIPT_SHARDS,
  PARTS,
  SCRIPT_SHARDS,
  checkParts,
  javascriptCommands,
  javascriptSelection,
  macosScriptTests,
  namesMacos,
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
  const macos = macosScriptTests();
  const commands = javascriptCommands(scripts, { macos });
  const selected = Object.values(PARTS).flatMap(({ javascript }) => javascriptSelection(javascript, commands).map(text));
  const onMacs = Object.values(PARTS)
    .filter(({ runner }) => runner === "macos")
    .flatMap(({ javascript }) => javascriptSelection(javascript, commands));

  it("run every gate of the release's plan, each in one part", () => {
    expect(checkParts()).toEqual([]);
    const gates = Object.values(PARTS).flatMap(({ gates }) => gates);
    const javascript = plan.find(({ script }) => script === ALL_JAVASCRIPT_GATE_SCRIPT).scope;
    expect(gates.sort()).toEqual(plan.map(({ scope }) => scope).filter((scope) => scope !== javascript).sort());
  });

  it("name a gate that runs nowhere, twice, or that the plan doesn't have", () => {
    const without = { ...PARTS, "app-core": { ...PARTS["app-core"], gates: ["process", "sampler", "hub-client", "hmux-mobile-compat"] } };
    expect(checkParts(without)).toEqual(["gate app-core runs in 0 parts: none"]);
    const twice = { ...PARTS, checks: { ...PARTS.checks, gates: [...PARTS.checks.gates, "app-core"] } };
    expect(checkParts(twice)).toEqual(["gate app-core runs in 2 parts: app-core, checks"]);
    const unknown = { ...PARTS, checks: { ...PARTS.checks, gates: [...PARTS.checks.gates, "nothing"] } };
    expect(checkParts(unknown)).toEqual(["part checks names nothing, which the release's plan has not"]);
    const { "scripts-2": _, ...short } = PARTS;
    expect(checkParts(short)).toEqual(["a shard of the script tests runs in no part"]);
    const onLinux = { ...PARTS, checks: { ...PARTS.checks, gates: [...PARTS.checks.gates, "desktop"] } };
    onLinux["hmux-and-desktop"] = { ...PARTS["hmux-and-desktop"], gates: ["hmux-core", "mobile-rust"] };
    expect(checkParts(onLinux)).toEqual(["gate desktop needs a Mac, and part checks runs on linux"]);
    const macScriptsOnLinux = { ...PARTS, checks: { ...PARTS.checks, javascript: { macos: [2, MACOS_SCRIPT_SHARDS] } } };
    expect(checkParts(macScriptsOnLinux)).toContain("part checks runs macOS script tests on linux");
  });

  it("run every command of the JavaScript gate, and its suites in shards", () => {
    for (const command of commands.rest) expect(selected.filter((entry) => entry === command)).toHaveLength(1);
    expect(commands.rest).not.toContain("vitest run --project src");
    expect(commands.rest).toContain("node scripts/run-changed-script-tests.mjs --syntax-only");
    for (let shard = 1; shard <= INTERFACE_SHARDS; shard += 1) {
      expect(selected).toContain(`vitest run --project src --shard=${shard}/${INTERFACE_SHARDS}`);
    }
    for (let shard = 1; shard <= SCRIPT_SHARDS; shard += 1) {
      const runs = selected.filter((entry) => entry.startsWith("corepack pnpm exec vitest run --project scripts --exclude "));
      expect(runs.filter((entry) => entry.endsWith(` --shard=${shard}/${SCRIPT_SHARDS}`))).toHaveLength(1);
    }
  });

  it("run each script test once: on a Mac if its code takes a macOS path, on Linux otherwise", () => {
    const everywhere = Object.values(PARTS).flatMap(({ javascript }) => javascriptSelection(javascript, commands));
    for (const project of SCRIPT_TEST_PROJECTS.filter(({ separateInvocations }) => separateInvocations)) {
      for (const file of project.paths) {
        expect(everywhere.filter((entry) => entry.invocation?.args.at(-1) === file), file).toHaveLength(1);
        expect(onMacs.some((entry) => entry.invocation.args.at(-1) === file), file).toBe(macos.has(file));
      }
    }
    const macFiles = onMacs.find((entry) => entry.invocation.args[5] === "scripts").invocation.args.slice(6, -1);
    const linuxRuns = everywhere.filter((entry) => entry.invocation?.args.includes("--exclude"));
    expect(linuxRuns).toHaveLength(SCRIPT_SHARDS);
    for (const { invocation } of linuxRuns) {
      const excluded = invocation.args.flatMap((argument, index) => (invocation.args[index - 1] === "--exclude" ? [argument] : []));
      expect(excluded).toEqual(macFiles);
    }
  });

  it("run the script tests whose code takes a macOS path on the Macs, in two halves", () => {
    const wholes = onMacs.filter((entry) => entry.invocation.args[5] === "scripts");
    expect(wholes.map((entry) => entry.invocation.args.at(-1))).toEqual(["--shard=1/2", "--shard=2/2"]);
    const files = wholes[0].invocation.args.slice(6, -1);
    expect(wholes[1].invocation.args.slice(6, -1)).toEqual(files);
    // The smoke that reads macOS's own refusal, and a test that reaches macOS's
    // `ps` only through what it imports.
    expect(files).toContain("scripts/qa/macos-package-smoke.test.mjs");
    expect(files).toContain("scripts/lib/dev-launch-observation-recovery.test.mjs");
    // A separate invocation that asks `uname` for Darwin.
    expect(onMacs.some((entry) => entry.invocation.args.at(-1) === "scripts/provision-hmux-remote.test.mjs")).toBe(true);
    // macOS only in data, such as a target name.
    expect(files).not.toContain("scripts/release-public.test.mjs");
    expect(namesMacos('describe.runIf(process.platform === "darwin")')).toBe(true);
    expect(namesMacos('if (uname === "Darwin") return;')).toBe(true);
    expect(namesMacos("const kind = os.type();")).toBe(true);
    expect(namesMacos('const target = "aarch64-apple-darwin";')).toBe(false);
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
        return [
          {
            name: "Install zsh for test fixtures",
            if: "startsWith(matrix.part, 'scripts-')",
            "timeout-minutes": 10,
            run: "sh scripts/ci-apt-update.sh && sudo apt-get install -y --no-install-recommends zsh",
          },
          { ...step, env: { PART: "${{ matrix.part }}" } },
        ];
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
    expect(outcome.steps[0].run).toContain('select(.name == "Run the part" and .conclusion == "failure")');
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
