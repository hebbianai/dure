#!/usr/bin/env node
// Runs one group of script tests in public CI (SCRIPT_TEST_GROUPS), each file by
// itself, one after the other, as the isolated test user. Every file gets an empty
// home and its own time, and no process of the file before it is left. A failure
// doesn't stop the others: the job's summary names every file that failed and its
// failed tests, and each gets an annotation.
//
// It runs in the runner's own checkout, where no dependency is installed, so it and
// what it imports use nothing but Node.
import { spawn, spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import {
  DEADLINE_SENSITIVE_PROCESS_TEST_PATHS,
  projectInvocation,
  SCRIPT_TEST_GROUPS,
  SCRIPT_TEST_PROJECTS,
  scriptTestProjectForPath,
} from "./lib/script-test-projects.mjs";

const HELPER = "scripts/ci-script-test-user.sh";
// The tests alone, never the setup before them.
const DEADLINE_FILE_MINUTES = 5;
const FILE_MINUTES = 10;
// How long the output may stay open after everything of the test has ended.
const OUTPUT_MS = 10_000;
const ANSI = /\u001b\[[0-9;]*m/g;

export const minutesFor = (path) =>
  DEADLINE_SENSITIVE_PROCESS_TEST_PATHS.includes(path) ? DEADLINE_FILE_MINUTES : FILE_MINUTES;

/** The command line of one file, as the test user. */
export function fileCommand(path) {
  const project = SCRIPT_TEST_PROJECTS.find(({ name }) => name === scriptTestProjectForPath(path));
  const { command, args } = projectInvocation(project, [path]);
  return ["sh", HELPER, "run-fresh", project.runner === "node" ? "node" : command, ...args];
}

/** The names of the tests that failed, as vitest and node:test print them. */
export function failedTests(output) {
  const names = output.replaceAll(ANSI, "").split(/\r?\n/).flatMap((line) => {
    const name = /^ FAIL\s+(?:\S+\s+)?\S+\.test\.mjs > (.+)$/.exec(line)?.[1] ?? /^\s*not ok \d+ - (.+)$/.exec(line)?.[1] ?? /^✖ (.+?) \([\d.]+ms\)$/.exec(line)?.[1];
    return name ? [name.trim()] : [];
  });
  return [...new Set(names)];
}

const cell = (text) => text.replaceAll("|", "\\|").replaceAll("\n", " ");
const resultOf = ({ path, status, expired }) =>
  expired ? `no result after ${minutesFor(path)} minutes` : status === 0 ? "passed" : `failed (exit ${status})`;

/** The job summary: what failed first, then every file with its time. */
export function groupSummary(group, results) {
  const failed = results.filter(({ status }) => status !== 0);
  const lines = [`### Script checks (${group})`, ""];
  for (const result of failed) {
    lines.push(`- **\`${result.path}\`** ${resultOf(result)}`);
    for (const name of result.failed) lines.push(`  - ${name}`);
  }
  if (failed.length > 0) lines.push("", "To run them again, rerun this job: it has only this group.", "");
  lines.push("| File | Result | Time |", "| --- | --- | --- |");
  for (const result of results) lines.push(`| \`${cell(result.path)}\` | ${resultOf(result)} | ${Math.round(result.seconds)} s |`);
  return `${lines.join("\n")}\n`;
}

// A workflow command takes the rest of its line, with line breaks and percent
// signs encoded.
const encoded = (text) => text.replaceAll("%", "%25").replaceAll("\r", "%0D").replaceAll("\n", "%0A");
export const annotation = (result) =>
  `::error file=${result.path},title=Script test failed::${encoded(
    [`${result.path} ${resultOf(result)}`, ...result.failed].join("\n"),
  )}`;

/**
 * Runs a command with its output shown and kept. When it ends, and when its time is
 * up, `clean` ends everything the test user still runs: a process that a test leaves
 * behind would otherwise hold the output open, and could disturb the next file.
 */
export function runFile({ command: [command, ...args], limitMs, clean, outputMs = OUTPUT_MS, write = (text) => process.stdout.write(text) }) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { stdio: ["ignore", "pipe", "pipe"] });
    let output = "";
    let expired = false;
    let cleaned = true;
    for (const stream of [child.stdout, child.stderr]) {
      stream.setEncoding("utf8");
      stream.on("data", (text) => {
        output += text;
        write(text);
      });
    }
    const limit = setTimeout(() => {
      expired = true;
      cleaned = clean() && cleaned;
    }, limitMs);
    let rest;
    child.on("error", reject);
    child.on("exit", () => {
      clearTimeout(limit);
      cleaned = clean() && cleaned;
      rest = setTimeout(() => [child.stdout, child.stderr].forEach((stream) => stream.destroy()), outputMs);
    });
    child.on("close", (status, signal) => {
      clearTimeout(rest);
      resolve({ status: expired ? 124 : (status ?? (signal ? 137 : 1)), expired, output, cleaned });
    });
  });
}

const settle = () => spawnSync("sh", [HELPER, "settle"], { stdio: "inherit" }).status === 0;

/** Runs the group's files in order; returns one result per file and reports each at once. */
export async function runGroup({ group, run = runFile, clean = settle, report = () => {}, log = console.log, now = Date.now }) {
  const paths = SCRIPT_TEST_GROUPS[group];
  if (!paths) throw new Error(`unknown group ${JSON.stringify(group)}; one of ${Object.keys(SCRIPT_TEST_GROUPS).join(", ")}`);
  const results = [];
  for (const path of paths) {
    log(`::group::${path}`);
    const started = now();
    const { status, expired, output, cleaned } = await run({ command: fileCommand(path), limitMs: minutesFor(path) * 60_000, clean });
    log("::endgroup::");
    const result = { path, status, expired, seconds: (now() - started) / 1000, failed: status === 0 ? [] : failedTests(output) };
    results.push(result);
    if (status !== 0) log(annotation(result));
    report(results);
    if (!cleaned) throw new Error(`could not end what ${path} left running, so the next file would not be alone`);
  }
  return results;
}

if (import.meta.main) {
  const [group, ...rest] = process.argv.slice(2);
  if (!group || rest.length > 0) {
    console.error("Usage: node scripts/ci-script-test-group.mjs <group>");
    process.exit(1);
  }
  const { GITHUB_STEP_SUMMARY } = process.env;
  const results = await runGroup({
    group,
    // Written after every file, so that a job which is cut off still has one.
    report: (soFar) => GITHUB_STEP_SUMMARY && writeFileSync(GITHUB_STEP_SUMMARY, groupSummary(group, soFar)),
  });
  console.log(groupSummary(group, results));
  if (results.some(({ status }) => status !== 0)) process.exitCode = 1;
}
