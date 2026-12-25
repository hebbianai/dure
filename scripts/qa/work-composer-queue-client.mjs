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

const requests = [];
const errors = [];

function userTexts(message) {
  if (message.role !== "user") return [];
  if (typeof message.content === "string") return [message.content];
  return message.content.filter((block) => block.type === "text").map((block) => block.text);
}

/** Which of the fixture's prompts a main request continues, the tool results
 * after it, and the queued messages it carries, in its order. */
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
  const said = after.flatMap(userTexts).join("\n");
  return {
    turn,
    step: results.length,
    queued: turn !== 0 ? [] : fixture.working.queued.filter((text) => said.includes(text))
      .sort((left, right) => said.indexOf(left) - said.indexOf(right)),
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

/** The first turn's second step waits until the probe has queued its messages
 * and both captures of that state are taken, so they are typed while the turn
 * still has steps to run. */
let releaseWorkingTurn;
const workingTurnReleased = new Promise((resolve) => { releaseWorkingTurn = resolve; });

/** The first turn runs its steps until the queued messages arrive and then
 * answers them; the second asks to run a command. */
function reply({ turn, step, queued }) {
  if (turn === 1 && step > 0) return { content: [{ type: "text", text: fixture.approval.done }], stop: "end_turn" };
  if (turn === 1) {
    const { text, tool } = fixture.approval;
    return { content: [{ type: "text", text }, { type: "tool_use", id: "toolu_approval", ...tool }], stop: "tool_use" };
  }
  if (queued.length > 0) return { content: [{ type: "text", text: fixture.working.answer }], stop: "end_turn", tookQueued: true };
  const { steps } = fixture.working;
  const next = steps[Math.min(step, steps.length - 1)];
  const content = [{ type: "text", text: next.text }];
  if (next.tool) content.push({ type: "tool_use", id: `toolu_working_${step}`, ...next.tool });
  return { content, stop: next.tool ? "tool_use" : "end_turn", gate: step === 1 };
}

/** In the turn-failure scenario the first turn's request gets no answer: its
 * connection drops, as when the network or DNS fails, and Claude Code, which
 * retries nothing here, ends the turn on the API error. The message the
 * person sends from the composer after it gets the answer. */
function failureReply(messages) {
  const retried = messages.some((message) => userTexts(message).some((text) => text.includes(fixture.failure.retry)));
  return retried ? { content: [{ type: "text", text: fixture.failure.answer }], stop: "end_turn" } : undefined;
}

/** In the attachments scenario the first turn answers at once; the message
 * with files is recorded as Claude Code sent it (its text and any image
 * blocks), then answered. */
const attached = [];
function attachmentsReply(messages) {
  const last = [...messages].reverse().find((message) => message.role === "user");
  const texts = last ? userTexts(last) : [];
  if (texts.some((text) => text.includes(fixture.attachments.text))) {
    attached.push({
      texts,
      images: Array.isArray(last.content) ? last.content.filter((block) => block.type === "image").length : 0,
    });
    return { content: [{ type: "text", text: fixture.attachments.answer }], stop: "end_turn" };
  }
  if (texts.some((text) => text.includes(fixture.attachments.prompt))) {
    return { content: [{ type: "text", text: fixture.attachments.ready }], stop: "end_turn" };
  }
  return undefined;
}

/** In the background-work scenario the first turn starts a command in the
 * background and ends while it runs; each message the person sends from the
 * composer after that gets its answer as a turn of its own. */
function backgroundReply(body) {
  const { background } = fixture;
  const messages = body.messages ?? [];
  const asked = (text) => messages.some((message) => userTexts(message).some((said) => said.includes(text)));
  const backgroundSchema = body.tools.find((tool) => tool.name === "Bash")?.input_schema?.properties?.run_in_background;
  const turn = asked(background.second)
    ? { turn: "second", content: [{ type: "text", text: background.secondAnswer }], stop: "end_turn" }
    : asked(background.followUp)
      ? { turn: "follow-up", content: [{ type: "text", text: background.followUpAnswer }], stop: "end_turn" }
      : messages.some((message) => Array.isArray(message.content) &&
          message.content.some((block) => block.type === "tool_result" && block.tool_use_id === "toolu_background"))
        ? { turn: "started", content: [{ type: "text", text: background.started }], stop: "end_turn" }
        : {
          turn: "start",
          content: [{ type: "text", text: background.text }, { type: "tool_use", id: "toolu_background", ...background.tool }],
          stop: "tool_use",
        };
  return { ...turn, runsInBackground: backgroundSchema !== undefined };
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
      if (main && fixture.scenario === "turn-failure") {
        const next = failureReply(body.messages ?? []);
        requests.push({ at: Date.now(), retried: next !== undefined });
        if (!next) { request.socket.destroy(); return; }
        await delay(STEP_MS);
        if (!response.destroyed) answer(response, body, next.content, next.stop);
        return;
      }
      if (main && fixture.scenario === "attachments") {
        const next = attachmentsReply(body.messages ?? []);
        if (!next) { answer(response, body, [{ type: "text", text: "Ready when you are." }], "end_turn"); return; }
        await delay(STEP_MS);
        if (!response.destroyed) answer(response, body, next.content, next.stop);
        return;
      }
      if (main && fixture.scenario === "background-work") {
        const next = backgroundReply(body);
        requests.push({ at: Date.now(), turn: next.turn, runsInBackground: next.runsInBackground });
        await delay(STEP_MS);
        if (!response.destroyed) answer(response, body, next.content, next.stop);
        return;
      }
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

function receipt(name, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`work-composer-queue-${name}`, proof, {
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

/** Answers the provider's own dialog as the person would, in its terminal,
 * fenced to the agent's exact generation. */
function answerInTerminal({ sessionId, workspaceId, generation }, keys) {
  const fence = JSON.stringify({
    workspace_id: workspaceId,
    session_id: sessionId,
    runner_principal: generation.runnerPrincipal,
    runner_instance: generation.runnerInstance,
    channel_epoch: generation.channelEpoch,
    host_instance_id: generation.hostInstanceId,
    terminal_epoch: generation.terminalEpoch,
  });
  execFileSync(hmux, [
    "send-keys", "-t", sessionId, "--workspace", workspaceId,
    "--expected-fence-json", fence, ...keys,
  ], { encoding: "utf8", timeout: 30_000 });
}

/** The queued messages reached the agent together at a later step, in the
 * order they were sent, every phase was captured in both themes at one
 * terminal size, and text typed during the
 * approval never reached the provider's dialog. */
function queueFailures(captures, rehost) {
  const failures = [];
  if (!rehost?.turnRanOn) failures.push("the same-build rehost stopped the turn");
  const sizes = new Set(Object.values(captures).map(({ terminal: { rows, columns } }) => `${columns}x${rows}`));
  if (sizes.size !== 1) failures.push(`the terminal size changed: ${[...sizes].join(", ")}`);
  const took = requests.find((entry) => entry.tookQueued);
  if (!took) failures.push("Claude Code never passed the queued messages to its next step");
  else if (took.step < 2 || JSON.stringify(took.queued) !== JSON.stringify(fixture.working.queued)) {
    failures.push(`the queued messages reached the API at ${JSON.stringify(took)}`);
  }
  for (const phase of ["host-outdated", "host-outdated-pane", "working", "queued", "taken-up", "approval"]) {
    for (const theme of ["light", "dark"]) {
      if (!captures[`${phase}-${theme}`]) failures.push(`no ${phase} capture in ${theme}`);
    }
  }
  const asking = captures["approval-dark"]?.terminal.screen ?? "";
  if (asking.includes(fixture.approval.typed)) failures.push("text typed in the composer reached the terminal during the approval");
  if (!asking.includes("Do you want to proceed?")) failures.push("the terminal did not show the permission prompt");
  return failures;
}

/** A dialog only the program reports reads as the agent's wait for the
 * person everywhere, and ends once it is answered in the terminal (#882). */
function terminalDialogFailures(captures) {
  const failures = [];
  for (const theme of ["light", "dark"]) {
    const dialog = captures[`dialog-${theme}`];
    const answered = captures[`answered-${theme}`];
    if (!dialog || !answered) { failures.push(`a dialog capture is missing in ${theme}`); continue; }
    if (dialog.attention !== "input_required" || dialog.display !== "input") failures.push(`the dialog read ${dialog.attention}/${dialog.display} in ${theme}`);
    if (!dialog.needsYou || !dialog.awaitingInputShown) failures.push(`Needs you or Awaiting input missed the dialog in ${theme}`);
    if (dialog.program?.state !== "blocked") failures.push(`the program did not report its dialog in ${theme}`);
    if (!dialog.terminal.screen.includes("Auto mode")) failures.push(`the terminal did not show the auto mode dialog in ${theme}`);
    if (answered.attention === "input_required") failures.push(`the answered dialog still waited in ${theme}`);
    if (answered.attention !== "approval_required" || answered.episode !== "approval" || !answered.newEpisode) {
      failures.push(`the approval after the dialog was no episode of its own in ${theme}: ${answered.attention}/${answered.episode}`);
    }
  }
  return failures;
}

/** The turn ended on the dropped connection as the agent's error, the Work
 * detail's composer stayed open and took a message, and that message started
 * the turn that answered (#1035). */
function turnFailureFailures(captures) {
  const failures = [];
  const dropped = requests.findIndex((entry) => !entry.retried);
  const retried = requests.findIndex((entry) => entry.retried);
  if (dropped < 0) failures.push("the stand-in API never dropped the first turn");
  if (retried < dropped) failures.push(`the retry did not follow the failed turn: ${JSON.stringify(requests)}`);
  for (const theme of ["light", "dark"]) {
    const failed = captures[`failed-${theme}`];
    const answered = captures[`retried-${theme}`];
    if (!failed || !answered) { failures.push(`a turn-failure capture is missing in ${theme}`); continue; }
    if (failed.attention !== "error" || failed.display !== "error") failures.push(`the failed turn read ${failed.attention}/${failed.display} in ${theme}`);
    if (failed.status !== null || failed.sendDisabled !== false) failures.push(`the composer was closed after the failed turn in ${theme}: ${failed.status}`);
    if (answered.attention !== "none" || !answered.answered) failures.push(`the retry was not answered in ${theme}`);
  }
  return failures;
}

/** The screenshot pasted and the log dropped in the Work detail reached the
 * agent: its request names a saved file for each (the screenshot also counts
 * when Claude Code attached it as an image), the saved files hold what was
 * attached, and the sent message shows the image and names the log (#1198). */
function attachmentsFailures(captures) {
  const failures = [];
  const sent = attached[0];
  if (!sent) return ["the agent's API never received the message with files"];
  const text = sent.texts.join("\n");
  // Each line calls its file what it is: the screenshot an image, the log a file.
  const lines = [...text.matchAll(/Read the attached (image|file) \d+ before starting: (\/\S+)/gu)];
  const named = (kind, name) => lines.find((line) => line[1] === kind && line[2].endsWith(name))?.[2];
  const log = named("file", "build.log");
  const image = named("image", "pasted-image.png");
  if (!log) failures.push(`the request named no saved log: ${text}`);
  else if (readFileSync(log, "utf8") !== fixture.attachments.log) failures.push(`the saved log ${log} does not hold what was dropped`);
  if (!image && sent.images === 0) failures.push(`the request carried no screenshot: ${text}`);
  if (named("file", "pasted-image.png")) failures.push(`the request called the screenshot a file: ${text}`);
  if (image && !readFileSync(image).subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))) {
    failures.push(`the saved screenshot ${image} is no PNG`);
  }
  for (const theme of ["light", "dark"]) {
    const before = captures[`attached-${theme}`];
    const after = captures[`sent-${theme}`];
    if (!before || !after) { failures.push(`an attachments capture is missing in ${theme}`); continue; }
    const chips = before.chips.map(({ name, icon }) => `${name}:${icon.includes("lucide-file") ? "file" : "image"}`);
    if (chips.join(",") !== "pasted-image.png:image,build.log:file") failures.push(`the composer showed ${chips} in ${theme}`);
    if (!/^(\d+-)?build\.log$/u.test(after.files ?? "") || after.images.length !== 1 || after.referenceText) {
      failures.push(`the sent message showed ${JSON.stringify(after)} in ${theme}`);
    }
    if (after.chipsLeft !== 0 || after.draft !== "") failures.push(`the draft kept ${after.chipsLeft} files and "${after.draft}" in ${theme}`);
  }
  return failures;
}

/** Only background work ran after each of the two turns, the second time with
 * Claude Code reporting itself done as when a lead waits on work started
 * earlier; the Work detail's composer stayed open both times, and each
 * message sent from it went in as a new prompt and was answered (#1203). */
function backgroundWorkFailures(captures) {
  const failures = [];
  const turns = requests.map((entry) => entry.turn);
  for (const turn of ["start", "started", "follow-up", "second"]) {
    if (!turns.includes(turn)) failures.push(`the stand-in API never answered the ${turn} turn: ${JSON.stringify(turns)}`);
  }
  if (!requests.some((entry) => entry.runsInBackground)) failures.push("Claude Code offered no background command");
  for (const theme of ["light", "dark"]) {
    for (const phase of ["started", "later"]) {
      const shown = captures[`${phase}-${theme}`];
      if (!shown) { failures.push(`no ${phase} capture in ${theme}`); continue; }
      if (shown.activity !== "working" || !shown.backgroundWork) failures.push(`${phase} was not background work only in ${theme}: ${shown.activity}`);
      if (shown.status !== null || shown.sendDisabled !== false) failures.push(`the composer was closed during background work (${phase}, ${theme}): ${shown.status}`);
      if (shown.queuedAfterSend) failures.push(`the message sent during background work showed as queued (${phase}, ${theme})`);
    }
    // The state the founder met: Claude Code reports nothing that says its
    // prompt takes text during a turn.
    const later = captures[`later-${theme}`];
    if (later && later.program === "working") failures.push(`Claude Code still reported working after the later turn in ${theme}`);
    const answered = captures[`answered-${theme}`];
    if (!answered?.answered) failures.push(`the messages sent during background work were not answered in ${theme}`);
  }
  return failures;
}

/** The checks and the pass line of a scenario that runs on its own. */
const SCENARIOS = {
  "terminal-dialog": {
    failures: terminalDialogFailures,
    passed: "PASS: a dialog only Claude Code reports reads as the agent's wait for the person, ends when answered, and the approval after it is its own episode",
  },
  attachments: {
    failures: attachmentsFailures,
    passed: "PASS: a screenshot pasted and a log dropped into a terminal agent's Work composer in WKWebView were saved where its session reads them and reached Claude Code's next request by path",
  },
  "turn-failure": {
    failures: turnFailureFailures,
    passed: "PASS: a Claude Code turn that ended on a dropped API connection reads as the agent's error, the Work detail's composer stays open, and the message sent from it is answered",
  },
  "background-work": {
    failures: backgroundWorkFailures,
    passed: "PASS: a Claude Code agent whose turns end with a background command still running keeps the Work detail's composer open, and each message sent from it goes in as a new prompt and is answered",
  },
};

let started;
try {
  started = await receipt("started", 480_000);
  const windowId = appWindowId();
  const captures = {};
  // The probe numbers its steps: a capture, releasing the held API step, or
  // the end. Each leaves a marker it waits for.
  for (let number = 1; ; number += 1) {
    const facts = await receipt(`step-${number}`, 300_000);
    if (facts.capture) {
      await delay(1_000);
      const name = `${facts.capture}-${facts.theme}.png`;
      captureAppWindow(windowId, join(evidence, name));
      copyFileSync(join(evidence, name), join(imageDir, name));
      captures[`${facts.capture}-${facts.theme}`] = { ...facts, terminal: terminal(started.session) };
    } else if (facts.release) {
      releaseWorkingTurn();
    } else if (facts.answer === "dialog-default") {
      answerInTerminal(started.session, ["Enter"]);
    }
    writeFileSync(join(home, `work-composer-queue-step-${number}`), "");
    if (facts.done) break;
  }

  const scenario = SCENARIOS[fixture.scenario];
  // A Host from before the update offered its rehost; the real transaction,
  // on a Host already at the current build, left the turn running.
  const rehost = scenario ? undefined : captures["working-light"]?.rehost;
  const failures = [...errors, ...(scenario ? scenario.failures(captures) : queueFailures(captures, rehost))];
  const report = { result: failures.length === 0 ? "passed" : "failed", failures, rehost, requests, attached, captures };
  writeFileSync(join(evidence, "work-composer-queue.json"), JSON.stringify(report, null, 2));
  writeFileSync(join(imageDir, "work-composer-queue.json"), JSON.stringify(report, null, 2));
  assert.deepEqual(failures, [], JSON.stringify(failures));
  console.log(scenario
    ? scenario.passed
    : "PASS: the Work detail names a Host from before the update and offers its rehost, queues three messages for a working Claude Code agent as typed input, shows where they were taken up, and offers its approval on the card without typing into it", { imageDir });
} catch (error) {
  // What the agent's terminal showed when the probe stopped.
  if (started) {
    try {
      writeFileSync(join(evidence, "failure-terminal.json"), JSON.stringify(terminal(started.session), null, 2));
    } catch {}
  }
  throw error;
} finally {
  releaseWorkingTurn();
  server.close();
  server.closeAllConnections();
}
