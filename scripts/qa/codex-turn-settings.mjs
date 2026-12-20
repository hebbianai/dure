#!/usr/bin/env node
// Asks a real Codex whether a Chat still takes a model and effort pick from its next turn, without a restart, as
// Dure's Codex Chat counts on (#2718): the turn runs at what `turn/start` names, the account's config.toml stays as it
// was, and Codex confirms the pick. It confirms by `thread/settings/updated` where it sends that, and by the turn's
// `turn_context` in its rollout in every version. No sign-in and no model: a stand-in answers Codex's model requests.
//
// usage: codex-turn-settings.mjs [codex executable]   (default: `codex` on PATH)
import { execFile } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { appServer, standInModel } from "./lib/codex-app-server.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const ANSWER_MS = 20_000;
/** The account's own settings, which a pick must leave alone. */
const ACCOUNT = { model: "gpt-5.5", effort: "medium" };
/** What the Chat starts with, and the pick made between two of its turns. */
const STARTED = { model: "gpt-5.5", effort: "low" };
const PICKED = { model: "gpt-5.4", effort: "high" };

const prompt = (text) => [{ type: "text", text, text_elements: [] }];
const refusal = (reply) => reply.error?.message ?? (reply.result ? undefined : "it answered neither a result nor an error");
const named = ({ model, effort }) => `${model ?? "no model"} at ${effort ?? "no effort"}`;
const same = (left, right) => left?.model === right.model && left?.effort === right.effort;

/** The settings of the thread's newest turn in Codex's rollout, read as Dure reads them (`codex_turn_settings` in
 * crates/dure-app/provider-transcript): a plan-mode turn runs at its own effort, so it says nothing of the pick. */
function rolloutTurnSettings(codexHome, threadId) {
  const sessions = path.join(codexHome, "sessions");
  if (!fs.existsSync(sessions)) return undefined;
  const file = fs.readdirSync(sessions, { recursive: true }).map(String)
    .find((name) => name.endsWith(".jsonl") && name.includes(threadId));
  if (!file) return undefined;
  const contexts = fs.readFileSync(path.join(sessions, file), "utf8").split("\n").flatMap((line) => {
    try {
      const record = JSON.parse(line);
      const payload = record.type === "turn_context" ? record.payload : undefined;
      if (!payload || payload.collaboration_mode?.mode === "plan") return [];
      return [{ model: payload.model ?? null, effort: payload.effort ?? payload.reasoning_effort ?? null }];
    } catch {
      return [];
    }
  });
  return contexts.at(-1);
}

/**
 * Everything `executable` does otherwise than Dure counts on, as one sentence each; none is the pass. `root` is a new
 * folder of the caller's.
 */
export async function codexTurnSettingsProblems(executable, root, answerMs = ANSWER_MS) {
  const problems = [];
  const home = path.join(root, "home");
  const workspace = path.join(root, "workspace");
  for (const folder of [home, workspace]) fs.mkdirSync(folder, { recursive: true, mode: 0o700 });
  const model = await standInModel();
  let server;
  try {
    server = await appServer(executable, home, model.port, answerMs,
      [`model = "${ACCOUNT.model}"`, `model_reasoning_effort = "${ACCOUNT.effort}"`]);
    const config = path.join(server.codexHome, "config.toml");
    const account = fs.readFileSync(config, "utf8");
    // Dure starts a Chat's thread with its model, and names model and effort on every turn.
    const started = await server.call("thread/start", { cwd: workspace, model: STARTED.model });
    if (refusal(started)) return [`A Chat doesn't start: ${refusal(started)}`];
    const threadId = started.result.thread.id;
    const turn = async (settings) => {
      const asked = model.state.requests.length;
      const noted = server.notifications.length;
      const reply = await server.call("turn/start", { threadId, input: prompt("hello"), ...settings });
      if (refusal(reply)) return { refused: refusal(reply) };
      await server.turnEnded(reply.result.turn.id);
      return {
        asked: model.state.requests.slice(asked),
        confirmed: server.notifications.slice(noted)
          .filter(({ method, params }) => method === "thread/settings/updated" && params?.threadId === threadId)
          .map(({ params }) => ({ model: params.threadSettings?.model ?? null, effort: params.threadSettings?.effort ?? null })),
        recorded: rolloutTurnSettings(server.codexHome, threadId),
      };
    };
    let notifies = false;
    for (const [what, settings] of [["The Chat's first turn", STARTED], ["A turn after a pick of another model and effort", PICKED]]) {
      const ran = await turn(settings);
      if (ran.refused) {
        problems.push(`${what} doesn't start: ${ran.refused}`);
        continue;
      }
      const wrong = ran.asked.find((request) => !same(request, settings));
      if (ran.asked.length === 0) problems.push(`${what} asked the model nothing`);
      else if (wrong) problems.push(`${what} asked the model for ${named(wrong)}, not the ${named(settings)} it named`);
      // Where Codex sends it, Dure confirms the pick by it before the turn's end. A Codex that sent it for the
      // Chat's first turn sends it for every change after it, or Dure would wait for the turn's end to confirm.
      const confirmed = ran.confirmed.at(-1);
      if (confirmed && !same(confirmed, settings)) {
        problems.push(`${what} was confirmed by thread/settings/updated as ${named(confirmed)}, not ${named(settings)}`);
      } else if (!confirmed && notifies) {
        problems.push(`${what} was not confirmed by thread/settings/updated, which Codex sent for the turn before it`);
      }
      notifies ||= confirmed !== undefined;
      if (!ran.recorded) problems.push(`${what} left no turn_context in Codex's rollout, by which Dure confirms a pick`);
      else if (!same(ran.recorded, settings)) {
        problems.push(`${what} is recorded in Codex's rollout as ${named(ran.recorded)}, not ${named(settings)}`);
      }
    }
    if (fs.readFileSync(config, "utf8") !== account) {
      problems.push("A turn's model and effort changed the account's config.toml, which a pick for one Chat must leave alone");
    }
  } catch (error) {
    problems.push(`The check could not finish: ${error.message}`);
  } finally {
    await server?.close();
    model.close();
  }
  return problems;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const executable = process.argv[2] ?? "codex";
  const parent = path.join(repository, "output/playwright");
  fs.mkdirSync(parent, { recursive: true });
  const root = fs.mkdtempSync(path.join(parent, "codex-turn-settings-"));
  try {
    const disposable = { PATH: process.env.PATH, HOME: root, CODEX_HOME: path.join(root, ".codex") };
    const { stdout } = await promisify(execFile)(executable, ["--version"], { env: disposable });
    const problems = await codexTurnSettingsProblems(executable, root);
    if (problems.length > 0) {
      console.error(`${stdout.trim()} no longer does what Dure counts on:\n${problems.map((one) => `- ${one}`).join("\n")}`);
      process.exitCode = 1;
    } else console.log(`${stdout.trim()} takes a Chat's model and effort from its next turn, leaves the account's config alone, and confirms them.`);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}
