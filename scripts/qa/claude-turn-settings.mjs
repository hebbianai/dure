#!/usr/bin/env node
// Asks a real Claude Code (through Dure's pinned Agent SDK) whether a Claude
// Chat still takes a model and effort pick in place via `applyFlagSettings` —
// both between turns and mid-turn before the next model call — without
// modifying the account's `settings.json`, and records `requestedModel` and
// `effort` on each main-thread `assistant` record in its JSONL transcript
// where Dure reads them (#2718). No sign-in and no model: a local stand-in
// answers Claude's Messages API requests.
//
// usage: claude-turn-settings.mjs [claude executable]   (default: `claude` on PATH)
import { execFile } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { promisify } from "node:util";
import { replyClaudeMessage } from "./lib/claude-messages-reply.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const PINNED_SDK_PATH = path.join(
  repository,
  "crates/dure-app/control-plane/provider-drivers/claude/node_modules/@anthropic-ai/claude-agent-sdk/sdk.mjs",
);
const ANSWER_MS = 30_000;

/** The account's own settings, which a pick must leave alone. */
const ACCOUNT = { model: "claude-haiku-4-5-20251001", effortLevel: "low" };
/** What the Chat starts with, what a between-turn pick asks for (alias +
 * ultracode), and what a mid-turn pick asks for before the second step. */
const STARTED = { model: "claude-sonnet-4-6", effort: "low" };
const BETWEEN_TURNS = { model: "opus", effort: "xhigh", ultracode: true };
const MID_TURN = { model: "claude-sonnet-4-6", effort: "high", ultracode: false };

const named = ({ model, effort }) => `${model ?? "no model"} at ${effort ?? "no effort"}`;

function matchesModel(expected, actual) {
  if (!actual) return false;
  const baseActual = actual.split("[", 1)[0];
  if (expected === actual || expected === baseActual) return true;
  if (["fable", "haiku", "opus", "sonnet"].includes(expected)) {
    return baseActual.startsWith("claude-") && baseActual.split("-").includes(expected);
  }
  return baseActual.startsWith(`${expected}-`) && /^\d{8}$/u.test(baseActual.slice(expected.length + 1));
}

function sameSettings(actual, expected) {
  return matchesModel(expected.model, actual?.model) && actual?.effort === expected.effort;
}

class InputQueue {
  #items = [];
  #waiters = [];
  #done = false;
  push(item) {
    if (this.#waiters.length > 0) this.#waiters.shift().resolve({ value: item, done: false });
    else this.#items.push(item);
  }
  close() {
    this.#done = true;
    while (this.#waiters.length > 0) this.#waiters.shift().resolve({ value: undefined, done: true });
  }
  [Symbol.asyncIterator]() {
    return {
      next: () => {
        if (this.#items.length > 0) return Promise.resolve({ value: this.#items.shift(), done: false });
        if (this.#done) return Promise.resolve({ value: undefined, done: true });
        return new Promise((resolve) => this.#waiters.push({ resolve }));
      },
    };
  }
}

function withTimeout(promise, ms, what) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${what}: timed out after ${ms}ms`)), ms);
    promise.then(
      (value) => { clearTimeout(timer); resolve(value); },
      (error) => { clearTimeout(timer); reject(error); },
    );
  });
}

async function standInMessagesApi(onRequest) {
  const requests = [];
  let sequence = 0;
  const server = http.createServer((request, response) => {
    let body = "";
    request.on("data", (chunk) => { body += chunk; });
    request.on("end", async () => {
      if (!request.url?.includes("/v1/messages")) {
        response.writeHead(200, { "content-type": "application/json" });
        response.end(JSON.stringify({ ok: true }));
        return;
      }
      const parsed = JSON.parse(body || "{}");
      sequence += 1;
      const id = `msg_turn_settings_${sequence}`;
      const record = {
        sequence,
        id,
        model: parsed.model ?? null,
        effort: parsed.output_config?.effort ?? null,
      };
      requests.push(record);
      const reply = onRequest ? await onRequest(record, parsed) : null;
      const content = reply?.content ?? [{ type: "text", text: `reply-${sequence}` }];
      const stopReason = reply?.stopReason ?? "end_turn";
      replyClaudeMessage(response, parsed.model || STARTED.model, content, stopReason, id);
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return {
    port: server.address().port,
    requests,
    close: () => new Promise((resolve) => server.close(() => resolve())),
  };
}

/** Main-thread `assistant` transcript record for `messageId`, read as Dure's
 * `claude_timeline_bridge/turn_settings.rs` reads it. */
function transcriptSettingsForMessage(configDir, messageId) {
  const projects = path.join(configDir, "projects");
  if (!fs.existsSync(projects)) return undefined;
  for (const entry of fs.readdirSync(projects, { recursive: true })) {
    const file = path.join(projects, String(entry));
    if (!file.endsWith(".jsonl") || !fs.statSync(file).isFile()) continue;
    const lines = fs.readFileSync(file, "utf8").split("\n").reverse();
    for (const line of lines) {
      if (!line.includes(messageId)) continue;
      let record;
      try { record = JSON.parse(line); } catch { continue; }
      if (
        record.type !== "assistant" ||
        record.isSidechain === true ||
        record.isApiErrorMessage === true ||
        record.message?.model === "<synthetic>" ||
        record.message?.id !== messageId
      ) {
        continue;
      }
      const model = typeof record.requestedModel === "string" && record.requestedModel.trim()
        ? record.requestedModel.trim()
        : null;
      const effort = typeof record.effort === "string" && record.effort.trim()
        ? record.effort.trim()
        : null;
      if (model !== null || effort !== null) return { model, effort };
    }
  }
  return undefined;
}

async function loadPinnedSdkStartup() {
  if (!fs.existsSync(PINNED_SDK_PATH)) {
    throw new Error(
      "The pinned Claude Agent SDK is not installed. Run: pnpm --dir crates/dure-app/control-plane/provider-drivers/claude install --frozen-lockfile --ignore-scripts",
    );
  }
  const sdk = await import(pathToFileURL(PINNED_SDK_PATH).href);
  if (typeof sdk.startup !== "function") {
    throw new Error("The pinned Claude Agent SDK no longer exports startup().");
  }
  return sdk.startup;
}

/**
 * Everything `executable` does otherwise than Dure counts on, as one sentence
 * each; none is the pass. `root` is a new folder of the caller's.
 */
export async function claudeTurnSettingsProblems(
  executable,
  root,
  { answerMs = ANSWER_MS, startup: injectedStartup } = {},
) {
  const problems = [];
  const home = path.join(root, "home");
  const configDir = path.join(root, "claude-config");
  const workspace = path.join(root, "workspace");
  for (const folder of [home, configDir, workspace]) {
    fs.mkdirSync(folder, { recursive: true, mode: 0o700 });
  }
  const settingsPath = path.join(configDir, "settings.json");
  const accountSettings = `${JSON.stringify(ACCOUNT, null, 2)}\n`;
  fs.writeFileSync(settingsPath, accountSettings);

  let turn2FirstCall = true;
  let turnIndex = 0;
  const standIn = await standInMessagesApi(async () => {
    // Turn 2's first call returns a tool_use so Claude executes the tool and
    // makes a second Messages API call inside the same turn.
    if (turnIndex === 2 && turn2FirstCall) {
      turn2FirstCall = false;
      return {
        content: [{ type: "tool_use", id: "toolu_turn_settings_1", name: "Bash", input: { command: "echo ok" } }],
        stopReason: "tool_use",
      };
    }
    return null;
  });

  const input = new InputQueue();
  let sdkQuery;
  let pump;
  try {
    const startSdk = injectedStartup ?? await loadPinnedSdkStartup();
    const env = {
      PATH: process.env.PATH,
      HOME: home,
      CLAUDE_CONFIG_DIR: configDir,
      ANTHROPIC_API_KEY: "sk-ant-dure-qa-stand-in",
      ANTHROPIC_BASE_URL: `http://127.0.0.1:${standIn.port}`,
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
      DISABLE_AUTOUPDATER: "1",
    };
    const warm = await withTimeout(
      startSdk({
        initializeTimeoutMs: answerMs,
        options: {
          cwd: workspace,
          env,
          pathToClaudeCodeExecutable: executable,
          permissionMode: "bypassPermissions",
          allowDangerouslySkipPermissions: true,
          persistSession: true,
          settingSources: ["user", "project", "local"],
          model: STARTED.model,
          effort: STARTED.effort,
        },
      }),
      answerMs,
      "Claude SDK startup",
    );
    sdkQuery = warm.query(input);

    let sessionId = "";
    let turnDoneResolve = null;
    let toolSeenResolve = null;
    const assistantIdsByTurn = new Map();
    const waitTurn = () => new Promise((resolve) => { turnDoneResolve = resolve; });
    const waitTool = () => new Promise((resolve) => { toolSeenResolve = resolve; });

    pump = (async () => {
      for await (const message of sdkQuery) {
        if (message.session_id) sessionId = message.session_id;
        if (message.type === "assistant" && message.parent_tool_use_id === null) {
          const messageId = message.message?.id;
          if (typeof messageId === "string" && messageId) {
            const ids = assistantIdsByTurn.get(turnIndex) ?? [];
            if (ids.at(-1) !== messageId) ids.push(messageId);
            assistantIdsByTurn.set(turnIndex, ids);
          }
          if (Array.isArray(message.message?.content) && message.message.content.some((block) => block.type === "tool_use")) {
            toolSeenResolve?.();
            toolSeenResolve = null;
          }
        } else if (message.type === "result") {
          turnDoneResolve?.(message);
          turnDoneResolve = null;
        }
      }
    })();

    const sendPrompt = (text) => {
      const done = waitTurn();
      input.push({
        type: "user",
        session_id: sessionId,
        parent_tool_use_id: null,
        message: { role: "user", content: [{ type: "text", text }] },
      });
      return withTimeout(done, answerMs, `turn ${turnIndex}`);
    };

    const checkStep = (label, request, expected) => {
      if (!request) {
        problems.push(`${label} asked the model nothing`);
        return;
      }
      if (!sameSettings(request, expected)) {
        problems.push(`${label} asked the model for ${named(request)}, not ${named(expected)}`);
      }
      const recorded = transcriptSettingsForMessage(configDir, request.id);
      if (!recorded) {
        problems.push(`${label} left no requestedModel/effort in Claude's transcript for ${request.id}, by which Dure confirms a pick`);
      } else if (!sameSettings(recorded, expected)) {
        problems.push(`${label} is recorded in Claude's transcript as ${named(recorded)}, not ${named(expected)}`);
      }
    };

    // 1. First turn runs at the launch model and effort.
    turnIndex = 1;
    const beforeTurn1 = standIn.requests.length;
    await sendPrompt("turn 1");
    checkStep("The Chat's first turn", standIn.requests[beforeTurn1], STARTED);

    // 2. Between-turns pick via applyFlagSettings (alias + ultracode).
    if (typeof sdkQuery.applyFlagSettings !== "function") {
      problems.push("The pinned Claude SDK Query no longer exposes applyFlagSettings");
      return problems;
    }
    await withTimeout(
      sdkQuery.applyFlagSettings({
        model: BETWEEN_TURNS.model,
        effortLevel: BETWEEN_TURNS.effort,
        ultracode: BETWEEN_TURNS.ultracode,
      }),
      answerMs,
      "between-turns applyFlagSettings",
    );

    // 3. Turn 2 runs step 1 at BETWEEN_TURNS, returns tool_use, receives a
    // mid-turn applyFlagSettings pick, and runs step 2 at MID_TURN.
    turnIndex = 2;
    const beforeTurn2 = standIn.requests.length;
    const toolReady = withTimeout(waitTool(), answerMs, "turn 2 tool_use");
    const turn2Done = sendPrompt("turn 2");
    await toolReady;
    await withTimeout(
      sdkQuery.applyFlagSettings({
        model: MID_TURN.model,
        effortLevel: MID_TURN.effort,
        ultracode: MID_TURN.ultracode,
      }),
      answerMs,
      "mid-turn applyFlagSettings",
    );
    await turn2Done;

    const turn2Requests = standIn.requests.slice(beforeTurn2);
    checkStep("A turn after a between-turns pick", turn2Requests[0], BETWEEN_TURNS);
    checkStep("The next step after a mid-turn pick", turn2Requests[1], MID_TURN);

    // 4. Account settings.json must stay untouched.
    if (fs.readFileSync(settingsPath, "utf8") !== accountSettings) {
      problems.push("applyFlagSettings changed the account's settings.json, which a pick for one Chat must leave alone");
    }
  } catch (error) {
    problems.push(`The check could not finish: ${error.message}`);
  } finally {
    input.close();
    sdkQuery?.close();
    await pump?.catch(() => {});
    await standIn.close();
  }
  return problems;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const executable = process.argv[2] ?? "claude";
  const parent = path.join(repository, "output/playwright");
  fs.mkdirSync(parent, { recursive: true });
  const root = fs.mkdtempSync(path.join(parent, "claude-turn-settings-"));
  try {
    const disposable = { PATH: process.env.PATH, HOME: root, CLAUDE_CONFIG_DIR: path.join(root, ".claude") };
    const { stdout } = await promisify(execFile)(executable, ["--version"], { env: disposable });
    const problems = await claudeTurnSettingsProblems(executable, root);
    if (problems.length > 0) {
      console.error(`${stdout.trim()} no longer does what Dure counts on:\n${problems.map((one) => `- ${one}`).join("\n")}`);
      process.exitCode = 1;
    } else {
      console.log(`${stdout.trim()} takes a Claude Chat's model and effort in place (between turns and mid-turn), leaves settings.json alone, and records them in its transcript.`);
    }
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}
