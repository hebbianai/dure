// What Dure does with an agent whose answer a lost connection cut off (#4529):
// it goes on by itself once the provider answers again, told once that its
// answer was cut off, and the agent that started it hears of no failure.
//
// Usage: node scripts/qa/lost-connection-smoke.mjs <backend bundle> [case...]
//   case: claude-terminal, claude-chat, codex-terminal, codex-chat (default all).
// Reads what the account-switch acceptance run does. Run it in a disposable
// container, as `DURE_QA_RUN=lost-connection-smoke.mjs
// scripts/qa/account-switch-acceptance-container.sh` does.
//
// Each case runs the real program on a stand-in provider, headless. The
// connection breaks in the middle of the agent's first answer and stays lost
// past the first try. Prints what each case saw as JSON and exits 1 unless all
// held.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { PROVIDERS, caseContext, prepareCase, startAgent, stopCase, unpackedBundle, which } from "./lib/bundle-case.mjs";
import { restrictQaUmask } from "./lib/bundle-permissions.mjs";
import { until } from "./lib/until.mjs";

const CASES = ["claude", "codex"].flatMap((provider) =>
  ["terminal", "chat"].map((runtime) => ({ name: `${provider}-${runtime}`, provider, runtime })));
const TASK = "QA-TASK";
const MANAGER = "QA-MANAGER";
const TOLD = "Your last answer was cut off by a lost connection or a fault at the provider.";
/** Longer than Codex's own five tries, Dure's first wait and one look at the
 * provider that finds nothing. */
const LOST_MS = 75_000;
/** Dure looks again every 15 seconds. */
const GOES_ON_WITHIN_MS = 60_000;
/** What the agent that started it heard since its own task: Codex puts entries
 * of its own before that. */
const heard = (told) => told.slice(told.findIndex((said) => said.includes(MANAGER)) + 1);
/** Anything sent twice arrives by then. */
const SETTLE_MS = 45_000;

/** The stand-in model's agents, and the connection they share. */
class Connection {
  marks = {};
  cutAt = null;
  backAt = null;
  /** What each agent was asked, by who said it, at its latest answer. */
  told = { worker: [], manager: [] };
  finished = 0;
  toldWhileLost = false;
  limited = () => false;
  settle = () => {};
  hold = () => Promise.resolve();

  /** Whether the connection is lost; the task's first request loses it. */
  lost(conversation = []) {
    const asked = conversation.filter((entry) => entry.from === "person").map((entry) => entry.text);
    if (this.cutAt === null && asked.some((text) => text.includes(TASK))) this.cutAt = Date.now();
    const lost = this.cutAt !== null && this.backAt === null;
    if (lost && asked.some((text) => text.includes(TOLD))) this.toldWhileLost = true;
    return lost;
  }

  decide(conversation) {
    const asked = conversation.filter((entry) => entry.from === "person").map((entry) => entry.text);
    const who = asked.some((text) => text.includes(TASK)) ? "worker" : "manager";
    if (who === "worker" || asked.some((text) => text.includes(MANAGER))) this.told[who] = asked;
    if (who === "worker") this.finished += 1;
    return { step: { say: who === "worker" ? "QA-FINISHED" : "Noted." } };
  }
}

async function scenario(spec, context, agents) {
  const connection = context.agent;
  const manager = await startAgent(spec, context, "manager", null, `${MANAGER}: wait for your helper.`);
  agents.push(manager);
  const worker = await startAgent(spec, context, "worker", manager, `${TASK}: say that you finished.`);
  agents.push(worker);
  await until(() => connection.cutAt, "the agent never asked the provider", { timeoutMs: 120_000 });
  await delay(LOST_MS);
  const { json: listed } = await context.dure(["ls"], { allowFailure: true });
  context.log({ whileLost: listed });
  const heardWhileLost = heard(connection.told.manager).length;
  connection.backAt = Date.now();
  await until(() => connection.finished > 0, "x", { timeoutMs: GOES_ON_WITHIN_MS }).catch(() => {});
  await delay(SETTLE_MS);
  context.log({ told: connection.told, wentOnAfterMs: Date.now() - connection.backAt - SETTLE_MS });
  const times = (text) => connection.told.worker.filter((said) => said.includes(text)).length;
  return {
    waitedForTheProvider: !connection.toldWhileLost,
    wentOn: connection.finished === 1,
    toldOnce: times(TOLD) === 1,
    taskNotSentAgain: times(TASK) === 1,
    // A terminal agent is told only that there is a message: the one it may
    // get says that the work is done.
    managerHeardNoFailure: heardWhileLost === 0 && heard(connection.told.manager).length <= 1 &&
      !connection.told.manager.some((said) => /failed|cut off/iu.test(said)),
  };
}

async function runCase(spec, setup) {
  const context = caseContext(setup.out, spec.name);
  context.agent = new Connection();
  const agents = [];
  try {
    await prepareCase(spec, context, setup);
    return { case: spec.name, ...await scenario(spec, context, agents) };
  } catch (error) {
    return { case: spec.name, held: false, stopped: error.said ?? String(error?.message ?? error) };
  } finally {
    await stopCase(context, agents);
  }
}

async function main() {
  restrictQaUmask();
  const [bundle, ...names] = process.argv.slice(2);
  const cases = CASES.filter((spec) => names.length === 0 || names.includes(spec.name));
  if (!bundle || cases.length < names.length) {
    throw new Error(`usage: node scripts/qa/lost-connection-smoke.mjs <backend bundle> [${CASES.map((spec) => spec.name).join("|")}...]`);
  }
  const out = process.env.DURE_QA_OUT ? path.resolve(process.env.DURE_QA_OUT) : fs.mkdtempSync(path.join(os.tmpdir(), "dure-lost-connection-"));
  fs.mkdirSync(out, { recursive: true });
  const binaries = {};
  for (const provider of new Set(cases.map((spec) => spec.provider))) {
    binaries[provider] = await which(provider, PROVIDERS[provider].variable);
  }
  const runtime = process.env.DURE_QA_CLAUDE_CHAT_RUNTIME;
  const setup = { out, binaries, bin: await unpackedBundle(bundle, out), claudeChatRuntime: runtime ? path.resolve(runtime) : null };
  const results = await Promise.all(cases.map((spec) => runCase(spec, setup)));
  for (const result of results) console.log(JSON.stringify(result));
  process.exit(results.every((result) => Object.values(result).every(Boolean)) ? 0 : 1);
}

await main();
