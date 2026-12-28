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
import os from "node:os";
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
const TEARDOWN_MS = 5_000;
const TRANSCRIPT_POLL_MS = 2_000;
const TRANSCRIPT_POLL_STEP_MS = 50;

/** The account's own settings, which a pick must leave alone. Distinct from
 * STARTED on both model and effort so a fallback to either is caught. */
const ACCOUNT = { model: "claude-haiku-4-5-20251001", effortLevel: "medium" };
/** What the Chat starts with, what a between-turn pick asks for (alias +
 * ultracode), and what a mid-turn pick asks for before the second step. */
const STARTED = { model: "claude-sonnet-4-6", effort: "low" };
const BETWEEN_TURNS = { model: "opus", effort: "xhigh", ultracode: true };
const MID_TURN = { model: "claude-sonnet-4-6", effort: "high", ultracode: false };
const CLAUDE_FAMILIES = new Set(["fable", "haiku", "opus", "sonnet"]);

const named = ({ model, effort }) => `${model ?? "no model"} at ${effort ?? "no effort"}`;

function splitWindowSuffix(model) {
  const index = model.indexOf("[");
  return index === -1 ? [model, ""] : [model.slice(0, index), model.slice(index)];
}

function isValidWindowSuffix(suffix) {
  return /^\[\d+[mk]\]$/u.test(suffix);
}

function isClaudeFamilyAlias(alias, canonical) {
  return (
    CLAUDE_FAMILIES.has(alias) &&
    canonical.startsWith("claude-") &&
    canonical.split("-").includes(alias)
  );
}

function isDatedRelease(canonical, candidate) {
  return (
    canonical.startsWith("claude-") &&
    candidate.startsWith(`${canonical}-`) &&
    /^\d{8}$/u.test(candidate.slice(canonical.length + 1))
  );
}

export function matchesModel(expected, actual) {
  if (typeof expected !== "string" || typeof actual !== "string" || !expected || !actual) {
    return false;
  }
  if (expected === actual) return true;
  const [expectedBase, expectedSuffix] = splitWindowSuffix(expected);
  const [actualBase, actualSuffix] = splitWindowSuffix(actual);
  if (expectedSuffix !== actualSuffix) {
    return (
      (expectedSuffix === "" &&
        isValidWindowSuffix(actualSuffix) &&
        CLAUDE_FAMILIES.has(expectedBase) &&
        (expectedBase === actualBase || isClaudeFamilyAlias(expectedBase, actualBase))) ||
      (actualSuffix === "" &&
        isValidWindowSuffix(expectedSuffix) &&
        CLAUDE_FAMILIES.has(actualBase) &&
        (expectedBase === actualBase || isClaudeFamilyAlias(actualBase, expectedBase)))
    );
  }
  return (
    expectedBase === actualBase ||
    isClaudeFamilyAlias(expectedBase, actualBase) ||
    isClaudeFamilyAlias(actualBase, expectedBase) ||
    isDatedRelease(expectedBase, actualBase) ||
    isDatedRelease(actualBase, expectedBase)
  );
}

function sameSettings(actual, expected) {
  return matchesModel(expected.model, actual?.model) && actual?.effort === expected.effort;
}

class InputQueue {
  #items = [];
  #waiters = [];
  #done = false;
  push(item) {
    if (this.#done) return;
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
      return: () => {
        this.close();
        return Promise.resolve({ value: undefined, done: true });
      },
    };
  }
}

function withTimeout(promise, ms, what) {
  let timer;
  const raced = new Promise((resolve, reject) => {
    timer = setTimeout(() => reject(new Error(`${what}: timed out after ${ms}ms`)), ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        clearTimeout(timer);
        reject(error);
      },
    );
  });
  return raced;
}

async function standInMessagesApi(onRequest) {
  const requests = [];
  const requestsById = new Map();
  let sequence = 0;
  const server = http.createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => { chunks.push(chunk); });
    request.on("end", async () => {
      try {
        const pathname = new URL(request.url ?? "/", "http://127.0.0.1").pathname;
        if (pathname === "/v1/messages/count_tokens") {
          response.writeHead(200, { "content-type": "application/json" });
          response.end(JSON.stringify({ input_tokens: 1 }));
          return;
        }
        if (pathname !== "/v1/messages") {
          response.writeHead(200, { "content-type": "application/json" });
          response.end(JSON.stringify({ ok: true }));
          return;
        }
        const raw = Buffer.concat(chunks).toString("utf8");
        const parsed = JSON.parse(raw || "{}");
        const seq = ++sequence;
        const id = `msg_turn_settings_${seq}`;
        const record = {
          sequence: seq,
          id,
          model: parsed.model ?? null,
          effort: parsed.output_config?.effort ?? null,
          hasTools: Array.isArray(parsed.tools) && parsed.tools.length > 0,
        };
        requests.push(record);
        requestsById.set(id, record);
        const reply = onRequest ? await onRequest(record, parsed) : null;
        const content = reply?.content ?? [{ type: "text", text: `reply-${record.sequence}` }];
        const stopReason = reply?.stopReason ?? "end_turn";
        const model = parsed.model || STARTED.model;
        if (parsed.stream) {
          replyClaudeMessage(response, model, content, stopReason, id);
        } else {
          response.writeHead(200, { "content-type": "application/json" });
          response.end(JSON.stringify({
            id,
            type: "message",
            role: "assistant",
            model,
            content,
            stop_reason: stopReason,
            stop_sequence: null,
            usage: { input_tokens: 1, output_tokens: 12 },
          }));
        }
      } catch (error) {
        if (!response.headersSent) {
          response.writeHead(500, { "content-type": "application/json" });
          response.end(JSON.stringify({
            type: "error",
            error: { type: "api_error", message: error.message },
          }));
        } else {
          response.destroy(error);
        }
      }
    });
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      server.off("error", reject);
      resolve();
    });
  });
  return {
    port: server.address().port,
    requests,
    requestsById,
    close: () =>
      new Promise((resolve) => {
        server.close(() => resolve());
        server.closeAllConnections?.();
      }),
  };
}

/** Main-thread `assistant` transcript record for `messageId`, read as Dure's
 * `claude_turn_settings` in `crates/dure-app/provider-transcript/src/lib.rs`
 * reads it: the newest matching non-sidechain, non-error, non-synthetic record
 * is authoritative. */
function transcriptSettingsForMessage(configDir, messageId) {
  const projects = path.join(configDir, "projects");
  if (!fs.existsSync(projects)) return undefined;
  for (const entry of fs.readdirSync(projects, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile() || !entry.name.endsWith(".jsonl")) continue;
    const file = path.join(entry.parentPath, entry.name);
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
      return model !== null || effort !== null ? { model, effort } : undefined;
    }
  }
  return undefined;
}

async function waitForTranscriptSettings(configDir, messageId, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (true) {
    const found = transcriptSettingsForMessage(configDir, messageId);
    if (found || Date.now() >= deadline) return found;
    await new Promise((resolve) => setTimeout(resolve, TRANSCRIPT_POLL_STEP_MS));
  }
}

function shellQuote(value) {
  return `'${value.replaceAll("'", "'\\''")}'`;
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
  { answerMs = ANSWER_MS, transcriptPollMs = TRANSCRIPT_POLL_MS, startup: injectedStartup } = {},
) {
  const problems = [];
  const home = path.join(root, "home");
  const configDir = path.join(root, "claude-config");
  const workspace = path.join(root, "workspace");
  const tmpDir = path.join(root, "tmp");
  const sentinelPath = path.join(root, "mid-turn-applied");
  for (const folder of [home, configDir, workspace, tmpDir]) {
    fs.mkdirSync(folder, { recursive: true, mode: 0o700 });
  }
  const settingsPath = path.join(configDir, "settings.json");
  const accountSettings = `${JSON.stringify(ACCOUNT, null, 2)}\n`;
  fs.writeFileSync(settingsPath, accountSettings);

  let turn2FirstCall = true;
  let turnIndex = 0;
  const standIn = await standInMessagesApi(async (record) => {
    // Turn 2's first main-thread call (with tools) returns a Bash tool_use
    // gated on `sentinelPath`, so Claude runs step 2 only after the mid-turn
    // `applyFlagSettings` finishes.
    if (turnIndex === 2 && turn2FirstCall && record.hasTools) {
      turn2FirstCall = false;
      const command = `i=0; while [ ! -f ${shellQuote(sentinelPath)} ] && [ "$i" -lt 600 ]; do i=$((i + 1)); sleep 0.05; done; echo ok`;
      return {
        content: [{ type: "tool_use", id: "toolu_turn_settings_1", name: "Bash", input: { command } }],
        stopReason: "tool_use",
      };
    }
    return null;
  });

  const input = new InputQueue();
  const abortController = new AbortController();
  let warm;
  let sdkQuery;
  let pump;
  let turnWaiter = null;
  let toolWaiter = null;
  let pumpFailure = null;
  let pumpDone = false;

  const failPendingWaiters = (error) => {
    if (toolWaiter) {
      const waiter = toolWaiter;
      toolWaiter = null;
      waiter.reject(error);
    }
    if (turnWaiter) {
      const waiter = turnWaiter;
      turnWaiter = null;
      waiter.reject(error);
    }
  };

  try {
    const startSdk = injectedStartup ?? await loadPinnedSdkStartup();
    const env = {
      PATH: process.env.PATH,
      HOME: home,
      TMPDIR: tmpDir,
      CLAUDE_CONFIG_DIR: configDir,
      ANTHROPIC_API_KEY: "sk-ant-dure-qa-stand-in",
      ANTHROPIC_BASE_URL: `http://127.0.0.1:${standIn.port}`,
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
      DISABLE_AUTOUPDATER: "1",
    };
    warm = await withTimeout(
      startSdk({
        initializeTimeoutMs: answerMs,
        options: {
          abortController,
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
      answerMs + 1_000,
      "Claude SDK startup",
    );
    sdkQuery = warm.query(input);

    let sessionId = "";
    const assistantIdsByTurn = new Map();
    const waitTurn = () => {
      if (pumpFailure) return Promise.reject(pumpFailure);
      if (pumpDone) return Promise.reject(new Error("Claude SDK query stream ended before turn completed"));
      return new Promise((resolve, reject) => { turnWaiter = { resolve, reject }; });
    };
    const waitTool = () => {
      if (pumpFailure) return Promise.reject(pumpFailure);
      if (pumpDone) return Promise.reject(new Error("Claude SDK query stream ended before tool_use"));
      return new Promise((resolve, reject) => { toolWaiter = { resolve, reject }; });
    };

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
            const waiter = toolWaiter;
            toolWaiter = null;
            waiter?.resolve();
          }
        } else if (message.type === "result") {
          if (toolWaiter) {
            const waiter = toolWaiter;
            toolWaiter = null;
            waiter.reject(new Error(`turn ${turnIndex} finished without a tool_use step`));
          }
          const waiter = turnWaiter;
          turnWaiter = null;
          waiter?.resolve(message);
        }
      }
      pumpDone = true;
      failPendingWaiters(new Error("Claude SDK query stream ended unexpectedly"));
    })().catch((error) => {
      pumpFailure = error;
      pumpDone = true;
      failPendingWaiters(error);
    });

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

    const requestForAssistantId = (messageId) =>
      typeof messageId === "string" ? standIn.requestsById.get(messageId) : undefined;

    const checkStep = async (label, request, expected) => {
      if (!request) {
        problems.push(`${label} asked the model nothing`);
        return;
      }
      if (!sameSettings(request, expected)) {
        problems.push(`${label} asked the model for ${named(request)}, not ${named(expected)}`);
      }
      const recorded = await waitForTranscriptSettings(configDir, request.id, transcriptPollMs);
      if (!recorded) {
        problems.push(`${label} left no requestedModel/effort in Claude's transcript for ${request.id}, by which Dure confirms a pick`);
      } else if (!sameSettings(recorded, expected)) {
        problems.push(`${label} is recorded in Claude's transcript as ${named(recorded)}, not ${named(expected)}`);
      }
    };

    // 1. First turn runs at the launch model and effort.
    turnIndex = 1;
    const turn1Result = await sendPrompt("turn 1");
    if (turn1Result?.is_error === true) {
      problems.push(`The Chat's first turn failed (${turn1Result.subtype ?? "error"})`);
    }
    const turn1Ids = assistantIdsByTurn.get(1) ?? [];
    await checkStep("The Chat's first turn", requestForAssistantId(turn1Ids[0]), STARTED);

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

    // 3. Turn 2 runs step 1 at BETWEEN_TURNS, returns a sentinel-gated Bash
    // tool_use, receives a mid-turn applyFlagSettings pick, releases the
    // sentinel, and runs step 2 at MID_TURN.
    turnIndex = 2;
    const toolReady = withTimeout(waitTool(), answerMs, "turn 2 tool_use");
    const turn2Done = sendPrompt("turn 2");
    // Suppress unhandled rejection if toolReady or applyFlagSettings fails first.
    turn2Done.catch(() => {});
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
    fs.writeFileSync(sentinelPath, "ok\n");
    const turn2Result = await turn2Done;
    if (turn2Result?.is_error === true) {
      problems.push(`The Chat's second turn failed (${turn2Result.subtype ?? "error"})`);
    }

    const turn2Ids = assistantIdsByTurn.get(2) ?? [];
    await checkStep("A turn after a between-turns pick", requestForAssistantId(turn2Ids[0]), BETWEEN_TURNS);
    await checkStep("The next step after a mid-turn pick", requestForAssistantId(turn2Ids[1]), MID_TURN);
  } catch (error) {
    problems.push(`The check could not finish: ${error.message}`);
  } finally {
    try { fs.writeFileSync(sentinelPath, "stop\n"); } catch {}
    input.close();
    abortController.abort();
    failPendingWaiters(new Error("Claude turn settings check closed"));
    if (typeof sdkQuery?.[Symbol.asyncDispose] === "function") {
      await withTimeout(sdkQuery[Symbol.asyncDispose](), TEARDOWN_MS, "Claude SDK process exit").catch(() => {});
    } else {
      sdkQuery?.close();
      warm?.close?.();
    }
    if (pump) await withTimeout(pump, TEARDOWN_MS, "Claude SDK pump close").catch(() => {});
    await standIn.close();
  }
  // 4. Account settings.json must stay untouched through teardown and exit.
  let afterSettings = null;
  try { afterSettings = fs.readFileSync(settingsPath, "utf8"); } catch {}
  if (afterSettings !== accountSettings) {
    problems.push("applyFlagSettings changed the account's settings.json, which a pick for one Chat must leave alone");
  }
  return problems;
}

if (import.meta.main) {
  const executable = process.argv[2] ?? "claude";
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-turn-settings-"));
  try {
    const disposable = {
      PATH: process.env.PATH,
      HOME: root,
      TMPDIR: root,
      CLAUDE_CONFIG_DIR: path.join(root, ".claude"),
    };
    const { stdout } = await promisify(execFile)(executable, ["--version"], {
      env: disposable,
      timeout: ANSWER_MS,
    });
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
