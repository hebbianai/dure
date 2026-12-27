#!/usr/bin/env node

// Runs independent shell commands side by side and ends with how long each
// took, so a build's log says where its time went (#2866). Every output line
// carries its lane's name. The first lane that fails stops the others.
//
// Native builds inside the lanes still take the account's native build slot
// (scripts/lib/native-build-slot.mjs): on a shared or personal Mac they go one
// at a time, and two at once on a hosted runner that runs nothing else.

import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import { constants } from "node:os";
import { pathToFileURL } from "node:url";
import { parseProcessCensus, processTree } from "./lib/foreground-priority-guard.mjs";

const USAGE = "usage: side-by-side.mjs --lane <name> <shell command> [--lane <name> <shell command>]...";
const STOP_SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"];

export function parseLanes(args) {
  const lanes = [];
  for (let index = 0; index < args.length; index += 3) {
    const [flag, name, command] = args.slice(index, index + 3);
    if (flag !== "--lane" || !name?.trim() || !command?.trim()) throw new Error(USAGE);
    lanes.push({ name, command });
  }
  if (lanes.length === 0) throw new Error(USAGE);
  if (new Set(lanes.map(({ name }) => name)).size !== lanes.length) {
    throw new Error("every lane needs its own name");
  }
  return lanes;
}

export function formatDuration(milliseconds) {
  const seconds = Math.round(milliseconds / 1000);
  return `${Math.floor(seconds / 60)}m ${String(seconds % 60).padStart(2, "0")}s`;
}

function outcome({ code, signal, stopped }) {
  if (stopped) return "stopped";
  if (code === 0) return "done";
  return code === null ? `ended by ${signal}` : `failed with exit code ${code}`;
}

/** Lines that say how long each lane took, and a table for a CI step summary. */
export function timingReport(lanes, elapsed) {
  const width = Math.max(...lanes.map(({ name }) => name.length));
  const text = [
    `Side by side, ${formatDuration(elapsed)} in all:`,
    ...lanes.map((lane) => {
      const state = outcome(lane);
      return `  ${lane.name.padEnd(width)}  ${formatDuration(lane.elapsed).padStart(7)}${state === "done" ? "" : `  ${state}`}`;
    }),
  ];
  const markdown = [
    "| Side by side | Time | |",
    "| --- | --- | --- |",
    ...lanes.map((lane) => `| ${lane.name} | ${formatDuration(lane.elapsed)} | ${outcome(lane)} |`),
    `| In all | ${formatDuration(elapsed)} | |`,
  ];
  return { text: `${text.join("\n")}\n`, markdown: `${markdown.join("\n")}\n` };
}

// Lanes stay in the caller's process group, as one shell command did, so
// whoever stops that group stops the lanes with it.
function startShell(command) {
  return spawn(command, { shell: true, stdio: ["ignore", "pipe", "pipe"] });
}

/** The lane's shell and everything below it in one look at the process
 *  table, parents first. Without a process table, the shell alone. */
function laneProcesses(pid) {
  try {
    const census = execFileSync("ps", ["-A", "-o", "pid=,ppid=,nice=,pri=,comm="], {
      encoding: "utf8", maxBuffer: 16 * 1024 * 1024, timeout: 10_000,
    });
    return processTree(parseProcessCensus(census), pid).map((member) => member.pid);
  } catch {
    return [pid];
  }
}

// Parents get the signal before their children, so a stopped lane starts
// nothing new while it ends.
function stopShell(child, signal = "SIGTERM") {
  if (!child.pid) return;
  for (const pid of laneProcesses(child.pid)) {
    try {
      process.kill(pid, signal);
    } catch (error) {
      if (error.code !== "ESRCH") throw error;
    }
  }
}

/** A CI runner acts only on a workflow command (`::warning …`) at the start
 *  of a line, so those lines go out as they are. */
export function labeledLine(prefix, line) {
  return /^\s*::/.test(line) ? `${line}\n` : `${prefix}${line}\n`;
}

function prefixLines(stream, prefix, write) {
  let pending = "";
  stream.setEncoding("utf8");
  stream.on("data", (chunk) => {
    const lines = (pending + chunk).split("\n");
    pending = lines.pop();
    for (const line of lines) write(labeledLine(prefix, line));
  });
  // "close" also comes when the stream is destroyed without an end, such as
  // after a failed start.
  return new Promise((resolve) => stream.once("close", () => {
    if (pending) write(labeledLine(prefix, pending));
    resolve();
  }));
}

/** Resolves with the exit status: 0, or the first failed lane's. */
export async function runSideBySide(lanes, {
  start = startShell,
  stop = stopShell,
  writeOut = (text) => process.stdout.write(text),
  writeErr = (text) => process.stderr.write(text),
  now = Date.now,
  summaryFile = process.env.GITHUB_STEP_SUMMARY,
  signals = process,
} = {}) {
  const width = Math.max(...lanes.map(({ name }) => name.length));
  const began = now();
  let failure = null;
  const running = new Set();
  const stopAll = (signal) => {
    for (const lane of running) {
      lane.stopped = true;
      stop(lane.child, signal);
    }
  };
  const onSignal = (signal) => {
    failure ??= 128 + (constants.signals[signal] ?? 1);
    stopAll("SIGTERM");
  };
  for (const signal of STOP_SIGNALS) signals.on(signal, onSignal);
  try {
    const results = await Promise.all(lanes.map(async (definition) => {
      const prefix = `[${definition.name.padEnd(width)}] `;
      const lane = { ...definition, child: start(definition.command), stopped: false };
      const laneBegan = now();
      running.add(lane);
      const output = Promise.all([
        prefixLines(lane.child.stdout, prefix, writeOut),
        prefixLines(lane.child.stderr, prefix, writeErr),
      ]);
      const [code, signal] = await new Promise((resolve) => {
        lane.child.once("error", (error) => {
          writeErr(`${prefix}${error.message}\n`);
          resolve([1, null]);
        });
        lane.child.once("close", (exitCode, exitSignal) => resolve([exitCode, exitSignal]));
      });
      await output;
      running.delete(lane);
      if (lane.stopped && code === 0) lane.stopped = false;
      if (code !== 0 && !lane.stopped && failure === null) {
        failure = code ?? 128 + (constants.signals[signal] ?? 1);
        writeErr(`${prefix}${outcome({ code, signal })}; stopping the other lanes.\n`);
        stopAll("SIGTERM");
      }
      return { name: lane.name, code, signal, stopped: lane.stopped, elapsed: now() - laneBegan };
    }));
    const report = timingReport(results, now() - began);
    writeOut(report.text);
    if (summaryFile) fs.appendFileSync(summaryFile, report.markdown);
    return failure ?? 0;
  } finally {
    for (const signal of STOP_SIGNALS) signals.off(signal, onSignal);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  let lanes;
  try {
    lanes = parseLanes(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exit(2);
  }
  runSideBySide(lanes).then(
    (status) => { process.exitCode = status; },
    (error) => { console.error(`Side by side failed: ${error.message}`); process.exitCode = 1; },
  );
}
