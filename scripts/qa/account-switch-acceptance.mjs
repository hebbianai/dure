// Acceptance run for an account switch (#2675): an agent with an unfinished
// task, a background job and an unread inbox message is switched to another
// account with `dure runs switch-account --when-idle`, and nobody touches it.
// It passes only on what the agent then does (switch-acceptance-verdict.mjs).
//
// Usage: node scripts/qa/account-switch-acceptance.mjs <backend bundle> [case...]
//   <backend bundle>: a Dure_backend_<version>_<os>_<arch>.tar.gz, or the
//   folder it unpacks to (the one holding dure-cli/).
//   case: claude-terminal, claude-chat, codex-terminal, codex-chat, and
//   claude-terminal-limit and claude-chat-limit, where the old account reaches
//   its usage limit as the job ends (default all).
// Reads DURE_QA_CLAUDE_BIN and DURE_QA_CODEX_BIN (default: claude and codex on
// PATH), DURE_QA_CLAUDE_CHAT_RUNTIME (a Dure home whose runtimes/claude-code
// holds the runtime the bundle pins, as `dure backend prepare` leaves it; a
// run without network needs it) and DURE_QA_OUT (where each case keeps its home and
// report; default a new temporary folder). Prints the provider versions and
// one line per case, writes them to results.json in DURE_QA_OUT, and exits 1
// unless all passed. account-switch-acceptance-container.sh runs it as the
// release check does.
//
// Each case installs the bundle in a home of its own, starts a backend and
// stand-in models there (no sign-in, nothing leaves the computer), and runs
// a manager, the agent and the agent's child on one account. Run it where
// nothing else runs as this user, such as a disposable container: Linux, or
// macOS untested.
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { BackendTransportError } from "../../cli/lib/backend-transport-error.mjs";
import {
  FROM, PROVIDERS, Stop, TO, caseContext, execute, jsonOf, prepareCase, startAgent, stopCase, unpackedBundle, which,
} from "./lib/bundle-case.mjs";
import { restrictQaUmask } from "./lib/bundle-permissions.mjs";
import { jobCommands, messageText, taskMarks, taskPrompt } from "./lib/switch-acceptance-agent.mjs";
import { CASES } from "./lib/switch-acceptance-cases.mjs";
import { ScriptedAgent } from "./lib/switch-acceptance-models.mjs";
import { verdict, verdictLine } from "./lib/switch-acceptance-verdict.mjs";

/** How long the job runs: longer than the first turn, shorter than the wait. */
const JOB_SECONDS = 60;
/** The switch's own --timeout. */
const SWITCH_TIMEOUT_SECONDS = 300;
/** How long a case watches after it asks for the switch, then ends by itself. */
const CASE_SECONDS = 420;
/** How long the agent's first turn waits for the switch to meet it. */
const FIRST_WAIT_SECONDS = 60;
/** How long a case still watches once the switch and the task have ended,
 * for anything delivered twice. */
const SETTLE_SECONDS = 45;

/** The account and manager the backend records for `agent`. */
async function recorded(context, agent) {
  const { json } = await context.dure(["runs", "show", agent], { allowFailure: true });
  context.log({ shown: agent, manager: json?.manager, managerLink: json?.managerLink, error: json?.error });
  const reference = json?.runtime?.receipt?.executionProfile?.reference_id ?? null;
  return {
    account: reference?.replace(/^[a-z]+-/u, "") ?? null,
    manager: json?.manager?.agentId ?? null,
  };
}

/** Whether `error` says no more than the CLI's own words for its code: the
 * cause stays unnamed, and no next step follows. */
function bareError(error) {
  const generic = new BackendTransportError(error.code).message;
  return typeof error.message === "string" && error.message.startsWith(generic) &&
    !error.message.slice(generic.length).includes(". ");
}

/** `dure runs switch-account --when-idle`, watched: what it printed last and
 * how it ended, while it runs. `waited` resolves when it first says it waits. */
function startSwitch(context, agent, account) {
  const started = Date.now();
  const watch = { state: "waiting", said: "", bare: false, waitedFor: null, waitedSaying: "", exit: null, seconds: 0 };
  let waits;
  watch.waited = new Promise((resolve) => { waits = resolve; });
  const child = spawn(path.join(context.home, ".local/bin/dure"), ["runs", "switch-account", agent, "--account", account,
    "--confirm-restart", "--when-idle", "--timeout", String(SWITCH_TIMEOUT_SECONDS), "--json"],
  { env: context.environment, cwd: context.project, stdio: ["ignore", "pipe", "pipe"] });
  let stdout = "";
  // With --json, every line it prints while it waits is a JSON object.
  const said = (line) => {
    const parsed = jsonOf(line);
    return parsed?.error?.message ?? parsed?.message ?? line.trim();
  };
  child.stdout.on("data", (bytes) => { stdout += bytes; });
  child.stderr.on("data", (bytes) => {
    for (const line of String(bytes).split("\n").filter((text) => text.trim())) {
      watch.said = said(line);
      const event = jsonOf(line);
      if (event?.kind === "dure.runs.switch_account.waiting") {
        Object.assign(watch, { waitedFor: event.error?.reasonCode ?? null, waitedSaying: watch.said });
        waits();
      }
      context.log({ switching: line.slice(0, 1000) });
    }
  });
  watch.ended = new Promise((resolve) => child.on("close", (code) => {
    watch.exit = code;
    watch.seconds = Math.round((Date.now() - started) / 1000);
    const result = jsonOf(stdout);
    // Stopped by the case at its time limit: still waiting, whatever it exits with.
    if (!watch.interrupted) watch.state = code === 0 && result?.ok !== false ? "switched" : code === 124 ? "timed_out" : "refused";
    const error = result?.error;
    if (error) {
      watch.said = `${error.message} [${error.remoteCode ?? error.code}]`;
      watch.bare = bareError(error);
    } else if (stdout.trim()) {
      watch.said = stdout.trim().slice(0, 600);
    }
    context.log({ switched: watch.state, exit: code, stdout: stdout.slice(0, 4000) });
    resolve();
  }));
  watch.stop = async () => {
    if (watch.exit !== null) return;
    watch.interrupted = true;
    child.kill("SIGINT");
    await watch.ended;
  };
  return watch;
}

async function runCase(spec, setup) {
  const nonce = randomUUID().slice(0, 8);
  const marks = taskMarks(nonce);
  const context = caseContext(setup.out, spec.name);
  const provider = PROVIDERS[spec.provider];
  const jobResult = path.join(context.project, `.qa-job-${nonce}.out`);
  context.agent = new ScriptedAgent({ marks, polls: provider.polls, onStep: (step) => context.log({ step }),
    commands: jobCommands(marks, jobResult, { seconds: JOB_SECONDS, detached: provider.detached }),
    limit: spec.limit ? { account: FROM, after: () => fs.existsSync(jobResult) } : null });
  const observation = {
    accounts: { from: FROM, to: TO }, stopped: null, switch: { state: "waiting", seconds: 0, said: "" },
    finalAccount: null, done: null, steps: [], reads: { message: 0, task: 0 }, limit: null,
    links: { managerKept: false, childKept: false },
  };
  let stage = "setup";
  const agents = [];
  let move;
  try {
    await prepareCase(spec, context, setup);
    stage = "start";
    const manager = await startAgent(spec, context, "manager", null, "QA-QUIET: you are the manager.");
    agents.push(manager);
    const worker = await startAgent(spec, context, "worker", manager, taskPrompt(marks));
    agents.push(worker);
    stage = "task";
    if (!await context.agent.step((step) => step.kind === "end first turn", 180_000)) {
      throw new Stop(`the agent never started its job; its steps: ${context.agent.steps.map((step) => step.kind).join(", ") || "none"}`);
    }
    stage = "start";
    const child = await startAgent(spec, context, "helper", worker, "QA-QUIET: you are the helper.");
    agents.push(child);
    const before = { worker: await recorded(context, worker), child: await recorded(context, child) };
    context.log({ before });
    stage = "message";
    await context.dure(["send", worker, "--track", "--from", "manager", messageText(marks)]);
    stage = "switch";
    move = startSwitch(context, worker, `${spec.provider}-${TO}`);
    // The switch's first try meets the running turn; then the turn ends.
    const met = await Promise.race([move.waited.then(() => "it waited"), move.ended.then(() => "it ended"),
      delay(FIRST_WAIT_SECONDS * 1000, `${FIRST_WAIT_SECONDS} s without a wait`, { ref: false })]);
    context.log({ turnReleased: met });
    context.agent.release();
    const deadline = Date.now() + CASE_SECONDS * 1000;
    await Promise.race([move.ended, delay(CASE_SECONDS * 1000, undefined, { ref: false })]);
    await context.agent.step((step) => step.kind === "finish", Math.max(0, deadline - Date.now()));
    await move.stop();
    // Anything delivered twice arrives now, with the agent idle on its account.
    await delay(SETTLE_SECONDS * 1000);
    const after = { worker: await recorded(context, worker), child: await recorded(context, child) };
    context.log({ after });
    observation.finalAccount = after.worker.account;
    observation.links = {
      managerKept: after.worker.manager === manager && before.worker.manager === manager, manager: after.worker.manager,
      childKept: after.child.manager === worker && before.child.manager === worker, childManager: after.child.manager,
    };
  } catch (error) {
    if (!(error instanceof Stop)) context.log({ error: String(error?.stack ?? error) });
    observation.stopped = { stage, said: error.said ?? String(error?.message ?? error) };
  } finally {
    await move?.stop();
    if (move) {
      const { state, seconds, said, bare, waitedFor, waitedSaying } = move;
      observation.switch = { state, seconds, said, bare, waitedFor, waitedSaying };
    }
    // What the agent did by now; stopping its agents below may wake it again.
    observation.steps = [...context.agent.steps];
    if (spec.limit) observation.limit = { hits: observation.steps.filter((step) => step.kind === "limit").length };
    const done = observation.steps.find((step) => step.kind === "finish");
    observation.done = done ? { account: done.account } : null;
    for (const step of observation.steps) {
      observation.reads.message = Math.max(observation.reads.message, step.reads.message);
      observation.reads.task = Math.max(observation.reads.task, step.reads.task);
    }
    await stopCase(context, agents);
  }
  const result = verdict(observation);
  context.log({ observation, result });
  return { name: spec.name, result };
}

/** What `binary --version` says, on one line. */
async function providerVersion(binary) {
  const { stdout } = await execute(binary, ["--version"], { timeout: 30_000 }).catch(() => ({ stdout: "" }));
  return stdout.trim().split("\n")[0] || "unknown";
}

async function main() {
  restrictQaUmask();
  const [bundle, ...names] = process.argv.slice(2);
  if (!bundle) throw new Error("usage: node scripts/qa/account-switch-acceptance.mjs <backend bundle> [case...]");
  const cases = names.length > 0 ? names.map((name) => CASES.find((spec) => spec.name === name) ?? (() => {
    throw new Error(`unknown case ${name}; cases: ${CASES.map((spec) => spec.name).join(", ")}`);
  })()) : CASES;
  const out = process.env.DURE_QA_OUT ? path.resolve(process.env.DURE_QA_OUT) : fs.mkdtempSync(path.join(os.tmpdir(), "dure-switch-acceptance-"));
  fs.mkdirSync(out, { recursive: true });
  const binaries = {};
  for (const provider of new Set(cases.map((spec) => spec.provider))) {
    binaries[provider] = await which(provider, PROVIDERS[provider].variable);
  }
  const setup = {
    out, binaries, bin: await unpackedBundle(bundle, out),
    claudeChatRuntime: process.env.DURE_QA_CLAUDE_CHAT_RUNTIME ? path.resolve(process.env.DURE_QA_CLAUDE_CHAT_RUNTIME) : null,
  };
  const dure = path.basename(path.dirname(setup.bin));
  const providers = Object.fromEntries(await Promise.all(Object.entries(binaries).map(async ([provider, binary]) =>
    [provider, await providerVersion(binary)])));
  const versions = Object.entries(providers).map(([provider, version]) => `${provider} ${version}`).join(", ");
  console.log(`Account switch acceptance: ${dure} with ${versions}, records in ${out}`);
  const results = await Promise.all(cases.map((spec) => runCase(spec, setup)));
  for (const { name, result } of results) console.log(verdictLine(name, result));
  fs.writeFileSync(path.join(out, "results.json"), `${JSON.stringify({ schemaVersion: 1, dure, providers,
    cases: results.map(({ name, result }) => ({ name, ...result })) }, null, 2)}\n`);
  // A detached job may still run; it ends by itself and keeps nothing open here.
  process.exit(results.every(({ result }) => result.outcome === "passed") ? 0 : 1);
}

await main();
