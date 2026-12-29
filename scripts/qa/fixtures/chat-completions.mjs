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

// Each fixture identifies its own auxiliary calls and holds only real turns.
export function chatCompletionServer(provider, reply, onError) {
  const numbered = provider !== "hermes" && provider !== "goose";
  const model = numbered ? { id: "model-a", owned_by: "fixture" } : { id: "gpt-4o" };
  const usage = numbered ? { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 }
    : { prompt_tokens: 20, completion_tokens: 2, total_tokens: 22 };
  let turn = 0;
  return http.createServer(async (request, response) => {
    try {
      if (request.method === "GET") {
        response.writeHead(200, { "Content-Type": "application/json" });
        response.end(JSON.stringify({ object: "list", data: [{ ...model, object: "model" }] }));
        return;
      }
      let bytes = "";
      request.setEncoding("utf8");
      for await (const chunk of request) bytes += chunk;
      const body = JSON.parse(bytes);
      const { content, hold, tool } = reply(body);
      if (hold) turn++;
      const message = { role: "assistant", content };
      if (tool) message.tool_calls = [{ index: 0, id: "call_quiet", type: "function", function: tool }];
      const finish_reason = tool ? "tool_calls" : "stop";
      const header = { id: "chatcmpl-" + (numbered ? turn : "fixture"), model: body.model, created: 1 };
      if (!body.stream) {
        await hold?.(response);
        response.writeHead(200, { "Content-Type": "application/json" });
        response.end(JSON.stringify({ ...header, object: "chat.completion", usage,
          choices: [{ index: 0, message, finish_reason }] }));
        return;
      }
      response.writeHead(200, { "Content-Type": "text/event-stream" });
      const chunk = (choices, usage) => response.write("data: " + JSON.stringify({
        ...header, object: "chat.completion.chunk", choices, usage,
      }) + "\n\n");
      // Continue treats a chunk with usage as accounting only, losing any delta.
      const inline = provider === "continue" ? undefined : usage;
      chunk([{ index: 0, delta: message, finish_reason: null }], numbered ? inline : undefined);
      await hold?.(response);
      if (response.destroyed) return;
      chunk([{ index: 0, delta: {}, finish_reason }], inline);
      if (!inline && body.stream_options?.include_usage) chunk([], usage);
      response.end("data: [DONE]\n\n");
    } catch (error) {
      onError(error);
      if (numbered) response.destroy();
      else response.end();
    }
  });
}

export async function checkChatCompletions({ providerId, version, configure, args, shell, waitsForEditor = false }) {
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
  const model = {};
  let interrupted = false;
  let gateway;
  const server = chatCompletionServer(providerId, ({ messages }) => {
    const user = messages.findLast((message) => message.role === "user");
    const prompt = user && content(user).split("\n<turn-context>")[0];
    if (providerId === "goose") {
      assert(!prompt?.startsWith("<turn-context>"), "Goose sent a turn without a message");
    }
    // Both programs can ask for titles independently of a submitted turn.
    if (!prompt || prompt.startsWith("<turn-context>") || /Generate a short title|You name chat sessions/u.test(content(messages[0]))) {
      return { content: "Title" };
    }
    if (prompt === "DURE_QUIET" && messages.at(-1).role !== "tool") {
      assert(!model.quietStarted, "the quiet command must run only once");
      model.quietStarted = performance.now();
      return { tool: { name: shell, arguments: JSON.stringify({ command: "sleep 35" }) } };
    }
    return { content: "OK", hold(response) {
      if (prompt === "DURE_INTERRUPT") {
        response.once("close", () => { interrupted = !response.writableEnded; });
      }
      evidence.modelRequests.push(prompt);
      assert(!model.release, "the previous model reply is still open");
      return new Promise((resolve) => { model.release = resolve; });
    } };
  }, (error) => { evidence.serverError = String(error); });
  const file = (name) => path.join(cwd, name);
  const advanceModel = async () => {
    const done = await waitFor(() => model.release, "model request");
    model.release = undefined;
    done();
  };
  const start = async (suffix, program) => {
    const sessionId = "native-" + providerId + "-" + suffix;
    const request = Buffer.from(JSON.stringify({
      schema: "hmux-managed-create-v1", schemaVersion: 1, idempotencyKey: sessionId, sessionId,
      workspaceId: sessionId + "-workspace", providerId, permissionMode: "default",
      providerCwd: cwd, initialRows: 40, initialColumns: 100, command: program,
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
    // Neither fixture installs activity hooks. Look for the current
    // editor at the bottom, never an earlier prompt in scrollback.
    const idleEditor = async () => {
      const lines = (await screen()).trimEnd().split("\n");
      return waitsForEditor ? lines.at(-1).trimStart().startsWith("> Enter to send")
        : lines.at(-2)?.includes("─ ready │") && lines.at(-1).trimStart().startsWith("❯");
    };
    const editor = async () => (await screen()).includes(waitsForEditor ? "> Enter to send" : "❯");
    const show = () => command(["session", "show", sessionId]);
    const stop = () => command(["kill", sessionId, "--workspace", session.workspace_id,
      "--expected-fence-json", JSON.stringify(fence), "--runtime", runtime]);
    return { session, fence, target, send, screen, editor, idleEditor, show, stop };
  };
  const checkSubmissions = async () => {
    const { session, fence, target, send, screen, editor, idleEditor } =
      await start("submit", ["python3", bridge, binary, ...args]);
    await waitFor(editor, "first editor");
    const first = "DURE_FIRST\n2\n3\n4\n5\n6\n7";
    await send(first);
    await waitFor(() => model.release, "first message held open");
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
    await waitFor(() => model.release, "stream to interrupt");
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
    try {
      await checkSubmissions();
    } finally {
      if (fs.existsSync(file("provider-child.json"))) {
        fs.writeFileSync(file("stop-provider"), "");
        await waitFor(() => fs.existsSync(file("provider-exit.json")), "provider reaped", true);
        assert.equal(JSON.parse(fs.readFileSync(file("provider-exit.json"))).waitedPid,
          JSON.parse(fs.readFileSync(file("provider-child.json"))).pid);
      }
    }
    await checkProgramTurns({ start, binary, args, waitFor, model, advanceModel, evidence });
    evidence.passed = true;
  } finally {
    model.release?.();
    server.close();
    server.closeAllConnections();
    if (gateway && gateway.exitCode === null && gateway.signalCode === null) {
      const stopped = once(gateway, "exit");
      gateway.kill();
      await stopped;
    }
    fs.writeFileSync(process.env[key + "_EVIDENCE"] ?? path.join(root, "evidence.json"), JSON.stringify(evidence, null, 2));
  }
}

// The input bridge owns another PTY. Only a directly launched program
// exercises the Host's identification and status attribution together.
export async function checkProgramTurns({ start, binary, args, waitFor, model, advanceModel, evidence, drawn = false }) {
  const { show, send, editor, idleEditor, stop } = await start("status", [binary, ...args]);
  try {
    await waitFor(editor, "direct editor");
    await waitFor(async () => {
      const { agentIdentity, agentRuntimeState } = await show();
      return agentIdentity?.agent === evidence.providerId && agentRuntimeState?.lifecycle === "running";
    }, "running " + evidence.providerId + " agent before first input");
    const state = async () => (await show()).agentRuntimeState;
    const hermes = evidence.providerId === "hermes";
    const initialStatus = hermes || evidence.providerId === "goose" ? "idle" : "done";
    const initial = await waitFor(async () => {
      const current = await state();
      return current?.activity === "waiting" && (drawn || current.program_status?.state === initialStatus) && current;
    }, "empty launch settled");
    assert.equal(Number(initial.turn_completed_count ?? 0), 0, "empty launch counted as a turn");
    const finishTurn = async (name, expected) => {
      const before = await state();
      assert.equal(Number(before.turn_completed_count ?? 0), expected - 1);
      assert.equal(before.activity, "working");
      if (!drawn) assert.equal(before.program_status?.state, "working");
      // With no program report, include the time to paint the final screen.
      const released = performance.now();
      await advanceModel();
      if (!drawn) await waitFor(async () => (await state()).program_status?.state === "done", name + " reported done");
      const reported = drawn ? released : performance.now();
      const finished = await waitFor(async () => {
        const current = await state();
        return current.activity === "waiting" && current;
      }, name + " settled");
      const elapsed = performance.now() - reported;
      assert(elapsed < (drawn || hermes ? 3000 : 2000), name + " waited " + elapsed + " ms after done");
      if (drawn) {
        assert.equal(finished.source, "controller_input");
        assert.equal(finished.program_status, undefined);
      }
      assert.equal(Number(finished.turn_completed_count), expected);
      evidence[name + "SettleMs"] = elapsed;
    };
    const before = evidence.modelRequests.length;
    await send("DURE_FIRST");
    await waitFor(() => model.release, "direct first message held open");
    await waitFor(async () => {
      const current = await state();
      return (drawn ? current?.activity : current?.program_status?.state) === "working";
    }, "first report of work");
    await finishTurn("first", 1);
    await waitFor(idleEditor, "empty after direct first turn");
    await send("DURE_QUIET");
    await waitFor(() => model.quietStarted, "quiet shell tool call");
    await waitFor(async () => {
      const current = await state();
      assert.equal(current.activity, "working", "quiet shell still running");
      if (!model.release) await delay(225);
      return model.release;
    }, "quiet command returned to the model");
    evidence.quietMs = performance.now() - model.quietStarted;
    assert(evidence.quietMs >= (drawn ? 45_000 : 35_000), "the tool must actually wait for sleep");
    await finishTurn("quiet", 2);
    await waitFor(idleEditor, "idle after the quiet command");
    assert.equal(evidence.serverError, undefined);
    assert.deepEqual(evidence.modelRequests.slice(before), ["DURE_FIRST", "DURE_QUIET"]);
  } finally {
    await stop();
  }
}
