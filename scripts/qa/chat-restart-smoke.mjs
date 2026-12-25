// What a backend start does with a Chat whose process ended (#3248): one that
// nothing waits for stays ended and takes the next message; one with a prompt it
// scheduled for itself pending comes back and runs that prompt; one that still
// runs is kept as it is.
//
// Usage: node scripts/qa/chat-restart-smoke.mjs <backend bundle>
// Reads DURE_QA_CLAUDE_BIN, DURE_QA_CLAUDE_CHAT_RUNTIME and DURE_QA_OUT as the
// account-switch acceptance run does. Linux only: it finds a Chat's processes
// by their environment. Run it in a disposable container, as
// `DURE_QA_RUN=chat-restart-smoke.mjs scripts/qa/account-switch-acceptance-container.sh`
// does.
//
// Three real Claude Chats run on a stand-in model, headless. The backend is
// killed, then the processes of two of the Chats, and a `dure` command starts
// the next backend. Prints what it saw as JSON and exits 1 unless all held.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { PROVIDERS, caseContext, prepareCase, startAgent, stopCase, unpackedBundle, which } from "./lib/bundle-case.mjs";
import { restrictQaUmask } from "./lib/bundle-permissions.mjs";
import { carries, processesCarrying } from "./lib/disposable-root-processes.mjs";
import { until } from "./lib/until.mjs";

const SPEC = { name: "chat-restart", provider: "claude", runtime: "chat" };
const SCHEDULE = "QA-SCHEDULE";
const TICK = "QA-TICK";
/** A backend start has decided about each Chat long before this. */
const SETTLE_MS = 20_000;

/** The stand-in model's agent: it schedules a prompt each minute when asked to
 * and answers everything else, and keeps when it answered what. */
const agent = {
  marks: {},
  answered: [],
  limited: () => false,
  settle: () => {},
  hold: () => Promise.resolve(),
  decide(conversation) {
    const last = conversation.at(-1);
    const scheduled = conversation.some((entry) => entry.call?.name === "CronCreate");
    if (!scheduled && conversation.some((entry) => entry.from === "person" && entry.text.includes(SCHEDULE))) {
      return { step: { tool: { name: "CronCreate", input: { cron: "* * * * *", prompt: TICK, recurring: true } } } };
    }
    this.answered.push({ at: Date.now(), text: last?.from === "person" ? last.text : `(${last?.from})` });
    return { step: { say: "Noted." } };
  },
  /** How often it answered `text` since `since`. */
  count(text, since = 0) {
    return this.answered.filter((answer) => answer.at >= since && answer.text.includes(text)).length;
  },
};

/** The processes of one Chat's session. */
const processesOf = (context, agentId) => processesCarrying([`DURE_AGENT_ID=${agentId}`])
  .filter((pid) => carries(pid, context.marks)).sort((left, right) => left - right);

function kill(pids) {
  for (const pid of pids) {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      // It exited with another of them.
    }
  }
}

const backendRecord = (context) =>
  JSON.parse(fs.readFileSync(path.join(context.home, ".dure", "backend", "control-plane.json"), "utf8")).processId;

/** How often the Chat's conversation says that its session ended. */
async function sessionEnds(context, agentId) {
  const { json, stdout } = await context.dure(["transcript", agentId, "--all"]);
  context.log({ transcript: agentId, json });
  return (stdout.match(/"kind":\s*"session_exited"/gu) ?? []).length;
}

async function scenario(context, chats) {
  for (const [name, prompt] of [["ended", "QA-ENDED"], ["scheduled", SCHEDULE], ["running", "QA-RUNNING"]]) {
    chats[name] = await startAgent(SPEC, context, name, null, `${prompt}: you are a quiet QA agent.`);
  }
  await until(() => agent.count("QA-ENDED") && agent.count("QA-RUNNING") && agent.count("(tool)"),
    "the Chats did not finish their first turns", { timeoutMs: 120_000 });
  await delay(5_000);
  const before = Object.fromEntries(Object.entries(chats).map(([name, id]) => [name, processesOf(context, id)]));
  context.log({ before });
  for (const [name, pids] of Object.entries(before)) assert.ok(pids.length > 0, `the ${name} Chat has no process`);

  // The backend goes first, so nothing sees the two Chats end.
  const backend = backendRecord(context);
  assert.ok(carries(backend, context.marks), "the recorded backend is not this case's");
  kill([backend]);
  await until(() => !fs.existsSync(`/proc/${backend}`) || !carries(backend, context.marks), "the backend did not end");
  kill([...before.ended, ...before.scheduled]);
  await until(() => [chats.ended, chats.scheduled].every((id) => processesOf(context, id).length === 0),
    "the two Chats' processes did not end");
  const restartedAt = Date.now();
  await until(async () => (await context.dure(["projects", "list"], { allowFailure: true })).code === 0,
    "no backend started again", { timeoutMs: 60_000, intervalMs: 1_000 });
  assert.notEqual(backendRecord(context), backend);

  const seen = {};
  await until(() => agent.count(TICK, restartedAt) > 0, "x", { timeoutMs: 150_000, intervalMs: 500 }).catch(() => {});
  await delay(SETTLE_MS);
  seen.scheduledRuns = processesOf(context, chats.scheduled).length > 0;
  seen.scheduledPromptRan = agent.count(TICK, restartedAt) > 0;
  seen.endedStaysEnded = processesOf(context, chats.ended).length === 0;
  seen.endedSaysSo = await sessionEnds(context, chats.ended) === 1;
  seen.runningIsKept = JSON.stringify(processesOf(context, chats.running)) === JSON.stringify(before.running);

  // The ended Chat takes the next message, on the same conversation, once.
  const sent = await context.dure(["send", chats.ended, "--track", "QA-AGAIN: answer once."], { allowFailure: true });
  seen.messageTaken = sent.code === 0;
  await until(() => agent.count("QA-AGAIN") > 0, "x", { timeoutMs: 60_000 }).catch(() => {});
  await delay(5_000);
  seen.messageAnsweredOnce = agent.count("QA-AGAIN") === 1;
  return seen;
}

async function main() {
  restrictQaUmask();
  assert.equal(process.platform, "linux", "this smoke needs /proc");
  const [bundle] = process.argv.slice(2);
  if (!bundle) throw new Error("usage: node scripts/qa/chat-restart-smoke.mjs <backend bundle>");
  const out = process.env.DURE_QA_OUT ? path.resolve(process.env.DURE_QA_OUT) : fs.mkdtempSync(path.join(os.tmpdir(), "dure-chat-restart-"));
  fs.mkdirSync(out, { recursive: true });
  const runtime = process.env.DURE_QA_CLAUDE_CHAT_RUNTIME;
  const setup = {
    out, bin: await unpackedBundle(bundle, out),
    binaries: { claude: await which("claude", PROVIDERS.claude.variable) },
    claudeChatRuntime: runtime ? path.resolve(runtime) : null,
  };
  const context = caseContext(out, SPEC.name);
  context.agent = agent;
  const chats = {};
  let seen;
  try {
    await prepareCase(SPEC, context, setup);
    seen = await scenario(context, chats);
  } finally {
    context.log({ answered: agent.answered, chats });
    await stopCase(context, Object.values(chats));
  }
  console.log(JSON.stringify({ smoke: SPEC.name, ...seen }));
  process.exit(Object.values(seen).every(Boolean) ? 0 : 1);
}

await main();
