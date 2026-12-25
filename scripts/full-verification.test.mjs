import { readFileSync, readdirSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

import {
  BACKEND_SHARDS,
  INTERFACE_SHARDS,
  NIGHT_ONLY_MINUTES,
  PARTS,
  SCRIPT_SHARDS,
  checkParts,
  javascriptCommands,
  javascriptSelection,
  runPart,
} from "./full-verification.mjs";
import { CACHE_PREFIX, STAGING } from "./full-verification-cache.mjs";
import { ALL_JAVASCRIPT_GATE_SCRIPT, PUSH_GATE_ORDER, pushGatePlan } from "./lib/push-gate-contract.mjs";
import { scriptTestInvocations } from "./run-changed-script-tests.mjs";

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
  const scriptOf = (scope) => plan.find((gate) => gate.scope === scope).script;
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
    expect(checkParts(without)).toEqual([
      "gate app-core runs in 0 parts: none",
      // What ran after it has nothing to follow.
      "part app-core runs scripts after app-core, which is not one of its gates",
    ]);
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
    const key = ({ command, args }) => [command, ...args].join(" ");
    const onMacs = scriptRuns.flatMap(({ entries }) => entries.map(({ invocation }) => key(invocation)));
    const release = scriptTestInvocations({ mode: "all", paths: [] }).map(key);
    expect(onMacs.sort()).toEqual(release.sort());
    expect(new Set(onMacs).size).toBe(onMacs.length);
    // Each Mac takes one of the projects that run whole, the longest runs.
    const wholes = scriptRuns.map(({ entries }) => entries.filter(({ invocation }) => !invocation.args.at(-1).endsWith(".test.mjs")));
    expect(wholes.map((entries) => entries.length)).toEqual([1, 1]);
  });

  it("name a script run besides the release that follows no gate of its part, doesn't exist, or that the release runs", () => {
    const after = (nightly) => ({ ...PARTS, "app-core": { ...PARTS["app-core"], nightly } });
    expect(checkParts(after({ desktop: ["test:hmux-phone-hub-native"] }))).toEqual([
      "part app-core runs scripts after desktop, which is not one of its gates",
    ]);
    expect(checkParts(after({ "app-core": ["test:nothing-of-the-kind"] }))).toEqual([
      "part app-core runs test:nothing-of-the-kind, which package.json has not",
    ]);
    // The app-core gate runs it, through its own chain.
    expect(scripts[scriptOf("app-core")]).toBe("pnpm app:verify");
    expect(checkParts(after({ "app-core": ["app:verify"] }))).toEqual([
      "part app-core runs app:verify besides the release, which the release's plan runs already",
    ]);
    // The mobile Rust gate names it after a wrapper's `--`.
    expect(scripts[scriptOf("mobile-rust")]).toContain("-- corepack pnpm verify:push:mobile-rust:implementation");
    expect(checkParts(after({ "app-core": ["verify:push:mobile-rust:implementation"] }))).toEqual([
      "part app-core runs verify:push:mobile-rust:implementation besides the release, which the release's plan runs already",
    ]);
  });

  it("serves a phone from real Hmux with no app on a Mac, after the app core build, and its filter still names the tests (#2346)", () => {
    expect(PARTS["app-core"].runner).toBe("macos");
    expect(PARTS["app-core"].nightly).toEqual({ "app-core": ["test:hmux-phone-hub-native"] });
    expect(scripts["test:hmux-phone-hub-native"]).toBe(
      "node scripts/run-hmux-tests.mjs -- node scripts/qa/hmux-control-plane-smoke.mjs phone_hub_native_tests::",
    );
    // A filter that names no test passes: the module and its no-app test are
    // still there, ignored, and compiled on every platform.
    const source = (file) =>
      readFileSync(new URL(`../crates/dure-app/control-plane/src/workflow_tests/${file}`, import.meta.url), "utf8");
    const module = source("runtime_transition_hmux_tests.rs").match(/((?:^#\[.*\]\n)*)^mod phone_hub_native_tests;$/m);
    expect(module).not.toBeNull();
    expect(module[1]).not.toContain("#[cfg");
    const test = source("runtime_transition_hmux_tests/phone_hub_native_tests.rs").match(
      /((?:^#\[.*\]\n)+)^async fn phone_hub_serves_a_phone_from_real_hmux_with_no_app\(/m,
    );
    expect(test).not.toBeNull();
    expect(test[1]).toContain("#[ignore");
    expect(test[1]).not.toContain("#[cfg");
  });

  it("run every on-demand test of the backend at night, in parts of their own on Linux (#4006)", () => {
    const parts = Object.values(PARTS).filter(({ nightly }) => nightly?.["real Hmux"]);
    expect(parts.map(({ nightly }) => nightly["real Hmux"])).toEqual(
      Array.from({ length: BACKEND_SHARDS }, (_, index) => [`test:hmux-on-demand --part=${index + 1}/${BACKEND_SHARDS}`]),
    );
    for (const { runner, gates, javascript, environment } of parts) {
      expect({ runner, gates, javascript }).toEqual({ runner: "linux", gates: [], javascript: undefined });
      expect(environment).toEqual({ CARGO_BUILD_TARGET: "x86_64-unknown-linux-musl" });
    }
    expect(scripts["test:hmux-on-demand"]).toBe(
      "node scripts/run-hmux-tests.mjs -- node scripts/qa/hmux-control-plane-smoke.mjs --all",
    );
    const misspelt = { ...parts[0], nightly: { "real Hmux": ["test:nothing-of-the-kind --part=1/2"] } };
    expect(checkParts({ ...PARTS, "backend-on-demand-1": misspelt })).toEqual([
      "part backend-on-demand-1 runs test:nothing-of-the-kind, which package.json has not",
    ]);
  });

  it("find out when the gate no longer runs a suite once", () => {
    const twice = { ...scripts, test: `${scripts.test} && corepack pnpm test:src` };
    expect(() => javascriptCommands(twice)).toThrow("runs `vitest run --project src` 2 times");
  });
});

describe("a part's run", () => {
  const plan = pushGatePlan([...PUSH_GATE_ORDER]);
  const scriptOf = (scope) => plan.find((gate) => gate.scope === scope).script;
  // The release's walk of its plan, without its isolated environment.
  const walk = (input, run) => {
    // The Rust variables set, so that the script tests' environment asks no rustup.
    const env = { PATH: "/usr/bin", RUSTUP_HOME: "/rustup", CARGO_HOME: "/cargo", RUSTUP_TOOLCHAIN: "pinned" };
    for (const { script } of plan) run("corepack", ["pnpm", script], { env });
    return 0;
  };
  const admit = () => ({ ok: true, reservation: null });
  const share = javascriptSelection(PARTS["app-core"].javascript, javascriptCommands(scripts)).map(text);
  const quietly = (body) => {
    const log = console.log;
    const error = console.error;
    console.log = () => {};
    console.error = () => {};
    try {
      return body();
    } finally {
      console.log = log;
      console.error = error;
    }
  };

  it("runs every command of its share, goes on after a failure and ends red", () => {
    const started = [];
    const summaries = [];
    const spawn = (command, args) => {
      const line = [command, ...args].join(" ");
      started.push(line);
      if (line === `corepack pnpm ${scriptOf("app-core")}`) return { status: 1 };
      if (line === share[1]) return { error: new Error("spawn node ENOENT") };
      return { status: 0 };
    };
    const status = quietly(() => runPart("app-core", { spawn, admit, walk, summarize: (summary) => summaries.push(summary) }));
    expect(status).toBe(1);
    // In the plan's order: the part's own gates, and its share where the
    // JavaScript gate comes; then what the part runs besides the release.
    const { gates, nightly } = PARTS["app-core"];
    const expected = [
      ...plan.flatMap(({ scope, script }) =>
        script === ALL_JAVASCRIPT_GATE_SCRIPT ? share : gates.includes(scope) ? [`corepack pnpm ${script}`] : [],
      ),
      ...Object.values(nightly).flat().map((name) => `-- corepack pnpm ${name}`),
    ];
    // Each night-only script starts through the bounded process group.
    expect(started.map((line) => line.replace(/^.* run \S+ --timeout-seconds \d+ /, ""))).toEqual(expected);
    expect(summaries).toHaveLength(1);
    expect(summaries[0]).toContain(`### app-core: 2 of ${expected.length} commands failed`);
    expect(summaries[0].match(/\*\*failed\*\*/g)).toHaveLength(2);
  });

  it("runs a script the release does not after the part's release commands, in their environment, within a time limit", () => {
    const started = [];
    const summaries = [];
    const spawn = (command, args, options) => {
      started.push({ command, args, line: [command, ...args].join(" "), options });
      return { status: args.at(-1) === "test:hmux-phone-hub-native" ? 101 : 0 };
    };
    const status = quietly(() => runPart("app-core", { spawn, admit, walk, summarize: (summary) => summaries.push(summary) }));
    expect(status).toBe(1);
    const lines = started.map(({ line }) => line);
    const last = started.at(-1);
    // In a process group of its own, stopped whole when its time runs out.
    expect(last.command).toBe(process.execPath);
    expect(last.args[0]).toMatch(/scripts\/qa\/lib\/bounded-owned-process-group\.mjs$/);
    expect(last.args.slice(1, 2)).toEqual(["run"]);
    expect(last.args.slice(3)).toEqual([
      "--timeout-seconds",
      String(NIGHT_ONLY_MINUTES * 60),
      "--",
      "corepack",
      "pnpm",
      "test:hmux-phone-hub-native",
    ]);
    const gate = started.find(({ line }) => line === `corepack pnpm ${scriptOf("app-core")}`);
    // The walk's own options, with its isolated environment.
    expect(last.options.env).toBe(gate.options.env);
    expect(summaries[0]).toContain(`### app-core: 1 of ${lines.length} commands failed`);
    expect(summaries[0]).toContain("| app-core, night only | `corepack pnpm test:hmux-phone-hub-native` | **failed** |");
  });

  it("gives a night-only script its arguments and its part's environment", () => {
    const started = [];
    const spawn = (command, args, options) => {
      started.push({ args, options });
      return { status: 0 };
    };
    expect(quietly(() => runPart("backend-on-demand-2", { spawn, admit, walk, summarize: () => {} }))).toBe(0);
    expect(started).toHaveLength(1);
    expect(started[0].args.slice(-4)).toEqual(["corepack", "pnpm", "test:hmux-on-demand", `--part=2/${BACKEND_SHARDS}`]);
    expect(started[0].options.env).toMatchObject({ CARGO_BUILD_TARGET: "x86_64-unknown-linux-musl", CARGO_HOME: "/cargo" });
  });

  it("counts a script that ran out of its time as failed", () => {
    const summaries = [];
    const spawn = (command, args) => ({ status: args.at(-1) === "test:hmux-phone-hub-native" ? 124 : 0 });
    const status = quietly(() => runPart("app-core", { spawn, admit, walk, summarize: (summary) => summaries.push(summary) }));
    expect(status).toBe(1);
    expect(summaries[0]).toContain("| app-core, night only | `corepack pnpm test:hmux-phone-hub-native` | **failed** |");
  });

  it("runs the release's commands of a part whose other scripts are wrong, and names what is wrong", () => {
    const parts = { ...PARTS, "app-core": { ...PARTS["app-core"], nightly: { "app-core": ["test:nothing-of-the-kind"] } } };
    const started = [];
    const summaries = [];
    const spawn = (command, args) => {
      started.push([command, ...args].join(" "));
      return { status: 0 };
    };
    const status = quietly(() => runPart("app-core", { parts, spawn, admit, walk, summarize: (summary) => summaries.push(summary) }));
    expect(status).toBe(1);
    expect(started).toContain(`corepack pnpm ${scriptOf("app-core")}`);
    expect(started).toContain(`corepack pnpm ${scriptOf("hmux-mobile-compat")}`);
    expect(started).not.toContain("corepack pnpm test:nothing-of-the-kind");
    expect(summaries[0]).toContain("| app-core, night only | `part app-core runs test:nothing-of-the-kind, which package.json has not` | **failed** |");
  });

  it("keeps what ran on record when a later step throws", () => {
    const summaries = [];
    const failing = (input, run) => {
      walk(input, run);
      throw new Error("the isolated home could not be removed");
    };
    const status = quietly(() =>
      runPart("checks", { spawn: () => ({ status: 0 }), admit, walk: failing, summarize: (summary) => summaries.push(summary) }),
    );
    expect(status).toBe(1);
    expect(summaries[0]).toContain("the isolated home could not be removed");
    expect(summaries[1]).toMatch(/^### checks: \d+ commands passed/);
  });

  it("starts nothing without the release's storage headroom, and says why", () => {
    const summaries = [];
    let started = 0;
    const status = quietly(() =>
      runPart("checks", {
        spawn: () => {
          started += 1;
          return { status: 0 };
        },
        admit: () => ({ ok: false, message: "build storage: 3 GiB free, 60 GiB needed" }),
        walk,
        summarize: (summary) => summaries.push(summary),
      }),
    );
    expect(status).toBe(1);
    expect(started).toBe(0);
    expect(summaries).toEqual(["### checks: the part could not run its commands\n\nbuild storage: 3 GiB free, 60 GiB needed"]);
  });
});

// The Mac part's own steps for the build cache (#3630), which no release has.
const CACHE_STEPS = Object.freeze({
  before: ["Plan the build cache", "Restore the build cache", "Take in the restored build cache", "Let the older copies of the build cache go"],
  after: ["Check the room for the build cache", "Save the build cache", "Report the build cache"],
});
const cacheSteps = [...CACHE_STEPS.before, ...CACHE_STEPS.after];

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
      // Its id tells the room check whether the part ran.
      return {
        name: "Run the part",
        id: "run-part",
        env: { ...step.env, PART: "${{ matrix.part }}" },
        run: 'node scripts/full-verification.mjs "$PART"',
      };
    });
    expect(macos.steps.filter(({ name }) => !cacheSteps.includes(name))).toEqual(expected);
    expect(macos["runs-on"]).toBe(released["runs-on"]);
    expect(macos.env).toEqual(released.env);
  });

  it("sets up a Linux part with the Mac part's steps, but those that are the Mac's own", () => {
    const { linux, macos } = nightly.jobs;
    const macOnly = ["Stage macOS native library", "Materialize public pinned Ghostty proof", ...cacheSteps];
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
        // A Linux part saves no build cache, so needs no id for it.
        const { id, ...rest } = step;
        return [{ ...rest, env: { PART: "${{ matrix.part }}" } }];
      });
    expect(linux.steps).toEqual(expected);
    expect(linux.env).toEqual(macos.env);
  });

  it("restores the build cache before anything is built and saves it once the part has run", () => {
    const names = nightly.jobs.macos.steps.map(({ name }) => name);
    const lease = names.indexOf("Lease isolated verification target");
    expect(names.slice(lease + 1, lease + 1 + CACHE_STEPS.before.length)).toEqual(CACHE_STEPS.before);
    expect(names.indexOf("Install pinned dependencies")).toBe(lease + 1 + CACHE_STEPS.before.length);
    // The room step moves the leased target into the copy's folder, so before the lease ends.
    expect(names.slice(names.indexOf("Run the part") + 1)).toEqual([
      "Check the room for the build cache",
      "Release the exact verification target lease",
      "Save the build cache",
      "Report the build cache",
    ]);
    const step = (name) => nightly.jobs.macos.steps.find((entry) => entry.name === name);
    const folder = `\${{ runner.temp }}/${STAGING}`;
    // A transfer that hangs ends in its step, not at the job's limit.
    expect(step("Restore the build cache")).toEqual({
      name: "Restore the build cache",
      id: "cache-restore",
      if: "steps.cache-plan.outputs.restore == 'true'",
      "continue-on-error": true,
      "timeout-minutes": 10,
      uses: expect.stringMatching(/^actions\/cache\/restore@[0-9a-f]{40}$/),
      with: { path: folder, key: "${{ steps.cache-plan.outputs.restore-from }}", "restore-keys": "${{ steps.cache-plan.outputs.restore-key }}" },
    });
    expect(step("Save the build cache")).toEqual({
      name: "Save the build cache",
      if: "${{ !cancelled() && steps.cache-room.outputs.save == 'true' }}",
      "continue-on-error": true,
      "timeout-minutes": 10,
      uses: expect.stringMatching(/^actions\/cache\/save@[0-9a-f]{40}$/),
      with: { path: folder, key: "${{ steps.cache-plan.outputs.key }}" },
    });
    // The Linux job waits for the go-ahead, which runs only once the week's
    // newest copy is taken in or there was none to restore, and for every
    // part's plan.
    expect(step("Take in the restored build cache")).toMatchObject({ id: "cache-adopt", if: "steps.cache-restore.outcome == 'success'" });
    expect(step("Let the older copies of the build cache go")).toEqual({
      name: "Let the older copies of the build cache go",
      if: "steps.cache-adopt.outputs.done == 'true'",
      "continue-on-error": true,
      run: expect.stringMatching(/^echo "[^"$`\\]*"$/),
    });
    expect(nightly.jobs["cache-room"].steps[0].env).toMatchObject({
      STEP: "Let the older copies of the build cache go",
      PLAN_STEP: "Plan the build cache",
    });
    // Once the part has run, passed or failed; not once it was cancelled or
    // never started.
    expect(step("Run the part").id).toBe("run-part");
    expect(step("Check the room for the build cache").if).toBe("${{ !cancelled() && steps.run-part.outcome != 'skipped' }}");
    // An `if` without a status function gets success() added, so each step
    // after the part names one, or it would not run after the part failed.
    for (const name of names.slice(names.indexOf("Run the part") + 1)) expect(step(name).if, name).toMatch(/\b(always|cancelled|failure)\(\)/);
    expect(step("Check the room for the build cache")["timeout-minutes"]).toBe(15);
    expect(step("Report the build cache").if).toBe("always()");
    // A cache step never fails a night.
    for (const name of cacheSteps) expect(step(name)["continue-on-error"], name).toBe(true);
    // The script's steps, each with the part, and a token only where it reads the cache list.
    const script = { "Plan the build cache": "plan", "Take in the restored build cache": "adopt", "Check the room for the build cache": "room", "Report the build cache": "report" };
    for (const [name, command] of Object.entries(script)) {
      expect(step(name).run, name).toBe(`node scripts/full-verification-cache.mjs ${command} "$PART"`);
      expect(step(name).env.PART, name).toBe("${{ matrix.part }}");
      expect(Object.keys(step(name).env).sort(), name).toEqual(
        {
          plan: ["GH_TOKEN", "PART"],
          adopt: ["CACHE_HIT", "MATCHED_KEY", "PART"],
          room: ["GH_TOKEN", "PART"],
          report: ["GH_TOKEN", "JOB_STATUS", "PART"],
        }[command],
      );
    }
  });

  it("keeps a build cache that no release reads", () => {
    const workflows = new URL("../.github/workflows/", import.meta.url);
    for (const file of readdirSync(workflows).filter((name) => /\.ya?ml$/.test(name))) {
      if (file === "full-verification-of-main.yml") continue;
      const text = readFileSync(new URL(file, workflows), "utf8");
      expect(text, file).not.toContain("full-verification-cache");
      // No cache step of another workflow reads the nightly's keys or folder.
      for (const job of Object.values(parse(text).jobs ?? {})) {
        for (const step of job.steps ?? []) {
          if (!/^(actions\/cache|Swatinem\/rust-cache)/.test(step.uses ?? "")) continue;
          const inputs = JSON.stringify(step.with ?? {});
          expect(inputs, `${file}: ${step.name ?? step.uses}`).not.toContain(`${CACHE_PREFIX}-`);
          expect(inputs, `${file}: ${step.name ?? step.uses}`).not.toContain(STAGING);
        }
      }
    }
  });

  it("deletes a part's older copies in a job that runs none of the repository's code", () => {
    const job = nightly.jobs["cache-room"];
    expect(job).toMatchObject({ needs: "macos-turn", "continue-on-error": true, "runs-on": "ubuntu-24.04" });
    expect(job.permissions).toEqual({ actions: "write" });
    expect(job.steps).toHaveLength(1);
    expect(job.steps[0]).not.toHaveProperty("uses");
    expect(job.steps[0].run).not.toMatch(/scripts\/|node |pnpm|cargo|checkout/);
    const starts = (github) => evaluate(job.if, { github });
    expect(starts({ event_name: "schedule", repository })).toBe(true);
    expect(starts({ event_name: "workflow_dispatch", repository })).toBe(false);
    expect(starts({ event_name: "schedule", repository: "someone/dure" })).toBe(false);
  });

  it("runs one night at a time", () => {
    expect(nightly.concurrency).toEqual({ group: "full-verification-of-main", "cancel-in-progress": false });
  });

  it("has no secret, no release environment and nothing it could publish with", () => {
    expect(nightly.permissions).toEqual({ contents: "read" });
    // The Mac parts read the build cache's room; no build job can change the Actions.
    expect(nightly.jobs.macos.permissions).toEqual({ actions: "read", contents: "read" });
    expect(nightly.jobs.linux).not.toHaveProperty("permissions");
    for (const job of ["macos", "linux", "cache-room"]) expect(nightly.jobs[job]).not.toHaveProperty("environment");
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
