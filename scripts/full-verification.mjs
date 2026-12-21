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
// environment. Only the JavaScript gate is split by command: its two vitest
// suites run in shards, and the script test files that name macOS run once more
// on a Mac, where their macOS tests don't skip. Every other gate belongs to one
// part, so a command added to a gate runs without a change here. A part goes on
// after a failure and ends red, so that one night names every failure.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import {
  ALL_JAVASCRIPT_GATE_SCRIPT,
  PUSH_GATE_ORDER,
  pushGatePlan,
} from "./lib/push-gate-contract.mjs";
import { rustToolchainTestEnvironment } from "./lib/rust-toolchain-test-environment.mjs";
import { SCRIPT_TEST_PROJECTS, projectInvocation } from "./lib/script-test-projects.mjs";
import { runPushGateScopes } from "./run-push-gates.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

export const INTERFACE_SHARDS = 3;
export const SCRIPT_SHARDS = 4;

function shards(count, part) {
  return Array.from({ length: count }, (_, index) => part(index + 1, count));
}

// Measured on hosted machines in #2862: the Mac parts take about 45 minutes
// each, the Linux parts less than 20.
export const PARTS = Object.freeze(
  Object.fromEntries([
    ["app-core", { runner: "macos", gates: ["app-core", "process", "sampler", "hub-client", "hmux-mobile-compat"] }],
    ["hmux-and-desktop", { runner: "macos", gates: ["hmux-core", "desktop", "mobile-rust"], javascript: "macos" }],
    [
      "checks",
      {
        runner: "linux",
        gates: ["design-coverage", "tooling", "qa-tooling", "hub-protocol", "team-qa", "relay", "feedback", "terminal-state-protocol", "mobile-web"],
        javascript: "rest",
      },
    ],
    ...shards(INTERFACE_SHARDS, (shard, of) => [`interface-${shard}`, { runner: "linux", gates: [], javascript: { interface: [shard, of] } }]),
    ...shards(SCRIPT_SHARDS, (shard, of) => [`scripts-${shard}`, { runner: "linux", gates: [], javascript: { scripts: [shard, of] } }]),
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

/** A package script as the commands it ends up running. */
export function expand(command, scripts) {
  const name = command.match(/^(?:corepack )?pnpm (?:run )?([\w:-]+)$/)?.[1];
  if (!name || !Object.hasOwn(scripts, name)) return [command];
  const chain = splitChain(scripts[name]);
  // A chain that sets shell variables for its later commands stays whole.
  if (chain.some((part) => /^\w+=\S*$/.test(part))) return [command];
  return chain.flatMap((part) => expand(part, scripts));
}

/** Whether a test file names macOS, so that some of it may run only there. */
export function namesMacos(source) {
  return /["']darwin["']/.test(source);
}

function invocationText({ command, args }) {
  return [command === process.execPath ? "node" : command, ...args].join(" ");
}

/**
 * The JavaScript gate's commands, with its script tests as the invocations
 * `run-changed-script-tests.mjs --all` makes.
 */
export function javascriptCommands(scripts, readTest = (file) => fs.readFileSync(path.join(repository, file), "utf8"), listTests = listScriptTests) {
  const commands = expand(`corepack pnpm ${ALL_JAVASCRIPT_GATE_SCRIPT}`, scripts);
  const once = (command) => {
    const count = commands.filter((entry) => entry === command).length;
    if (count !== 1) throw new Error(`the JavaScript gate runs \`${command}\` ${count} times; split it anew`);
  };
  once(INTERFACE_TESTS);
  once(SCRIPT_TESTS);
  const separate = SCRIPT_TEST_PROJECTS.filter((project) => project.separateInvocations);
  const whole = SCRIPT_TEST_PROJECTS.filter((project) => !project.separateInvocations);
  if (whole.length !== 1) throw new Error("the script tests have more than one project run whole; split them anew");
  const ownFiles = new Set(separate.flatMap((project) => project.paths));
  const macosFiles = listTests().filter((file) => !ownFiles.has(file) && namesMacos(readTest(file)));
  return {
    rest: commands.filter((command) => command !== INTERFACE_TESTS).flatMap((command) => (command === SCRIPT_TESTS ? [SCRIPT_SYNTAX] : [command])),
    interfaceTests: INTERFACE_TESTS,
    scriptTests: projectInvocation(whole[0]),
    separateScriptTests: separate.flatMap((project) =>
      project.paths.map((file) => ({ file, invocation: projectInvocation(project, [file]), macos: namesMacos(readTest(file)) })),
    ),
    macosScriptTests: macosFiles.length > 0 ? projectInvocation(whole[0], macosFiles) : null,
  };
}

function listScriptTests() {
  const listed = spawnSync("git", ["ls-files", "-z", "--", "scripts"], { cwd: repository, encoding: "utf8" });
  if (listed.status !== 0) throw new Error(`git ls-files failed: ${listed.stderr}`);
  return listed.stdout.split("\0").filter((file) => /^scripts\/.+\.test\.mjs$/.test(file));
}

/** What a part runs of the JavaScript gate: shell commands and invocations. */
export function javascriptSelection(role, commands) {
  if (!role) return [];
  const shell = (command) => ({ shell: command });
  const invoke = (invocation) => ({ invocation });
  if (role === "rest") return commands.rest.map(shell);
  if (role === "macos") {
    return [
      ...(commands.macosScriptTests ? [invoke(commands.macosScriptTests)] : []),
      ...commands.separateScriptTests.filter(({ macos }) => macos).map(({ invocation }) => invoke(invocation)),
    ];
  }
  if (role.interface) {
    const [shard, of] = role.interface;
    return [shell(`${commands.interfaceTests} --shard=${shard}/${of}`)];
  }
  if (role.scripts) {
    const [shard, of] = role.scripts;
    const { command, args } = commands.scriptTests;
    return [
      invoke({ command, args: [...args, `--shard=${shard}/${of}`] }),
      ...commands.separateScriptTests.filter((_, index) => index % of === shard - 1).map(({ invocation }) => invoke(invocation)),
    ];
  }
  throw new Error(`unknown JavaScript role: ${JSON.stringify(role)}`);
}

/** Every gate of the release's plan runs in a part, and in one only. */
export function checkParts(parts = PARTS, plan = pushGatePlan([...PUSH_GATE_ORDER])) {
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
  }
  const roles = Object.values(parts).map(({ javascript: role }) => role).filter(Boolean);
  const covers = (kind, count) =>
    Array.from({ length: count }, (_, index) => index + 1).every((shard) =>
      roles.some((role) => role[kind]?.[0] === shard && role[kind]?.[1] === count),
    );
  if (!roles.includes("rest")) problems.push("no part runs the JavaScript gate's other commands");
  if (!roles.includes("macos")) problems.push("no part runs the script tests that name macOS on a Mac");
  if (!covers("interface", INTERFACE_SHARDS)) problems.push("a shard of the interface tests runs in no part");
  if (!covers("scripts", SCRIPT_SHARDS)) problems.push("a shard of the script tests runs in no part");
  return problems;
}

function describe(entry) {
  return entry.shell ?? invocationText(entry.invocation);
}

function run(entry, options) {
  if (entry.shell) {
    return spawnSync("corepack", ["pnpm", "exec", "sh", "-c", entry.shell], { ...options, stdio: "inherit" });
  }
  // As run-changed-script-tests.mjs runs them.
  const env = { ...options.env, ...rustToolchainTestEnvironment({ environment: options.env }) };
  return spawnSync(entry.invocation.command, entry.invocation.args, { ...options, env, stdio: "inherit" });
}

export function runPart(name) {
  const part = PARTS[name];
  if (!part) throw new Error(`unknown part: ${name}; the parts are ${Object.keys(PARTS).join(", ")}`);
  const scripts = JSON.parse(fs.readFileSync(path.join(repository, "package.json"), "utf8")).scripts;
  const selection = javascriptSelection(part.javascript, javascriptCommands(scripts));
  const results = [];
  const timed = (scope, command, start) => {
    const before = Date.now();
    const result = start();
    if (result.error) throw result.error;
    results.push({ scope, command, status: result.status ?? 1, seconds: Math.round((Date.now() - before) / 1000) });
  };
  // The release's own runner prepares the isolated environment and walks its
  // plan; this part runs its share of each gate and goes on after a failure.
  runPushGateScopes(
    "--all",
    (command, args, options) => {
      const script = args[1];
      const scope = pushGatePlan([...PUSH_GATE_ORDER]).find((gate) => gate.script === script)?.scope;
      if (script === ALL_JAVASCRIPT_GATE_SCRIPT) {
        for (const entry of selection) timed(scope, describe(entry), () => run(entry, options));
      } else if (part.gates.includes(scope)) {
        timed(scope, `corepack pnpm ${script}`, () => spawnSync(command, args, options));
      } else {
        console.log(`full verification: ${scope} runs in another part`);
      }
      return { status: 0 };
    },
    { releaseIsolation: true, workingDirectory: repository },
  );
  const failed = results.filter(({ status }) => status !== 0);
  const table = [
    `### ${name}: ${failed.length === 0 ? "every command passed" : `${failed.length} of ${results.length} commands failed`}`,
    "",
    "| Gate | Command | Result | Seconds |",
    "| --- | --- | --- | --- |",
    ...results.map(({ scope, command, status, seconds }) =>
      `| ${scope} | \`${command.slice(0, 160).replaceAll("|", "\\|")}\` | ${status === 0 ? "passed" : "**failed**"} | ${seconds} |`),
  ].join("\n");
  console.log(table);
  if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${table}\n`);
  return failed.length === 0 ? 0 : 1;
}

function main([argument]) {
  const problems = checkParts();
  if (problems.length > 0) throw new Error(problems.join("\n"));
  if (argument === "--matrix") {
    const of = (runner) => Object.keys(PARTS).filter((name) => PARTS[name].runner === runner);
    console.log(JSON.stringify({ macos: of("macos"), linux: of("linux") }));
    return 0;
  }
  if (argument === "--list") {
    const scripts = JSON.parse(fs.readFileSync(path.join(repository, "package.json"), "utf8")).scripts;
    const commands = javascriptCommands(scripts);
    for (const [name, part] of Object.entries(PARTS)) {
      console.log(`\n## ${name} (${part.runner})`);
      for (const scope of part.gates) console.log(`- gate ${scope}`);
      for (const entry of javascriptSelection(part.javascript, commands)) console.log(`- ${describe(entry)}`);
    }
    return 0;
  }
  return runPart(argument);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = main(process.argv.slice(2));
}
