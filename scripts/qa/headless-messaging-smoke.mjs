#!/usr/bin/env node
// Two agents on a Linux backend that no app ever ran on message each other
// (#1804): a terminal agent and a Chat agent, by name and by Agent ID, each
// way and from outside both, and each receives every message. The backend
// starts in a disposable HOME, DURE_HOME, TMPDIR and HMUX_DISCOVERY_ROOT; no
// app runs, and nothing writes the managed provider integration but the
// backend itself. The providers are the repository's fakes: the terminal
// Claude in scripts/qa/fake-provider and the Agent SDK CLI the control
// plane's tests use, so no account is ever used.
//
// usage: node scripts/qa/headless-messaging-smoke.mjs --bundle DIR [options]
//   --bundle DIR          a Dure CLI version directory, laid out as installed:
//                         bin/ (dure.mjs, node, dure-control-plane, hmux,
//                         hmux-runtime, provider-drivers) beside commands/,
//                         such as .../resources/dure-cli/versions/<version>
//                         from a Linux package
//   --cli DIR             a cli/ directory (dure.mjs and lib/) to run instead
//                         of the bundle's, such as this repository's
//   --control-plane FILE  a dure-control-plane to run instead of the bundle's
//   --evidence DIR        where to write log.txt and summary.json
//   --keep                keep the disposable root for inspection
// Needs Linux (its processes are found under /proc) and python3, which the
// fake terminal Claude runs. Exits 0 only when every message arrived once.
//
// Afterwards it stops the agents, then the backend by the process ID its
// record names, then any process still carrying this run's discovery root or
// HOME, and removes the root.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { parseArgs } from "node:util";

const { values: options } = parseArgs({
  options: {
    bundle: { type: "string" }, cli: { type: "string" }, "control-plane": { type: "string" },
    evidence: { type: "string" }, keep: { type: "boolean", default: false },
  },
});
const usage = (message) => {
  process.stderr.write(`${message}\nusage: node scripts/qa/headless-messaging-smoke.mjs --bundle DIR ` +
    "[--cli DIR] [--control-plane FILE] [--evidence DIR] [--keep]\n");
  process.exit(2);
};
if (process.platform !== "linux") usage("This smoke runs on Linux only.");
if (!options.bundle || !fs.existsSync(path.join(options.bundle, "bin", "dure.mjs"))) usage("--bundle needs bin/dure.mjs.");
if (spawnSync("python3", ["--version"]).status !== 0) usage("The fake terminal Claude needs python3.");

const repository = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..", "..");
const fixtures = path.join(repository, "crates", "dure-app", "control-plane", "tests", "fixtures");
const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-headless-messaging-"));
const evidence = options.evidence ? path.resolve(options.evidence)
  : fs.mkdtempSync(path.join(os.tmpdir(), "dure-headless-messaging-evidence-"));
fs.mkdirSync(evidence, { recursive: true });
const logFile = path.join(evidence, "log.txt");
const log = (line) => fs.appendFileSync(logFile, `${line}\n`);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// An install of its own: the bundle's files, with the cli/ and control plane
// asked for laid over its bin/. The control plane stays beside commands/,
// whose dure the terminal launch puts on the agent's PATH. Without
// install.json and the bundle's node the CLI does not bind itself to the
// bundle's recorded digests, which a laid-over cli/ would not match.
const install = path.join(root, "install");
fs.cpSync(options.bundle, install, { recursive: true, verbatimSymlinks: true });
fs.rmSync(path.join(install, "install.json"), { force: true });
fs.rmSync(path.join(install, "bin", "node"), { force: true });
const bin = path.join(install, "bin");
if (options.cli) {
  fs.cpSync(path.join(options.cli, "lib"), path.join(bin, "lib"), { recursive: true });
  // The bundle's dure.mjs starts with the line that runs it with its node.
  const prelude = fs.readFileSync(path.join(options.bundle, "bin", "dure.mjs"), "utf8").split("\n").slice(0, 2);
  const source = fs.readFileSync(path.join(options.cli, "dure.mjs"), "utf8").split("\n").slice(1);
  fs.writeFileSync(path.join(bin, "dure.mjs"), [...prelude, ...source].join("\n"));
}
if (options["control-plane"]) fs.copyFileSync(options["control-plane"], path.join(bin, "dure-control-plane"));
const node = path.join(options.bundle, "bin", "node");

const home = path.join(root, "home");
const dureHome = path.join(home, ".dure");
const discovery = path.join(root, "discovery");
const project = path.join(root, "project");
const fakeBin = path.join(root, "fakebin");
const capture = path.join(root, "capture");
for (const dir of [home, project, fakeBin, path.join(root, "tmp"), path.join(root, "sdk", "tests", "fixtures")]) {
  fs.mkdirSync(dir, { recursive: true });
}
fs.mkdirSync(discovery, { mode: 0o700 });
const pathVariable = `${fakeBin}:${bin}:/usr/local/bin:/usr/bin:/bin`;
const environment = {
  HOME: home, DURE_HOME: dureHome, DURE_APP_CHANNEL: "headless-messaging",
  PATH: pathVariable, SHELL: "/bin/bash", USER: os.userInfo().username, LOGNAME: os.userInfo().username,
  LANG: "C.UTF-8", TMPDIR: path.join(root, "tmp"), HMUX_DISCOVERY_ROOT: discovery,
  DURE_CONTROL_PLANE_BIN: path.join(bin, "dure-control-plane"), DURE_HMUX_BIN: path.join(bin, "hmux"),
  DURE_HMUX_RUNTIME_BIN: path.join(bin, "hmux-runtime"),
};
for (const profile of [".profile", ".bash_profile"]) {
  fs.writeFileSync(path.join(home, profile), `export PATH="${pathVariable}"\n`);
}

function dure(args, extra = {}) {
  const result = spawnSync(node, [path.join(bin, "dure.mjs"), ...args], {
    env: { ...environment, ...extra }, encoding: "utf8", timeout: 180_000, cwd: project,
  });
  log(`\n$ dure ${args.join(" ")}${Object.keys(extra).length ? ` [${Object.keys(extra).join(", ")}]` : ""}`);
  log(`exit=${result.status}${result.signal ? ` signal=${result.signal}` : ""}`);
  if (result.stdout) log(`stdout: ${result.stdout.trimEnd().slice(0, 2000)}`);
  if (result.stderr) log(`stderr: ${result.stderr.trimEnd().slice(0, 2000)}`);
  return result;
}
const json = (result) => {
  try { return JSON.parse(result.stdout); } catch { return null; }
};

const checks = [];
const check = (name, ok, detail = "") => {
  checks.push({ name, ok: Boolean(ok), ...(detail ? { detail } : {}) });
  log(`${ok ? "PASS" : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`);
};

/** The processes of this user that carry this run's discovery root or HOME. */
function ownedProcesses() {
  const owned = [];
  for (const entry of fs.readdirSync("/proc")) {
    if (!/^\d+$/.test(entry) || Number(entry) === process.pid) continue;
    let variables;
    try {
      variables = fs.readFileSync(`/proc/${entry}/environ`, "utf8").split("\0");
    } catch {
      continue;
    }
    if (variables.includes(`HMUX_DISCOVERY_ROOT=${discovery}`) || variables.includes(`HOME=${home}`)) {
      owned.push(Number(entry));
    }
  }
  return owned;
}

const agents = {};
try {
  log(`# headless messaging smoke — bundle=${options.bundle} cli=${options.cli ?? "bundle"} ` +
    `control-plane=${options["control-plane"] ?? "bundle"}`);
  const git = (...args) => spawnSync("git", ["-c", "user.email=qa@example.invalid", "-c", "user.name=qa", ...args],
    { cwd: project });
  git("init", "-q");
  git("commit", "-q", "--allow-empty", "-m", "init");
  // Chat: the fake Agent SDK CLI, installed as the managed Claude runtime.
  const fakeSdk = path.join(root, "fake-claude-sdk");
  fs.writeFileSync(fakeSdk,
    `#!/bin/sh\nexec "${node}" "${path.join(fixtures, "fake-claude-agent-sdk-cli.mjs")}" "$@"\n`, { mode: 0o755 });
  fs.copyFileSync(path.join(fixtures, "claude-runtime-install.mjs"),
    path.join(root, "sdk", "tests", "fixtures", "claude-runtime-install.mjs"));
  fs.symlinkSync(path.join(bin, "provider-drivers"), path.join(root, "sdk", "provider-drivers"));
  // Terminal: the fake terminal Claude first on PATH, in a folder Claude
  // records as trusted, so no trust question holds the terminal. It keeps
  // each line submitted to it under the capture folder.
  fs.writeFileSync(path.join(fakeBin, "claude"), `#!/bin/bash\nexport DURE_QA_CAPTURE_DIR="${capture}"\n` +
    `exec "${path.join(repository, "scripts", "qa", "fake-provider", "claude")}" "$@"\n`, { mode: 0o755 });
  fs.writeFileSync(path.join(home, ".claude.json"),
    JSON.stringify({ projects: { [project]: { hasTrustDialogAccepted: true } } }), { mode: 0o600 });

  // The first command starts the backend; one still switching in answers recovering.
  let registered;
  for (let attempt = 1; attempt <= 6; attempt += 1) {
    registered = dure(["projects", "register", "qa", "--path", project, "--json"]);
    if (registered.status === 0 || !registered.stdout.includes('"recovering"')) break;
    await sleep(3000);
  }
  check("the backend starts and registers the project", registered.status === 0);
  const runtime = spawnSync(node, ["fixtures/claude-runtime-install.mjs", "--runtime-root",
    path.join(dureHome, "runtimes", "claude-code"), "--source", fakeSdk],
  { cwd: path.join(root, "sdk", "tests"), env: environment, encoding: "utf8" });
  check("the fake Claude runtime installs for Chat", runtime.status === 0, runtime.stderr.trim());
  const integration = json(dure(["doctor", "--json"]))?.dependencies
    ?.find((item) => item.id === "terminal-launch-integration");
  const claude = integration?.details?.find((item) => item.provider === "claude");
  check("the backend published Claude's terminal integration", claude?.status === "current",
    JSON.stringify(claude ?? integration ?? null).slice(0, 400));

  for (const [name, runtimeKind, brief] of [["worker", "terminal", "ok worker"], ["chatty", "chat", "first brief"]]) {
    const report = json(dure(["run", "--project", "qa", "--runtime", runtimeKind, "--skip-permissions", "--no-parent",
      "--name", name, "--json", brief]));
    const summary = report?.summary ?? {};
    agents[name] = { agentId: summary.agentId, sessionId: summary.sessionId, workspaceId: summary.workspaceId };
    check(`${name} starts as a ${runtimeKind} agent`, summary.state === "succeeded" &&
      summary.interactionProfile === (runtimeKind === "chat" ? "structured_protocol" : "native_cli"),
    report?.error ? [report.error.code, report.error.reasonCode].filter(Boolean).join(": ")
      : `${summary.state}, ${summary.interactionProfile}`);
  }
  if (!agents.worker.agentId || !agents.chatty.agentId) throw new Error("an agent did not start");
  await sleep(6000);

  /** How often `word` reached `name`, after the dure send header: as a line
   * submitted to its terminal, or as a user message of its conversation. */
  const arrivals = (name, word) => {
    const agent = agents[name];
    if (agent.sessionId) {
      const inputs = path.join(capture, "provider-inputs", agent.sessionId);
      const lines = fs.existsSync(inputs)
        ? fs.readdirSync(inputs).map((file) => fs.readFileSync(path.join(inputs, file), "utf8")) : [];
      return lines.filter((line) => line.startsWith("[dure send · ") && line.endsWith(` ${word}`)).length;
    }
    const entries = json(dure(["transcript", agent.agentId, "--all", "--json"]))?.entries ?? [];
    return entries.filter((item) => item.kind === "message" && item.role === "user" &&
      item.text?.startsWith("[dure send · ") && item.text.endsWith(` ${word}`)).length;
  };
  // Who sends: nobody's agent, the Chat agent's tool shell or the terminal agent.
  const senders = {
    outside: {},
    chatty: { DURE_AGENT_ID: agents.chatty.agentId },
    worker: { HMUX_SESSION_ID: agents.worker.sessionId, HMUX_WORKSPACE_ID: agents.worker.workspaceId },
  };
  const sends = [];
  for (const [from, to] of [["outside", "worker"], ["outside", "chatty"], ["chatty", "worker"], ["worker", "chatty"]]) {
    for (const [by, target] of [["name", to], ["id", agents[to].agentId]]) {
      sends.push({ from, to, by, target, word: `m-${from}-to-${to}-by-${by}` });
    }
  }
  for (const send of sends) {
    const sent = dure(["send", send.target, "--json", send.word], senders[send.from]);
    send.receipt = json(sent)?.receipt ?? null;
    check(`${send.from} → ${send.to} by ${send.by}: dure send succeeds`, sent.status === 0,
      sent.status === 0 ? "" : sent.stderr.trim().slice(0, 300));
    await sleep(2500);
  }
  // A tracked message to the Chat agent is its conversation input, which
  // dure wait --message follows until a turn takes it up.
  const tracked = dure(["send", "chatty", "--track", "--json", "m-worker-to-chatty-tracked"], senders.worker);
  const receiptPath = json(tracked)?.receipt?.receiptPath;
  check("worker → chatty --track: dure send keeps a tracking file", tracked.status === 0 && Boolean(receiptPath),
    tracked.status === 0 ? "" : tracked.stderr.trim().slice(0, 300));
  if (receiptPath) {
    const waited = dure(["wait", "--message", receiptPath, "--timeout", "60", "--json"]);
    check("worker → chatty --track: dure wait --message sees a turn take it up", waited.status === 0,
      json(waited)?.observation?.state ?? waited.stdout.trim().slice(0, 300));
    sends.push({ from: "worker", to: "chatty", by: "name, tracked", word: "m-worker-to-chatty-tracked" });
  }
  await sleep(3000);
  for (const send of sends) {
    const count = arrivals(send.to, send.word);
    check(`${send.from} → ${send.to} by ${send.by}: arrived once`, count === 1, `seen ${count}`);
  }
} catch (error) {
  check("the smoke ran to its end", false, error instanceof Error ? error.message : String(error));
} finally {
  for (const agent of Object.values(agents)) if (agent.agentId) dure(["stop", agent.agentId, "--yes"]);
  try {
    const record = JSON.parse(fs.readFileSync(path.join(dureHome, "backend", "control-plane.json"), "utf8"));
    if (Number.isSafeInteger(record.processId)) process.kill(record.processId, "SIGTERM");
  } catch {
    // No backend record: nothing started one, or it is already gone.
  }
  await sleep(2000);
  for (const signal of ["SIGTERM", "SIGKILL"]) {
    for (const pid of ownedProcesses()) {
      try { process.kill(pid, signal); } catch { /* it exited */ }
    }
    await sleep(1000);
  }
  const failed = checks.filter((item) => !item.ok);
  fs.writeFileSync(path.join(evidence, "summary.json"), `${JSON.stringify({ ok: failed.length === 0, checks }, null, 2)}\n`);
  process.stdout.write(`${checks.length - failed.length}/${checks.length} checks passed; log: ${logFile}\n` +
    failed.map((item) => `FAIL ${item.name}${item.detail ? `: ${item.detail}` : ""}\n`).join(""));
  if (!options.keep) fs.rmSync(root, { recursive: true, force: true });
  process.exitCode = failed.length === 0 ? 0 : 1;
}
