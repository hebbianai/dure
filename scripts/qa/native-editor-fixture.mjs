// Exercise the real editors through a supervised PTY with a loopback model.
// Keep the npm bin name in argv so process inspection can identify the CLI.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import fs from "node:fs";
import { chatCompletionServer, checkProgramTurns } from "./fixtures/chat-completions.mjs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";
import { checkSubmittedMessages, submitGuardedText } from "./managed-provider-fixture.mjs";

const execute = promisify(execFile);
const bridge = fileURLToPath(new URL("./fixtures/native-provider-input-bridge.py", import.meta.url));

function lastUserContent(body) {
  return body.messages.findLast((message) => message.role === "user"
    && !String(message.content).startsWith("<system_reminder>")).content;
}

function prompt(body) {
  const content = lastUserContent(body);
  return Array.isArray(content) ? content.map((part) => part.text).join("") : content;
}

export async function checkEditor({ provider, binary, version, args = [], configure, quietTool, directArgs = args, multilineLong = false, trustBrief, dialog }) {
  const runtime = fs.realpathSync(process.env.DURE_QA_HMUX_RUNTIME);
  const cli = fs.realpathSync(process.env.DURE_QA_HMUX_BIN);
  const executable = path.resolve(process.env[binary]);
  const root = fs.mkdtempSync(path.join(fs.realpathSync(process.env.DURE_HMUX_TEST_STATE_ROOT), provider + "-"));
  const workspace = path.join(root, "project");
  const home = path.join(root, "home");
  for (const dir of [workspace, home]) fs.mkdirSync(dir, { mode: 0o700 });
  const env = {
    HOME: home, DURE_HOME: path.join(home, ".dure"), HMUX_DISCOVERY_ROOT: path.join(root, "discovery"),
    TMPDIR: root, TERM: "xterm-256color", LANG: "C.UTF-8", DO_NOT_TRACK: "1", NO_TELEMETRY: "1",
    PATH: path.dirname(process.execPath) + ":/usr/bin:/bin:/usr/sbin:/sbin",
  };
  fs.mkdirSync(env.HMUX_DISCOVERY_ROOT, { mode: 0o700 });
  const write = (relative, data) => {
    const file = path.join(home, relative);
    fs.mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
    fs.writeFileSync(file, typeof data === "string" ? data : JSON.stringify(data), { mode: 0o600 });
  };
  const options = { env, cwd: workspace, timeout: 30_000 };
  const command = async (args) => JSON.parse((await execute(cli, ["--json", ...args], options)).stdout);
  const requests = [];
  const replies = [];
  const cancelled = new Set();
  let failure;
  const waitFor = async (condition, description) => {
    for (let attempt = 0; attempt < 300; attempt++) {
      if (failure && description !== "owned provider to exit") throw failure;
      const result = await condition();
      if (result) return result;
      await delay(100);
    }
    throw new Error("Timed out waiting for " + description);
  };
  const model = {};
  const evidence = { providerId: provider, modelRequests: [] };
  let direct = false;
  const server = chatCompletionServer(provider, (body) => {
    if (dialog) return dialog.reply(model, body);
    // Title generation is a separate request after the first answer.
    if (!body.tools?.length && (
      (provider === "command-code" && prompt(body).startsWith("Session description:"))
      || (provider === "continue" && !body.stream && prompt(body).startsWith("Given the following... please reply with a title"))
    )) return { content: "Fixture" };
    assert(body.stream, "expected a streaming conversation");
    if (direct) {
      const message = prompt(body);
      if (message === "DURE_QUIET" && body.messages.at(-1).role !== "tool") {
        assert(!model.quietStarted, "the quiet command must run only once");
        assert(body.tools.some((tool) => tool.function.name === quietTool.name));
        model.quietStarted = performance.now();
        return { tool: quietTool };
      }
      evidence.modelRequests.push(message);
      return { content: "FINISHED", hold() {
        assert(!model.release);
        return new Promise((resolve) => { model.release = resolve; });
      } };
    }
    const turn = requests.push(body);
    return { content: "REPLY_" + turn, hold(response) {
      response.on("close", () => {
        if (!response.writableEnded) cancelled.add(turn);
      });
      return new Promise((resolve) => replies.push(resolve));
    } };
  }, (error) => { failure = error; });
  await new Promise((resolve, reject) => server.once("error", reject).listen(0, "127.0.0.1", resolve));
  const file = (name) => path.join(workspace, name);
  const stopBridge = async () => {
    fs.writeFileSync(file("stop-provider"), "stop");
    if (fs.existsSync(file("provider-child.json"))) {
      await waitFor(() => fs.existsSync(file("provider-exit.json")), "owned provider to exit");
      const read = (name) => JSON.parse(fs.readFileSync(file(name), "utf8"));
      assert.equal(read("provider-exit.json").waitedPid, read("provider-child.json").pid);
    }
  };
  try {
    configure({ env, write, workspace, url: "http://127.0.0.1:" + server.address().port + "/v1" });
    assert.equal((await execute(executable, ["--version"], options)).stdout.trim(), version);
    const start = async (suffix, program) => {
      const sessionId = "native-" + provider + suffix;
      const request = Buffer.from(JSON.stringify({
        schema: "hmux-managed-create-v1", schemaVersion: 1, idempotencyKey: sessionId,
        sessionId, workspaceId: sessionId + "-workspace", providerId: provider, permissionMode: "default",
        providerCwd: workspace, initialRows: 40, initialColumns: provider === "command-code" ? 80 : 100,
        command: program,
      }));
      const frame = Buffer.alloc(4 + request.length);
      frame.writeUInt32BE(request.length);
      request.copy(frame, 4);
      const stdout = await new Promise((resolve, reject) => {
        const child = execFile(runtime, ["--no-autostart", "internal-hmux-managed-create"],
          { ...options, encoding: "buffer" }, (error, output) => error ? reject(error) : resolve(output));
        child.stdin.end(frame);
      });
      const created = JSON.parse(stdout.subarray(4).toString());
      assert.equal(created.state, "completed", JSON.stringify(created));
      const session = (await command(["ls"])).find((entry) => entry.session_id === sessionId);
      assert(session);
      const fence = Object.fromEntries(["workspace_id", "session_id", "runner_principal", "runner_instance",
        "channel_epoch", "host_instance_id", "terminal_epoch"].map((key) => [key, session[key]]));
      const screen = async () => (await command(["read", sessionId, "--workspace", session.workspace_id, "--lines", "40"])).lines.join("\n");
      // The Host checks the style and cursor. The plain read can only show
      // the shape, and placeholder copy changes after the first turn.
      const hasEditor = (rows) => provider === "continue"
        ? /│ ● ?▋/u.test(rows)
        : /─{8,}\s*\n *❯[^\n]*\n *─{8,}/u.test(rows);
      const target = ["--target", sessionId, "--expected-fence-json", JSON.stringify(fence)];
      const show = () => command(["session", "show", sessionId]);
      const stop = () => command(["kill", sessionId, "--workspace", session.workspace_id,
        "--expected-fence-json", JSON.stringify(fence), "--runtime", runtime]);
      const editor = async () => hasEditor(await screen());
      const send = (text) => submitGuardedText(command, target, text);
      return { session, sessionId, fence, screen, hasEditor, target, show, stop, editor, idleEditor: editor, send };
    };
    const verifyHeld = async (target, probe) => {
      await assert.rejects(command(["command-input", ...target, "--text", probe, "--submit",
        "--draft-guard-wait-ms", "0"]), (failure) => {
        const { error } = JSON.parse(failure.stdout);
        assert.equal(error.code, "hmux_input_draft_pending");
        assert.equal(error.deliveryState, "not_written");
        return true;
      });
    };
    if (dialog) {
      direct = true;
      const { screen, show, target, stop } = await start("-dialog", [executable, ...args]);
      try {
        const enter = () => command(["send-keys", ...target, "--literal", "\r"]);
        const elapsed = await dialog.check({
          screen, show, enter, waitFor, model,
          verifyHeld: () => verifyHeld(target, "DURE_MUST_NOT_ANSWER_DIALOG"),
        });
        assert(!failure, String(failure));
        console.log(provider, version, "passed, dialog raised in", elapsed, "ms");
      } catch (error) {
        console.error(await screen().catch(String));
        throw error;
      } finally {
        await stop();
      }
      return;
    }
    const { session, sessionId, fence, screen, hasEditor, target } =
      await start("", ["python3", bridge, executable, ...args]);
    const atTrust = (rows) => rows.includes("Do you trust the files in this folder?")
      && rows.includes("❯ 1. Yes, proceed") && rows.includes("2. No, exit");
    const initialScreen = trustBrief ? atTrust : hasEditor;
    await waitFor(
      async () => initialScreen(await screen())
        && (await command(["session", "show", sessionId])).agentRuntimeState?.activity === "waiting",
      trustBrief ? "the unanswered folder trust question" : "the running agent and its editor",
    );
    const advanceModel = async () => {
      await waitFor(() => replies.length, "model request");
      replies.shift()();
    };
    // The bridge owns a second PTY. Check the Host's activity separately
    // with the provider launched directly, as in the Goose smoke.
    const editorIdle = async (count) => {
      const rows = await screen();
      if (provider === "cline") return rows.includes("* REPLY_" + count) && hasEditor(rows);
      return hasEditor(rows) && !rows.includes("esc to interrupt")
        && (provider === "continue" || rows.includes("REPLY_" + count));
    };
    assert.equal(requests.length, 0);
    if (trustBrief) {
      const probe = "DURE_MUST_NOT_ANSWER_TRUST";
      fs.writeFileSync(file("watch-input"), "");
      await verifyHeld(target, probe);
      // Give a delayed Enter time to reach the bridge and the provider.
      await delay(1000);
      const visible = await screen();
      assert(atTrust(visible), "the original trust choice must still be selected");
      assert(!visible.includes(probe) && !visible.includes(trustBrief.trim()));
      assert(!fs.existsSync(file("input-received")), "guarded input reached the PTY");
      assert.equal(requests.length, 0, "the launch brief must wait for folder trust");

      // Only this explicit key answers Yes in the disposable project.
      await command(["command-input", ...target, "--key", "Enter"]);
      await advanceModel();
      await waitFor(() => editorIdle(1), "the first reply after folder trust");
      assert(fs.existsSync(file("input-received")), "the bridge must see the explicit Enter");
      fs.unlinkSync(file("watch-input"));
      assert.deepEqual(requests.map(prompt), [trustBrief], "only the launch brief should arrive, once");
    }
    fs.mkdirSync(file("docs"), { recursive: true });
    fs.writeFileSync(file("docs/app.py"), "# autocomplete candidate");
    fs.writeFileSync(file("bob.md"), "autocomplete candidate");
    await checkSubmittedMessages({ command, session, fence, waitFor, modelRequests: requests, prompt,
      advanceModel, idleEditor: () => editorIdle(requests.length), reportsFocus: false, multilineLong });
    const examples = provider === "continue" ? ["ask @bob"] :
      ["Tell me what happens after /clear", "Tell me what happens after /quit", "review @docs/app"];
    const mention = "@docs/app.py\n고쳐줘";
    if (provider === "cline") examples.push(mention);
    if (provider === "command-code") {
      examples.push("review @", "x".repeat(298) + " @", ...[78, 153, 225, 297, 299, 300].map((n) => "x".repeat(n)));
    }
    for (const text of [
      "/Users/x/log.txt shows an error",
      "Please explain how this project maps an incoming message to a running editor and how the editor handles a terminal with a narrow width for developers.",
      "See src/" + "a".repeat(96), ...examples,
    ]) {
      const count = requests.length + 1;
      await submitGuardedText(command, target, text);
      await advanceModel();
      await waitFor(() => editorIdle(count), "completed literal message");
      assert.equal(requests.length, count);
      if (text === mention) {
        // Cline attaches the referenced file as a separate context block.
        const content = lastUserContent(requests.at(-1));
        assert.equal(content.length, 2);
        assert.equal(content[0].text, text);
        assert.match(content[1].text, /^<file_content [^>]*app\.py">/);
      } else {
        assert.equal(prompt(requests.at(-1)), text);
      }
    }
    // Interrupt a real stream. Its cancellation proves Escape reached
    // the agent before the follow-up, even without a turn hook.
    const turn = requests.length + 1;
    const interrupted = "DURE_INTERRUPT";
    const followUp = "DURE_AFTER  \nX\tY\nend";
    await submitGuardedText(command, target, interrupted);
    await waitFor(() => replies.length, "the response to interrupt");
    assert.equal(prompt(requests[turn - 1]), interrupted);
    await command(["send-keys", ...target, "--literal", "\x1b"]);
    await waitFor(() => cancelled.has(turn), "the provider to cancel its model request");
    await advanceModel();
    await waitFor(async () => hasEditor(await screen()), "editor after Escape");
    await submitGuardedText(command, target, followUp);
    await advanceModel();
    await waitFor(() => editorIdle(turn + 1), "the completed follow-up");
    assert.equal(requests.length, turn + 1);
    // Command Code groups the two adjacent user inputs in separate
    // content blocks when the interrupted assistant produced no turn.
    const content = lastUserContent(requests.at(-1));
    if (provider === "command-code" && Array.isArray(content)) {
      assert.deepEqual(content.map((part) => part.text), [interrupted, followUp]);
    } else {
      assert.equal(prompt(requests.at(-1)), followUp);
    }
    assert(!failure, String(failure));
    await stopBridge();
    direct = true;
    await checkProgramTurns({
      start, binary: executable, args: directArgs, waitFor, model, evidence, drawn: true,
      async advanceModel() {
        const release = model.release;
        model.release = undefined;
        release();
      },
    });
    assert(!failure, String(failure));
    console.log(provider, version, "passed", requests.length, "model requests including interruption", evidence);
  } finally {
    model.release?.();
    for (const release of replies) release();
    server.close();
    server.closeAllConnections();
    if (!direct) await stopBridge();
  }
}
