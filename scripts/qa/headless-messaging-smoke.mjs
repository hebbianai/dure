#!/usr/bin/env node
// Two agents on a Linux backend that no app ever ran on message each other
// (#1804): a terminal agent and a Chat agent, by name and by Agent ID, each
// way and from outside both, and each receives every message once. The
// backend starts in a disposable HOME, DURE_HOME, TMPDIR and
// HMUX_DISCOVERY_ROOT; no app runs, and nothing writes the managed provider
// integration but the backend itself. The providers are the repository's
// fakes: the terminal Claude in scripts/qa/fake-provider and the Agent SDK
// CLI the control plane's tests use, so no account is ever used.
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
//   --evidence DIR        where to write log.txt and summary.json (default: a
//                         new temporary folder)
//   --keep                keep the disposable root for inspection
// Needs Linux (its processes are found under /proc), git and python3, which
// the fake terminal Claude runs. Exits 0 only when every check passed, 1 when
// one failed, 2 on bad arguments.
//
// Without --cli or --control-plane the bundle runs as shipped, with its own
// Node. Laying either over it changes files the bundle's install.json
// records, so the CLI would refuse to bind to it: the copy then runs without
// install.json and bin/node, on the bundle's Node from outside the copy, and
// the `dure` the terminal launch puts on an agent's PATH cannot start. The
// fake providers never run it.
//
// The messages "from" an agent are sent with that agent's environment, as its
// terminal or a Chat agent's tool shell gives it (HMUX_SESSION_ID or
// DURE_AGENT_ID); the fakes run no commands themselves. Each must arrive with
// the dure send header naming that agent by its Run, as no app lists it, and a
// message from outside any agent as "unregistered". A send to a name this
// backend has no agent by is refused, naming dure send --to-client.
//
// Afterwards it stops the agents, then the backend by the process ID its
// record names when that process carries this run's root, then any process
// still carrying this run's discovery root or HOME. It removes the backend's
// /tmp alias that points into the root, and the root.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const USAGE = "usage: node scripts/qa/headless-messaging-smoke.mjs --bundle DIR [--cli DIR] " +
  "[--control-plane FILE] [--evidence DIR] [--keep]\n";
const usage = (message) => {
  process.stderr.write(`${message}\n${USAGE}`);
  process.exit(2);
};
let options;
try {
  ({ values: options } = parseArgs({
    options: {
      bundle: { type: "string" }, cli: { type: "string" }, "control-plane": { type: "string" },
      evidence: { type: "string" }, keep: { type: "boolean", default: false }, help: { type: "boolean", short: "h" },
    },
  }));
} catch (error) {
  usage(error.message);
}
if (options.help) {
  process.stdout.write(USAGE);
  process.exit(0);
}
if (process.platform !== "linux") usage("This smoke runs on Linux only.");
if (!options.bundle) usage("--bundle is required.");
const bundle = path.resolve(options.bundle);
for (const file of ["dure.mjs", "node", "dure-control-plane", "hmux", "hmux-runtime", "provider-drivers"]) {
  if (!fs.existsSync(path.join(bundle, "bin", file))) usage(`--bundle has no bin/${file}.`);
}
const cli = options.cli && path.resolve(options.cli);
if (cli && !(fs.existsSync(path.join(cli, "dure.mjs")) && fs.existsSync(path.join(cli, "lib")))) {
  usage("--cli needs dure.mjs and lib/.");
}
const controlPlane = options["control-plane"] && path.resolve(options["control-plane"]);
if (controlPlane && !fs.existsSync(controlPlane)) usage("--control-plane does not exist.");
for (const tool of ["git", "python3"]) {
  if (spawnSync(tool, ["--version"]).status !== 0) usage(`This smoke needs ${tool}.`);
}

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const fixtures = path.join(repository, "crates", "dure-app", "control-plane", "tests", "fixtures");
const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-headless-messaging-"));
const evidence = options.evidence ? path.resolve(options.evidence)
  : fs.mkdtempSync(path.join(os.tmpdir(), "dure-headless-messaging-evidence-"));
fs.mkdirSync(evidence, { recursive: true });
const logFile = path.join(evidence, "log.txt");
fs.writeFileSync(logFile, "");
const log = (line) => fs.appendFileSync(logFile, `${line}\n`);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// The copy is named for the build a shipped bundle's install.json records,
// as its version folder is.
const recordedBuild = (() => {
  try {
    return JSON.parse(fs.readFileSync(path.join(bundle, "install.json"), "utf8")).buildId;
  } catch {
    return undefined;
  }
})();
const install = path.join(root, "versions",
  typeof recordedBuild === "string" && /^[A-Za-z0-9._+-]+$/.test(recordedBuild) ? recordedBuild : path.basename(bundle));
const bin = path.join(install, "bin");
const overlaid = Boolean(cli || controlPlane);
const node = overlaid ? path.join(bundle, "bin", "node") : path.join(bin, "node");
const home = path.join(root, "home");
const dureHome = path.join(home, ".dure");
const discovery = path.join(root, "discovery");
const project = path.join(root, "project");
const fakeBin = path.join(root, "fakebin");
const capture = path.join(root, "capture");
const pathVariable = `${fakeBin}:${bin}:/usr/local/bin:/usr/bin:/bin`;
const environment = {
  HOME: home, DURE_HOME: dureHome, DURE_APP_CHANNEL: "headless-messaging",
  PATH: pathVariable, SHELL: "/bin/bash", USER: os.userInfo().username, LOGNAME: os.userInfo().username,
  LANG: "C.UTF-8", TMPDIR: path.join(root, "tmp"), HMUX_DISCOVERY_ROOT: discovery,
  DURE_CONTROL_PLANE_BIN: path.join(bin, "dure-control-plane"), DURE_HMUX_BIN: path.join(bin, "hmux"),
  DURE_HMUX_RUNTIME_BIN: path.join(bin, "hmux-runtime"),
};

function dure(args, extra = {}) {
  const result = spawnSync(node, [path.join(bin, "dure.mjs"), ...args], {
    env: { ...environment, ...extra }, encoding: "utf8", timeout: 180_000, cwd: project,
  });
  log(`\n$ dure ${args.join(" ")}${Object.keys(extra).length ? ` [${Object.keys(extra).join(", ")}]` : ""}`);
  log(`exit=${result.status}${result.signal ? ` signal=${result.signal}` : ""}${result.error ? ` ${result.error.message}` : ""}`);
  if (result.stdout) log(`stdout: ${result.stdout.trimEnd().slice(0, 2000)}`);
  if (result.stderr) log(`stderr: ${result.stderr.trimEnd().slice(0, 2000)}`);
  return { ...result, stdout: result.stdout ?? "", stderr: result.stderr ?? "" };
}
const json = (result) => {
  try { return JSON.parse(result.stdout); } catch { return null; }
};

const checks = [];
const check = (name, ok, detail = "") => {
  checks.push({ name, ok: Boolean(ok), ...(detail ? { detail } : {}) });
  log(`${ok ? "PASS" : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`);
};

/** Whether process `pid` carries this run's discovery root or HOME. */
function ours(pid) {
  let variables;
  try {
    variables = fs.readFileSync(`/proc/${pid}/environ`, "utf8").split("\0");
  } catch {
    return false;
  }
  return variables.includes(`HMUX_DISCOVERY_ROOT=${discovery}`) || variables.includes(`HOME=${home}`);
}
const ownedProcesses = () => fs.readdirSync("/proc")
  .filter((entry) => /^\d+$/.test(entry) && Number(entry) !== process.pid && ours(entry)).map(Number);

/** The backend's alias under /tmp/d.<uid>, when it points into this run's root. */
function removeBackendAlias() {
  const aliases = path.join("/tmp", `d.${os.userInfo().uid}`);
  let names = [];
  try { names = fs.readdirSync(aliases); } catch { return; }
  for (const name of names) {
    const alias = path.join(aliases, name);
    try {
      if (fs.lstatSync(alias).isSymbolicLink() && fs.readlinkSync(alias).startsWith(`${root}${path.sep}`)) {
        fs.unlinkSync(alias);
      }
    } catch { /* gone meanwhile */ }
  }
}

const agents = {};
try {
  log(`# headless messaging smoke — bundle=${bundle} cli=${cli ?? "bundle"} control-plane=${controlPlane ?? "bundle"}`);
  // An install of its own, with the cli/ and control plane asked for laid
  // over its bin/. The control plane stays beside commands/.
  fs.cpSync(bundle, install, { recursive: true, verbatimSymlinks: true });
  if (overlaid) {
    fs.rmSync(path.join(install, "install.json"), { force: true });
    fs.rmSync(path.join(bin, "node"), { force: true });
  }
  if (cli) {
    fs.cpSync(path.join(cli, "lib"), path.join(bin, "lib"), { recursive: true });
    // The bundle's dure.mjs starts as a shell script ("#!/bin/sh", then a
    // "':' //" line that runs the file with the Node beside it); keep that,
    // then the cli/'s dure.mjs after its own #! line.
    const shipped = fs.readFileSync(path.join(bundle, "bin", "dure.mjs"), "utf8").split("\n");
    const launcher = shipped.findIndex((line) => line.startsWith("':' //"));
    const prelude = shipped.slice(0, launcher >= 0 ? launcher + 1 : 1);
    const source = fs.readFileSync(path.join(cli, "dure.mjs"), "utf8").split("\n").slice(1);
    fs.writeFileSync(path.join(bin, "dure.mjs"), [...prelude, ...source].join("\n"));
  }
  if (controlPlane) fs.copyFileSync(controlPlane, path.join(bin, "dure-control-plane"));
  for (const dir of [home, project, fakeBin, path.join(root, "tmp"), path.join(root, "sdk", "tests", "fixtures")]) {
    fs.mkdirSync(dir, { recursive: true });
  }
  fs.mkdirSync(discovery, { mode: 0o700 });
  for (const profile of [".profile", ".bash_profile"]) {
    fs.writeFileSync(path.join(home, profile), `export PATH="${pathVariable}"\n`);
  }
  // The project is a Git repository, made with this run's HOME so the
  // caller's Git configuration (hooks, signing) never applies.
  for (const args of [["init", "-q"], ["commit", "-q", "--allow-empty", "-m", "init"]]) {
    const git = spawnSync("git", ["-c", "user.email=qa@example.invalid", "-c", "user.name=qa", ...args],
      { cwd: project, env: environment, encoding: "utf8" });
    if (git.status !== 0) throw new Error(`git ${args[0]} failed: ${git.stderr.trim()}`);
  }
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
  check("the backend starts and registers the project", registered.status === 0, registered.stderr.trim().slice(0, 300));
  const runtime = spawnSync(node, ["fixtures/claude-runtime-install.mjs", "--runtime-root",
    path.join(dureHome, "runtimes", "claude-code"), "--source", fakeSdk],
  { cwd: path.join(root, "sdk", "tests"), env: environment, encoding: "utf8" });
  check("the fake Claude runtime installs for Chat", runtime.status === 0, (runtime.stderr ?? "").trim());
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

  /** What reached `name`: each line submitted to its terminal, or each user
   * message its conversation's turn took up (a message still held for a turn
   * does not count). */
  const received = (name) => {
    const agent = agents[name];
    if (agent.sessionId) {
      const inputs = path.join(capture, "provider-inputs", agent.sessionId);
      return (fs.existsSync(inputs) ? fs.readdirSync(inputs) : [])
        .filter((file) => /^\d{6}\.input$/.test(file))
        .map((file) => fs.readFileSync(path.join(inputs, file), "utf8"));
    }
    const entries = json(dure(["transcript", agent.agentId, "--all", "--json"]))?.entries ?? [];
    return entries.filter((item) => item.kind === "message" && item.role === "user" && !item.held &&
      typeof item.text === "string").map((item) => item.text);
  };
  /** The texts among `texts` that carry `word` after any dure send header. */
  const carrying = (texts, word) => texts.filter((text) => text.startsWith("[dure send · ") && text.endsWith(` ${word}`));
  // Who sends: no agent, or one agent's environment as its terminal or a
  // Chat agent's tool shell gives it, and the header that names it.
  const senders = {
    outside: { environment: {}, header: "[dure send · unregistered]" },
    "chatty's tool shell": { environment: { DURE_AGENT_ID: agents.chatty.agentId }, header: "[dure send · from chatty]" },
    "worker's terminal": { header: "[dure send · from worker]",
      environment: { HMUX_SESSION_ID: agents.worker.sessionId, HMUX_WORKSPACE_ID: agents.worker.workspaceId } },
  };
  const sends = [];
  for (const [from, to] of [["outside", "worker"], ["outside", "chatty"], ["chatty's tool shell", "worker"],
    ["worker's terminal", "chatty"]]) {
    for (const [by, target] of [["name", to], ["Agent ID", agents[to].agentId]]) {
      sends.push({ from, to, by, target, word: `m-${sends.length + 1}-to-${to}` });
    }
  }
  for (const send of sends) {
    const sent = dure(["send", send.target, "--json", send.word], senders[send.from].environment);
    check(`from ${send.from} to ${send.to} by ${send.by}: dure send succeeds`, sent.status === 0,
      sent.status === 0 ? "" : sent.stderr.trim().slice(0, 300));
    await sleep(2500);
  }
  // A tracked message to the Chat agent is its conversation input, which
  // dure wait --message follows until a turn takes it up.
  const trackedWord = `m-${sends.length + 1}-to-chatty`;
  const tracked = dure(["send", "chatty", "--track", "--json", trackedWord], senders["worker's terminal"].environment);
  const receiptPath = json(tracked)?.receipt?.receiptPath;
  check("from worker's terminal to chatty, tracked: dure send keeps a tracking file",
    tracked.status === 0 && Boolean(receiptPath), tracked.status === 0 ? "" : tracked.stderr.trim().slice(0, 300));
  if (receiptPath) {
    const waited = dure(["wait", "--message", receiptPath, "--timeout", "60", "--json"]);
    check("from worker's terminal to chatty, tracked: dure wait --message sees a turn take it up",
      waited.status === 0, json(waited)?.observation?.state ?? waited.stdout.trim().slice(0, 300));
    sends.push({ from: "worker's terminal", to: "chatty", by: "name, tracked", word: trackedWord });
  }
  // An agent on a computer that uses this backend is none of its own: the
  // refusal says so and names the send that reaches it there.
  for (const [how, track] of [["", []], [", tracked", ["--track"]]]) {
    const refused = dure(["send", "mac-lead", ...track, "--json", "hello"], senders["chatty's tool shell"].environment);
    const failure = json(refused)?.error;
    check(`from chatty's tool shell to an agent this backend doesn't have${how}: sends nothing and names --to-client`,
      refused.status !== 0 && failure?.deliveryState === "not_sent" &&
        failure.message.includes("dure send --to-client mac-lead"), failure?.message ?? refused.stderr.trim().slice(0, 300));
  }
  await sleep(3000);
  const reached = { worker: received("worker"), chatty: received("chatty") };
  for (const send of sends) {
    const { header } = senders[send.from];
    const arrived = carrying(reached[send.to], send.word);
    const elsewhere = carrying(reached[send.to === "worker" ? "chatty" : "worker"], send.word);
    check(`from ${send.from} to ${send.to} by ${send.by}: arrived once as ${header}, and only there`,
      arrived.length === 1 && arrived[0] === `${header} ${send.word}` && elsewhere.length === 0,
      `arrived as ${JSON.stringify(arrived)}, at the other agent ${JSON.stringify(elsewhere)}`);
  }
} catch (error) {
  check("the smoke ran to its end", false, error instanceof Error ? error.message : String(error));
} finally {
  for (const agent of Object.values(agents)) if (agent.agentId) dure(["remove", agent.agentId, "--yes"]);
  try {
    const record = JSON.parse(fs.readFileSync(path.join(dureHome, "backend", "control-plane.json"), "utf8"));
    if (Number.isSafeInteger(record.processId) && ours(record.processId)) process.kill(record.processId, "SIGTERM");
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
  removeBackendAlias();
  const failed = checks.filter((item) => !item.ok);
  fs.writeFileSync(path.join(evidence, "summary.json"), `${JSON.stringify({ ok: failed.length === 0, checks }, null, 2)}\n`);
  process.stdout.write(`${checks.length - failed.length}/${checks.length} checks passed; log: ${logFile}\n` +
    failed.map((item) => `FAIL ${item.name}${item.detail ? `: ${item.detail}` : ""}\n`).join(""));
  if (!options.keep) fs.rmSync(root, { recursive: true, force: true });
  process.exitCode = failed.length === 0 ? 0 : 1;
}
