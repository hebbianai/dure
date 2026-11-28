import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { once } from "node:events";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { replyClaudeMessage } from "./lib/claude-messages-reply.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const proof = process.env.DURE_QA_WORK_COMPOSER_QUEUE_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
const hmux = process.env.DURE_QA_HMUX_CLI;
const port = Number(process.env.DURE_QA_WORK_COMPOSER_QUEUE_API_PORT);
assert.ok(proof && evidence && stateRoot && home && hmux && port, "Run through work-composer-queue-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");
const fixture = JSON.parse(readFileSync(join(home, "work-composer-queue-fixture.json"), "utf8"));

/** How long the stand-in API thinks before each step. */
const STEP_MS = 1_500;
/** Each state the probe holds for a light and a dark capture, in order. */
const PHASES = ["working", "queued", "taken-up", "approval"];
const THEMES = ["light", "dark"];

const requests = [];
const errors = [];

function userTexts(message) {
  if (message.role !== "user") return [];
  if (typeof message.content === "string") return [message.content];
  return message.content.filter((block) => block.type === "text").map((block) => block.text);
}

/** Which of the fixture's prompts a main request continues, where its newest
 * prompt sits, and the tool results and texts after it. */
function position(messages) {
  const prompts = [fixture.working.prompt, fixture.approval.prompt];
  let turn = -1;
  let start = 0;
  messages.forEach((message, index) => {
    const found = prompts.findIndex((prompt) => userTexts(message).some((text) => text.includes(prompt)));
    if (found > turn) { turn = found; start = index; }
  });
  const after = messages.slice(start + 1).filter((message) => message.role === "user");
  const results = after.flatMap((message) => Array.isArray(message.content) ? message.content : [])
    .filter((block) => block.type === "tool_result");
  return {
    turn,
    step: results.length,
    queued: after.some((message) => userTexts(message).some((text) => text.includes(fixture.working.queued))),
  };
}

let replies = 0;
function answer(response, body, content, stopReason) {
  const id = `msg_fixture_${++replies}`;
  if (body.stream) return replyClaudeMessage(response, body.model, content, stopReason, id);
  response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({
    id, type: "message", role: "assistant", model: body.model, content,
    stop_reason: stopReason, stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 },
  }));
}

/** The first turn's second step waits until the probe has queued its message
 * and both captures of that state are taken, so the message is typed while
 * the turn still has steps to run. */
let releaseWorkingTurn;
const workingTurnReleased = new Promise((resolve) => { releaseWorkingTurn = resolve; });

function reply({ turn, step, queued }) {
  if (turn === 0) {
    const { steps, answer: queuedAnswer } = fixture.working;
    if (queued) return { content: [{ type: "text", text: queuedAnswer }], stop: "end_turn", tookQueued: true };
    const next = steps[Math.min(step, steps.length - 1)];
    const content = [{ type: "text", text: next.text }];
    if (next.tool) content.push({ type: "tool_use", id: `toolu_working_${step}`, ...next.tool });
    return { content, stop: next.tool ? "tool_use" : "end_turn", gate: step === 1 };
  }
  const { tool, text, after } = fixture.approval;
  if (step === 0) {
    return { content: [{ type: "text", text }, { type: "tool_use", id: "toolu_approval_0", ...tool }], stop: "tool_use" };
  }
  return { content: [{ type: "text", text: after }], stop: "end_turn" };
}

const server = createServer((request, response) => {
  let raw = "";
  request.on("data", (bytes) => { raw += bytes; if (raw.length > 8 * 1024 * 1024) request.destroy(); });
  request.on("end", async () => {
    try {
      if (request.url?.startsWith("/v1/messages/count_tokens")) {
        response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ input_tokens: 1 }));
        return;
      }
      if (!request.url?.startsWith("/v1/messages")) { response.writeHead(200).end("{}"); return; }
      assert.equal(request.headers["x-api-key"], "qa-no-real-provider-access");
      const body = JSON.parse(raw);
      const main = body.tools?.some((tool) => tool.name === "Read") === true;
      const at = position(body.messages ?? []);
      if (!main || at.turn < 0) {
        // Side requests (a title, a topic check) answer at once.
        answer(response, body, [{ type: "text", text: "Release walkthrough" }], "end_turn");
        return;
      }
      const next = reply(at);
      requests.push({ ...at, at: Date.now(), tookQueued: next.tookQueued === true });
      await delay(STEP_MS);
      if (next.gate) await workingTurnReleased;
      if (response.destroyed) return;
      answer(response, body, next.content, next.stop);
    } catch (error) {
      errors.push(error.message);
      response.writeHead(500).end("{}");
    }
  });
});
server.listen(port, "127.0.0.1");
await once(server, "listening");
writeFileSync(join(home, "work-composer-queue-api-ready"), "");

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`work-composer-queue-${phase}`, proof, {
    timeoutMs, failedName: "work-composer-queue-failed",
  });
}

const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `work-composer-queue-${proof}`);
mkdirSync(imageDir, { recursive: true });

/** The agent's terminal as its Host holds it: size and screen text. */
function terminal({ sessionId, workspaceId }) {
  const snapshot = JSON.parse(execFileSync(hmux, ["session", "snapshot", sessionId, "--workspace", workspaceId], {
    encoding: "utf8", timeout: 30_000,
  }));
  const screen = Buffer.from(snapshot.data, "base64").toString("utf8")
    // Drop escape sequences; keep what the screen reads.
    .replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/gu, " ")
    .replace(/\u001b[\]P^_][^\u0007\u001b]*(\u0007|\u001b\\)/gu, "")
    .replace(/[^\S\n]+/gu, " ");
  return { rows: snapshot.rows, columns: snapshot.columns, screen };
}

try {
  const started = await receipt("started", 480_000);
  const windowId = appWindowId();
  const phases = {};
  for (const phase of PHASES) {
    for (const theme of THEMES) {
      const facts = await receipt(`${phase}-${theme}`, 300_000);
      await delay(1_000);
      const name = `${phase}-${theme}.png`;
      captureAppWindow(windowId, join(evidence, name));
      copyFileSync(join(evidence, name), join(imageDir, name));
      phases[`${phase}-${theme}`] = { ...facts, terminal: terminal(started.session) };
      writeFileSync(join(home, `work-composer-queue-captured-${phase}-${theme}`), "");
    }
    if (phase === "queued") releaseWorkingTurn();
  }
  await receipt("done");

  const failures = [...errors];
  const sizes = new Set(Object.values(phases).map(({ terminal: { rows, columns } }) => `${columns}x${rows}`));
  if (sizes.size !== 1) failures.push(`the terminal size changed: ${[...sizes].join(", ")}`);
  const took = requests.find((entry) => entry.tookQueued);
  if (!took) failures.push("Claude Code never passed the queued message to its next step");
  else if (took.turn !== 0 || took.step < 2) failures.push(`the queued message reached the API at ${JSON.stringify(took)}`);
  const asking = phases["approval-dark"].terminal.screen;
  if (asking.includes(fixture.approval.typed)) failures.push("text typed in the composer reached the terminal during the approval");
  if (!/proceed|allow|approve/iu.test(asking)) failures.push("the terminal did not show the permission prompt");
  if (!requests.some((entry) => entry.turn === 1 && entry.step === 1)) failures.push("the card's answer did not reach Claude Code");

  const report = { result: failures.length === 0 ? "passed" : "failed", failures, requests, phases };
  writeFileSync(join(evidence, "work-composer-queue.json"), JSON.stringify(report, null, 2));
  writeFileSync(join(imageDir, "work-composer-queue.json"), JSON.stringify(report, null, 2));
  assert.deepEqual(failures, [], JSON.stringify(failures));
  console.log("PASS: the Work detail sends to a working Claude Code agent as typed input, and answers its approval from the card", { imageDir });
} finally {
  releaseWorkingTurn();
  server.close();
  server.closeAllConnections();
}
