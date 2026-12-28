// A local streaming model for the real Goose and Hermes editors. The same
// bridge used by Qwen can stall the child without stalling the Host writer.
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { checkSubmittedMessages } from "../managed-provider-fixture.mjs";

const execute = promisify(execFile);
const bridge = fs.realpathSync(new URL("native-provider-input-bridge.py", import.meta.url));
const content = ({ content }) => typeof content === "string" ? content : content.map((part) => part.text).join("");

export async function checkChatCompletions({ providerId, version, configure, args, waitsForEditor = false }) {
  const key = "DURE_QA_" + providerId.toUpperCase();
  const binary = fs.realpathSync(process.env[key + "_BIN"]);
  const cli = fs.realpathSync(process.env.DURE_QA_HMUX_BIN);
  const runtime = fs.realpathSync(process.env.DURE_QA_HMUX_RUNTIME);
  const root = fs.mkdtempSync(path.join(fs.realpathSync(process.env.DURE_HMUX_TEST_STATE_ROOT), providerId + "-"));
  const cwd = path.join(root, "room");
  fs.mkdirSync(cwd);
  const env = {
    HOME: root, TMPDIR: root, DURE_HOME: path.join(root, ".dure"), TERM: "xterm-256color", LANG: "C.UTF-8",
    HMUX_DISCOVERY_ROOT: fs.realpathSync(process.env.HMUX_DISCOVERY_ROOT),
    OPENAI_API_KEY: "fixture-only", NO_PROXY: "127.0.0.1,localhost",
    PATH: path.dirname(process.execPath) + ":/usr/bin:/bin:/usr/sbin:/sbin",
  };
  const options = { env, cwd, timeout: 30_000 };
  const command = async (args) => JSON.parse((await execute(cli, ["--json", ...args], options)).stdout);
  const evidence = { providerId, version, modelRequests: [], passed: false };
  const waitFor = async (observe, label, cleanup = false) => {
    const until = Date.now() + 60_000;
    do {
      if (!cleanup && evidence.serverError) throw new Error(evidence.serverError);
      const result = await observe();
      if (result) return result;
      await delay(25);
    } while (Date.now() < until);
    throw new Error("Missing observation: " + label);
  };
  let release;
  let interrupted = false;
  let gateway;
  const server = http.createServer(async (request, response) => {
    try {
      if (request.method === "GET") {
        response.end(JSON.stringify({ object: "list", data: [{ id: "gpt-4o", object: "model" }] }));
        return;
      }
      let bytes = "";
      for await (const chunk of request) bytes += chunk;
      const { messages, model, stream } = JSON.parse(bytes);
      const user = messages.findLast((message) => message.role === "user");
      const prompt = user && content(user).split("\n<turn-context>")[0];
      // Goose starts with --text= and both programs can ask for titles.
      const auxiliary = !prompt || prompt.startsWith("<turn-context>") || /Generate a short title|You name chat sessions/u.test(content(messages[0]));
      const reply = { role: "assistant", content: auxiliary ? "Title" : "OK" };
      const header = { id: "chatcmpl-fixture", model, created: 1 };
      const usage = { prompt_tokens: 20, completion_tokens: 2, total_tokens: 22 };
      if (stream) {
        response.writeHead(200, { "Content-Type": "text/event-stream" });
        response.write("data: " + JSON.stringify({ ...header, object: "chat.completion.chunk",
          choices: [{ index: 0, delta: reply, finish_reason: null }] }) + "\n\n");
      }
      if (!auxiliary) {
        if (prompt === "DURE_INTERRUPT") {
          response.once("close", () => { interrupted = !response.writableEnded; });
        }
        evidence.modelRequests.push(prompt);
        assert(!release, "the previous model reply is still open");
        await new Promise((resolve) => { release = resolve; });
      }
      if (stream) {
        response.end("data: " + JSON.stringify({ ...header, object: "chat.completion.chunk", usage,
          choices: [{ index: 0, delta: {}, finish_reason: "stop" }] }) + "\n\ndata: [DONE]\n\n");
      } else {
        response.setHeader("Content-Type", "application/json");
        response.end(JSON.stringify({ ...header, object: "chat.completion", usage,
          choices: [{ index: 0, message: reply, finish_reason: "stop" }] }));
      }
    } catch (error) {
      evidence.serverError = String(error);
      response.end();
    }
  });
  const file = (name) => path.join(cwd, name);
  const advanceModel = async () => {
    const done = await waitFor(() => release, "model request");
    release = undefined;
    done();
  };
  try {
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    env.OPENAI_BASE_URL = "http://127.0.0.1:" + server.address().port + "/v1";
    configure(env, binary);
    if (env.HERMES_HOME) {
      // Own the disposable gateway so the TUI won't leave a daemon behind.
      gateway = spawn(binary, ["gateway", "run", "--quiet"], { cwd, env, stdio: "inherit" });
      await waitFor(() => fs.existsSync(path.join(env.HERMES_HOME, "gateway.sock")), "Hermes gateway");
    } else {
      assert.match((await execute(binary, ["--version"], options)).stdout, /\b1\.64\.0\b/u);
    }
    const sessionId = "native-" + providerId + "-submit";
    const request = Buffer.from(JSON.stringify({
      schema: "hmux-managed-create-v1", schemaVersion: 1, idempotencyKey: sessionId, sessionId,
      workspaceId: sessionId + "-workspace", providerId, permissionMode: "default",
      providerCwd: cwd, initialRows: 40, initialColumns: 100, command: ["python3", bridge, binary, ...args],
    }));
    const frame = Buffer.alloc(4 + request.length);
    frame.writeUInt32BE(request.length);
    request.copy(frame, 4);
    const created = await new Promise((resolve, reject) => {
      const child = execFile(runtime, ["--no-autostart", "internal-hmux-managed-create"], { ...options, encoding: "buffer" },
        (error, stdout) => error ? reject(error) : resolve(JSON.parse(stdout.subarray(4).toString())));
      child.stdin.end(frame);
    });
    assert.equal(created.state, "completed", JSON.stringify(created));
    const session = (await command(["ls"])).find((entry) => entry.session_id === sessionId);
    assert(session);
    const fence = Object.fromEntries(["workspace_id", "session_id", "runner_principal", "runner_instance",
      "channel_epoch", "host_instance_id", "terminal_epoch"].map((key) => [key, session[key]]));
    const target = ["--target", sessionId, "--expected-fence-json", JSON.stringify(fence)];
    const send = (text, wait = "15000") => command(["command-input", ...target, "--text", text, "--submit", "--draft-guard-wait-ms", wait]);
    const screen = async () => (await command(["read", sessionId, "--workspace", session.workspace_id, "--lines", "40"])).lines.join("\n");
    await waitFor(async () => (await screen()).includes(waitsForEditor ? "> Enter to send" : "❯"), "first editor");
    const first = "DURE_FIRST\n2\n3\n4\n5\n6\n7";
    await send(first);
    await waitFor(() => release, "first message held open");
    assert.deepEqual(evidence.modelRequests, [first]);
    if (waitsForEditor) {
      await assert.rejects(send("DURE_MUST_NOT_REACH_GOOSE", "0"), (failure) => {
        const { error } = JSON.parse(failure.stdout);
        assert.equal(error.code, "hmux_input_draft_pending");
        assert.equal(error.deliveryState, "not_written");
        return true;
      });
      assert(!(await screen()).includes("DURE_MUST_NOT_REACH_GOOSE"));
    }
    await advanceModel();
    // Neither fixture installs activity hooks. Look for the current
    // editor at the bottom, never an earlier prompt in scrollback.
    const idleEditor = async () => {
      const lines = (await screen()).trimEnd().split("\n");
      return waitsForEditor ? lines.at(-1).trimStart().startsWith("> Enter to send")
        : lines.at(-2)?.includes("─ ready │") && lines.at(-1).trimStart().startsWith("❯");
    };
    await waitFor(idleEditor, "empty after first");
    fs.writeFileSync(file("hold-input"), "");
    const three = "DURE_STALLED\nsecond\nthird";
    try {
      await Promise.all([send(three), delay(450).then(() => fs.writeFileSync(file("release-input"), ""))]);
    } finally {
      if (fs.existsSync(file("hold-input"))) fs.writeFileSync(file("release-input"), "");
    }
    await advanceModel();
    await waitFor(idleEditor, "empty after stalled input");
    assert.deepEqual(evidence.modelRequests, [first, three]);
    await checkSubmittedMessages({ command, session, fence, waitFor, modelRequests: evidence.modelRequests,
      prompt: (text) => text, advanceModel, waitsForEditor, idleEditor });
    assert.equal(evidence.modelRequests.length, 11);

    // Confirm cancellation at the streaming model before releasing the
    // reply. A normal completion would miss Goose's interrupted hint.
    const before = evidence.modelRequests.length;
    await send("DURE_INTERRUPT");
    await waitFor(() => release, "stream to interrupt");
    await delay(350);
    await command(["send-keys", ...target, "--literal", "\x03"]);
    await waitFor(() => interrupted, "stream closed by Ctrl+C");
    await advanceModel();
    if (waitsForEditor) {
      await waitFor(async () => (await screen()).includes("> Interrupted,"), "interrupted readline");
    } else {
      await waitFor(idleEditor, "empty after interrupt");
    }
    const after = ["DURE_AFTER_INTERRUPT"];
    if (providerId === "hermes") after.push("DURE_SPACE \nsecond\tcolumn");
    for (const text of after) {
      await send(text);
      await advanceModel();
      await waitFor(idleEditor, "idle after " + text);
    }
    await delay(500);
    assert.deepEqual(evidence.modelRequests.slice(before), ["DURE_INTERRUPT", ...after]);
    assert.equal(evidence.serverError, undefined);
    evidence.passed = true;
  } finally {
    release?.();
    server.close();
    server.closeAllConnections();
    try {
      if (fs.existsSync(file("provider-child.json"))) {
        fs.writeFileSync(file("stop-provider"), "");
        await waitFor(() => fs.existsSync(file("provider-exit.json")), "provider reaped", true);
        assert.equal(JSON.parse(fs.readFileSync(file("provider-exit.json"))).waitedPid,
          JSON.parse(fs.readFileSync(file("provider-child.json"))).pid);
      }
    } finally {
      if (gateway && gateway.exitCode === null && gateway.signalCode === null) {
        const stopped = once(gateway, "exit");
        gateway.kill();
        await stopped;
      }
      fs.writeFileSync(process.env[key + "_EVIDENCE"] ?? path.join(root, "evidence.json"), JSON.stringify(evidence, null, 2));
    }
  }
}
