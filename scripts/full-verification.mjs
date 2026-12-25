#!/usr/bin/env node
// The full verification (`pnpm verify:release`) in parts that run at the same
// time, for the nightly run of main (#2862). Each part runs in a job of its own,
// on a Mac only where its commands need one and on Linux otherwise.
//
//   node scripts/full-verification.mjs --list     every part and its commands
//   node scripts/full-verification.mjs --matrix   the parts, by runner, as JSON
//   node scripts/full-verification.mjs <part>     run one part
//
// A part runs whole gates of the release's plan, in the release's isolated
// environment. Only the JavaScript gate is split by command: its interface tests,
// which run in a browser of their own, and its static checks run on Linux; its
// script tests, which start processes and touch the file system, run on the two
// Macs, as the release runs them on a Mac: its vitest projects and the files
// that run alone, taken in turn. Every other gate belongs to
// one part, so a command added to a gate runs without a change here. A part goes
// on after a failure and ends red, so that one night names every failure.
//
// A part can also run package scripts that the release does not (`nightly`,
// keyed by the gate of the part whose build they share, or by what they test in
// a part with no gate). They run after the
// part's release commands, each within a time limit, so that neither a hang nor
// their builds cost those commands their results. A night they fail is red, and
// its row says night only: no version waits for them.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { ensureHeadroom } from "./lib/build-storage-admission.mjs";
import { exposeBuildStorageReservation } from "./lib/build-storage-reservation.mjs";
import {
  ALL_JAVASCRIPT_GATE_SCRIPT,
  PUSH_GATE_NEEDS,
  PUSH_GATE_ORDER,
  pushGatePlan,
} from "./lib/push-gate-contract.mjs";
import { scriptTestEnvironment, scriptTestInvocations } from "./run-changed-script-tests.mjs";
import { runPushGateScopes } from "./run-push-gates.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

export const INTERFACE_SHARDS = 3;
export const SCRIPT_SHARDS = 2;
export const BACKEND_SHARDS = 2;

function shards(count, part) {
  return Array.from({ length: count }, (_, index) => part(index + 1, count));
}

// From what #2862 measured on hosted machines: about 65 minutes for each Mac
// part, less than 10 for each Linux part. Only two Macs at once: hosted Macs are
// shared with releases and the merge queue.
export const PARTS = Object.freeze(
  Object.fromEntries([
    [
      "app-core",
      {
        runner: "macos",
        gates: ["app-core", "process", "sampler", "hub-client", "hmux-mobile-compat"],
        javascript: { scripts: [1, SCRIPT_SHARDS] },
        // The backend's phone hub serves a phone from real Hmux with no app
        // (#2346). It builds the product Hmux, whose Ghostty proof only a Mac
        // builds, and the backend's tests, on the app core build of this job.
        nightly: { "app-core": ["test:hmux-phone-hub-native"] },
      },
    ],
    [
      "hmux-and-desktop",
      {
        runner: "macos",
        gates: ["hmux-core", "desktop", "mobile-rust"],
        javascript: { scripts: [2, SCRIPT_SHARDS] },
      },
    ],
    [
      "checks",
      {
        runner: "linux",
        gates: ["design-coverage", "tooling", "qa-tooling", "hub-protocol", "team-qa", "relay", "feedback", "terminal-state-protocol", "mobile-web"],
        javascript: "rest",
      },
    ],
    ...shards(INTERFACE_SHARDS, (shard, of) => [`interface-${shard}`, { runner: "linux", gates: [], javascript: { interface: [shard, of] } }]),
    // Every on-demand test of the backend but the few
    // scripts/qa/lib/on-demand-backend-tests.mjs names (#4006). The parts share
    // no build: each has a job of its own.
    ...shards(BACKEND_SHARDS, (shard, of) => [
      `backend-on-demand-${shard}`,
      {
        runner: "linux",
        gates: [],
        nightly: { "real Hmux": [`test:hmux-on-demand --part=${shard}/${of}`] },
        // A Linux host links the product Hmux's terminal core only for this target.
        environment: { CARGO_BUILD_TARGET: "x86_64-unknown-linux-musl" },
      },
    ]),
  ]),
);

const INTERFACE_TESTS = "vitest run --project src";
const SCRIPT_TESTS = "node scripts/run-changed-script-tests.mjs --all";
const SCRIPT_SYNTAX = "node scripts/run-changed-script-tests.mjs --syntax-only";

/** The commands of a `&&` chain, split only outside quotes and parentheses. */
export function splitChain(script) {
  const commands = [];
  let quote = null;
  let depth = 0;
  let current = "";
  for (let index = 0; index < script.length; index += 1) {
    const character = script[index];
    if (quote) {
      if (character === quote) quote = null;
    } else if (character === "'" || character === '"') {
      quote = character;
    } else if (character === "(") {
      depth += 1;
    } else if (character === ")") {
      depth -= 1;
    } else if (depth === 0 && script.startsWith("&&", index)) {
      commands.push(current.trim());
      current = "";
      index += 1;
      continue;
    }
    current += character;
  }
  return [...commands, current.trim()];
}

const PACKAGE_SCRIPT = /^(?:corepack )?pnpm (?:run )?([\w:-]+)$/;
// A package script named anywhere in a command: after a wrapper's `--`, inside
// `sh -c '…'`, or with arguments.
const PACKAGE_SCRIPT_CALL = /(?:^|[\s'"(;&|])pnpm (?:run )?([\w:-]+)/g;
export const NIGHT_ONLY_MINUTES = 30;
// Runs a command in a process group of its own and stops the whole group, by
// its recorded id, when its time runs out (exit 124).
const BOUNDED_GROUP = path.join(repository, "scripts/qa/lib/bounded-owned-process-group.mjs");
const TIMED_OUT = 124;

/** A package script as the commands it ends up running. */
export function expand(command, scripts) {
  const name = command.match(PACKAGE_SCRIPT)?.[1];
  if (!name || !Object.hasOwn(scripts, name)) return [command];
  const chain = splitChain(scripts[name]);
  // A chain that sets shell variables for its later commands stays whole.
  if (chain.some((part) => /^\w+=\S*$/.test(part))) return [command];
  return chain.flatMap((part) => expand(part, scripts));
}

/** A package script and every one it names, at any depth. */
function scriptsRun(name, scripts, named = new Set()) {
  if (!Object.hasOwn(scripts, name) || named.has(name)) return named;
  named.add(name);
  for (const [, called] of scripts[name].matchAll(PACKAGE_SCRIPT_CALL)) scriptsRun(called, scripts, named);
  return named;
}

function packageScripts() {
  return JSON.parse(fs.readFileSync(path.join(repository, "package.json"), "utf8")).scripts;
}

function invocationText({ command, args }) {
  return [command === process.execPath ? "node" : command, ...args].join(" ");
}

/**
 * The JavaScript gate's commands, with its script tests as the invocations
 * `run-changed-script-tests.mjs --all` makes.
 */
export function javascriptCommands(scripts) {
  const commands = expand(`corepack pnpm ${ALL_JAVASCRIPT_GATE_SCRIPT}`, scripts);
  const once = (command) => {
    const count = commands.filter((entry) => entry === command).length;
    if (count !== 1) throw new Error(`the JavaScript gate runs \`${command}\` ${count} times; split it anew`);
  };
  once(INTERFACE_TESTS);
  once(SCRIPT_TESTS);
  const invocations = scriptTestInvocations({ mode: "all", paths: [] });
  const alone = ({ args }) => args.at(-1).endsWith(".test.mjs");
  return {
    rest: commands
      .filter((command) => command !== INTERFACE_TESTS)
      .flatMap((command) => (command === SCRIPT_TESTS ? [SCRIPT_SYNTAX] : [command])),
    interfaceTests: INTERFACE_TESTS,
    // Whole projects first, the longest runs, then the files that run alone.
    scriptTests: [...invocations.filter((entry) => !alone(entry)), ...invocations.filter(alone)],
  };
}

/** What a part runs of the JavaScript gate: shell commands and invocations. */
export function javascriptSelection(role, commands) {
  if (!role) return [];
  const shell = (command) => ({ shell: command });
  const invoke = (invocation) => ({ invocation });
  if (role === "rest") return commands.rest.map(shell);
  if (role.interface) {
    const [shard, of] = role.interface;
    return [shell(`${commands.interfaceTests} --shard=${shard}/${of}`)];
  }
  if (role.scripts) {
    const [share, of] = role.scripts;
    return commands.scriptTests.filter((_, index) => index % of === share - 1).map(invoke);
  }
  throw new Error(`unknown JavaScript role: ${JSON.stringify(role)}`);
}

/**
 * What is wrong with the scripts a part runs besides the release: each shares
 * the build of one of the part's own gates, if it has any, exists, and is not
 * one the release runs. Arguments may follow a script's name.
 */
export function nightlyProblems(name, part, plan, scripts) {
  const problems = [];
  const released = new Set(plan.flatMap(({ script }) => [...scriptsRun(script, scripts)]));
  for (const [scope, nightly] of Object.entries(part.nightly ?? {})) {
    if (part.gates.length > 0 && !part.gates.includes(scope)) problems.push(`part ${name} runs scripts after ${scope}, which is not one of its gates`);
    for (const [script] of nightly.map((command) => command.split(" "))) {
      if (!Object.hasOwn(scripts, script)) problems.push(`part ${name} runs ${script}, which package.json has not`);
      else if (released.has(script)) problems.push(`part ${name} runs ${script} besides the release, which the release's plan runs already`);
    }
  }
  return problems;
}

/**
 * Every gate of the release's plan runs in a part, and in one only, and what a
 * part runs besides the release is sound (`nightlyProblems`).
 */
export function checkParts(parts = PARTS, plan = pushGatePlan([...PUSH_GATE_ORDER]), scripts = packageScripts()) {
  return [
    ...gateProblems(parts, plan),
    ...Object.entries(parts).flatMap(([name, part]) => nightlyProblems(name, part, plan, scripts)),
  ];
}

function gateProblems(parts, plan) {
  const problems = [];
  const javascript = plan.find(({ script }) => script === ALL_JAVASCRIPT_GATE_SCRIPT)?.scope;
  if (!javascript) problems.push("the release's plan has no JavaScript gate");
  for (const { scope } of plan) {
    if (scope === javascript) continue;
    const owners = Object.keys(parts).filter((name) => parts[name].gates.includes(scope));
    if (owners.length !== 1) problems.push(`gate ${scope} runs in ${owners.length} parts: ${owners.join(", ") || "none"}`);
  }
  for (const [name, part] of Object.entries(parts)) {
    for (const scope of part.gates) {
      if (!plan.some((gate) => gate.scope === scope)) problems.push(`part ${name} names ${scope}, which the release's plan has not`);
    }
    if (!["macos", "linux"].includes(part.runner)) problems.push(`part ${name} has no runner`);
    for (const scope of part.gates) {
      if (PUSH_GATE_NEEDS[scope]?.host === "apple-silicon" && part.runner !== "macos") {
        problems.push(`gate ${scope} needs a Mac, and part ${name} runs on ${part.runner}`);
      }
    }
    if (part.javascript?.scripts && part.runner !== "macos") problems.push(`part ${name} runs script tests on ${part.runner}`);
  }
  const roles = Object.values(parts).map(({ javascript: role }) => role).filter(Boolean);
  // Each shard of a split suite runs in exactly one part, and no other shard runs.
  const covers = (kind, count) => {
    const taken = roles.filter((role) => role[kind]).map((role) => role[kind].join("/"));
    const wanted = Array.from({ length: count }, (_, index) => `${index + 1}/${count}`);
    return taken.length === wanted.length && wanted.every((shard) => taken.includes(shard));
  };
  if (roles.filter((role) => role === "rest").length !== 1) problems.push("the JavaScript gate's other commands run in no part or in more than one");
  if (!covers("interface", INTERFACE_SHARDS)) problems.push("the interface tests' shards don't each run in exactly one part");
  if (!covers("scripts", SCRIPT_SHARDS)) problems.push("the script tests' shards don't each run in exactly one part");
  return problems;
}

function describe(entry) {
  return entry.shell ?? invocationText(entry.invocation);
}

function run(entry, options, spawn) {
  if (entry.shell) {
    return spawn("corepack", ["pnpm", "exec", "sh", "-c", entry.shell], { ...options, stdio: "inherit" });
  }
  return spawn(entry.invocation.command, entry.invocation.args, {
    ...options,
    env: scriptTestEnvironment(options.env),
    stdio: "inherit",
  });
}

function writeSummary(text) {
  console.log(text);
  if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${text}\n`);
}

function table(name, results) {
  const failed = results.filter(({ status }) => status !== 0);
  return [
    `### ${name}: ${failed.length === 0 ? `${results.length} commands passed` : `${failed.length} of ${results.length} commands failed`}`,
    "",
    "| Gate | Command | Result | Seconds |",
    "| --- | --- | --- | --- |",
    ...results.map(
      ({ scope, command, status, seconds }) =>
        `| ${scope} | \`${command.slice(0, 160).replaceAll("|", "\\|")}\` | ${status === 0 ? "passed" : "**failed**"} | ${seconds} |`,
    ),
  ].join("\n");
}

/**
 * Runs one part and returns its exit status. How commands start, the storage
 * admission and the walk of the release's plan can be given, for the tests.
 */
export function runPart(
  name,
  { parts = PARTS, spawn = spawnSync, admit = ensureHeadroom, walk = runPushGateScopes, summarize = writeSummary } = {},
) {
  const results = [];
  try {
    runPartCommands(name, results, { parts, spawn, admit, walk });
    return results.every(({ status }) => status === 0) ? 0 : 1;
  } catch (error) {
    // The release would stop here too, so this is a red part; say why.
    summarize(`### ${name}: the part could not run its commands\n\n${error instanceof Error ? error.message : String(error)}`);
    return 1;
  } finally {
    // What ran stays on record when a later step throws.
    if (results.length > 0) summarize(table(name, results));
  }
}

function runPartCommands(name, results, { parts, spawn, admit, walk }) {
  const plan = pushGatePlan([...PUSH_GATE_ORDER]);
  const problems = gateProblems(parts, plan);
  if (problems.length > 0) throw new Error(problems.join("\n"));
  const part = parts[name];
  if (!part) throw new Error(`unknown part: ${name}; the parts are ${Object.keys(parts).join(", ")}`);
  const scripts = packageScripts();
  const selection = javascriptSelection(part.javascript, javascriptCommands(scripts));
  // A script the release does not run can't stop the release's commands of the
  // part: what is wrong with it is a red row of its own.
  const nightlyFaults = nightlyProblems(name, part, plan, scripts);
  const nightly = nightlyFaults.length > 0 ? [] : Object.entries(part.nightly ?? {});
  const timed = (scope, command, start) => {
    const before = Date.now();
    const result = start();
    // A command that could not start fails, and the part goes on.
    if (result.error) console.error(`full verification: ${command} could not run: ${result.error.message}`);
    results.push({
      scope,
      command,
      status: result.error ? 1 : (result.status ?? 1),
      seconds: Math.round((Date.now() - before) / 1000),
    });
  };
  for (const fault of nightlyFaults) results.push({ scope: `${name}, night only`, command: fault, status: 1, seconds: 0 });
  // As the release's own runner does, before anything is built.
  const headroom = admit({ label: `full verification part ${name}`, buildClass: "full" });
  if (!headroom.ok) throw new Error(headroom.message);
  const restoreEnvironment = exposeBuildStorageReservation(headroom.reservation);
  try {
    // The release's own runner prepares the isolated environment and walks its
    // plan; this part runs its share of each gate and goes on after a failure.
    walk(
      "--all",
      (command, args, options) => {
        const script = args[1];
        const scope = plan.find((gate) => gate.script === script)?.scope;
        if (script === ALL_JAVASCRIPT_GATE_SCRIPT) {
          for (const entry of selection) timed(scope, describe(entry), () => run(entry, options, spawn));
        } else if (part.gates.includes(scope)) {
          timed(scope, `corepack pnpm ${script}`, () => spawn(command, args, options));
        } else {
          console.log(`full verification: ${scope} runs in another part`);
        }
        // After the release's last gate, still in its isolated environment.
        if (script === plan.at(-1).script) {
          for (const [gate, names] of nightly) {
            for (const nightlyScript of names) {
              timed(`${gate}, night only`, `corepack pnpm ${nightlyScript}`, () => {
                // A limit on the direct child alone would leave cargo and Hmux
                // running in the isolated home that the walk removes next.
                const control = fs.mkdtempSync(path.join(os.tmpdir(), "full-verification-night-only-"));
                try {
                  const result = spawn(
                    process.execPath,
                    [BOUNDED_GROUP, "run", control, "--timeout-seconds", String(NIGHT_ONLY_MINUTES * 60), "--", command, args[0], ...nightlyScript.split(" ")],
                    part.environment ? { ...options, env: { ...options.env, ...part.environment } } : options,
                  );
                  if (result.status === TIMED_OUT) {
                    console.error(`full verification: ${nightlyScript} ran out of its ${NIGHT_ONLY_MINUTES} minutes; its processes were stopped`);
                  }
                  return result;
                } finally {
                  fs.rmSync(control, { recursive: true, force: true });
                }
              });
            }
          }
        }
        return { status: 0 };
      },
      { releaseIsolation: true, workingDirectory: repository },
    );
  } finally {
    restoreEnvironment();
    headroom.reservation?.release();
  }
}

function main([argument]) {
  if (argument !== "--matrix" && argument !== "--list") return runPart(argument);
  const problems = checkParts();
  if (problems.length > 0) throw new Error(problems.join("\n"));
  if (argument === "--matrix") {
    const of = (runner) => Object.keys(PARTS).filter((name) => PARTS[name].runner === runner);
    console.log(JSON.stringify({ macos: of("macos"), linux: of("linux") }));
    return 0;
  }
  if (argument === "--list") {
    const commands = javascriptCommands(packageScripts());
    for (const [name, part] of Object.entries(PARTS)) {
      console.log(`\n## ${name} (${part.runner})`);
      for (const scope of part.gates) console.log(`- gate ${scope}`);
      for (const entry of javascriptSelection(part.javascript, commands)) console.log(`- ${describe(entry)}`);
      for (const [scope, names] of Object.entries(part.nightly ?? {})) {
        for (const nightly of names) console.log(`- then, night only, on the build of ${scope}: pnpm ${nightly}`);
      }
    }
  }
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = main(process.argv.slice(2));
}
